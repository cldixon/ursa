//! Finding a pattern's anchored chain in a physical plan (URSA-79).
//!
//! `(a WHERE a.id = 7)-[]->(b)-[]->(c)` is lowered as a path search per
//! edge, each from the nodes the one before reached, and a tree of hash
//! joins over them and the vertex tables whose properties the query reads
//! ([`super::pattern`]). [`PatternFuse`] looks for that tree once every other
//! rule has shaped it, and puts a [`PatternExpandExec`] in its place. What it
//! does not know it leaves as it is, so every other pattern runs as lowered.
//!
//! A tree is one operator when
//!
//! - its joins are inner equi-joins on columns, with no other condition (or
//!   cross joins with a vertex table that a join above has the key of, which
//!   a match is not lowered to but a rule may leave: [`Tree::cross`]);
//! - its searches are of one edge each, without targets, on one index, and
//!   make one chain: one starts from nodes the query names, and each other
//!   from exactly the nodes another of them reached (its start nodes' plan
//!   says so);
//! - its filters are each a condition on the id of one node;
//! - the joins equate each search's end with the start of the next, a vertex
//!   table's key with one node of the chain, and nothing else;
//! - the order of the joins' rows is one the operator walks (see
//!   [`super::pattern_expand`]).
//!
//! Every other relation is one table's, and is read whole, as the build side of a hash join is.
//! One on a probe side is streamed past the join today, whatever its size, so
//! it is taken in only when its rows can be read by number.
//!
//! The rule then gives the searches that are left, and are in the plan more
//! than once, one result ([`super::shared_search`]).

use std::collections::HashMap;
use std::sync::Arc;

use datafusion::arrow::datatypes::{DataType, Field, Schema};
use datafusion::common::config::ConfigOptions;
use datafusion::common::tree_node::{Transformed, TransformedResult, TreeNode, TreeNodeRecursion};
use datafusion::common::{JoinType, NullEquality};
use datafusion::error::Result;
use datafusion::physical_expr::expressions::{CastExpr, Column, UnKnownColumn};
use datafusion::physical_expr::utils::collect_columns;
use datafusion::physical_expr::{split_conjunction, PhysicalExpr};
use datafusion::physical_expr_common::physical_expr::is_volatile;
use datafusion::physical_optimizer::PhysicalOptimizerRule;
use datafusion::physical_plan::aggregates::{AggregateExec, AggregateMode};
use datafusion::physical_plan::coalesce_partitions::CoalescePartitionsExec;
use datafusion::physical_plan::filter::FilterExec;
use datafusion::physical_plan::joins::{CrossJoinExec, HashJoinExec};
use datafusion::physical_plan::limit::{GlobalLimitExec, LocalLimitExec};
use datafusion::physical_plan::projection::ProjectionExec;
use datafusion::physical_plan::repartition::RepartitionExec;
use datafusion::physical_plan::replace_children_if_necessary;
use datafusion::physical_plan::sorts::sort::SortExec;
use datafusion::physical_plan::sorts::sort_preserving_merge::SortPreservingMergeExec;
use datafusion::physical_plan::{
    displayable, ExecutionPlan, ExecutionPlanProperties, Partitioning,
};

use super::exec::{GraphAlgorithmExec, GraphTraversalExec, PathSearchExec};
use super::path_search::Search;
use super::pattern_expand::{Chain, Leaf, NodeFilter, Output, PatternExpandExec, VertexLeaf};
use super::projection::Columns;
use super::schema_metadata::SchemaMetadataExec;
use super::shared_search::{SharedRun, SharedSearch};
use super::view::rows::{rows_of, same_file};

type Plan = Arc<dyn ExecutionPlan>;

/// The columns of a search's result its joins read (`path_search::schema`).
const START: usize = 0;
const END: usize = 1;

/// The physical optimizer rule (see the module docs).
#[derive(Debug)]
pub struct PatternFuse;

impl PhysicalOptimizerRule for PatternFuse {
    fn optimize(&self, plan: Plan, config: &ConfigOptions) -> Result<Plan> {
        if !crate::options::pattern_expand(config) {
            return Ok(plan);
        }
        if !plan.exists(|node| Ok(node.downcast_ref::<PathSearchExec>().is_some()))? {
            return Ok(plan);
        }
        share(fuse(plan, Above::Free)?)
    }

    fn name(&self) -> &str {
        "pattern_fuse"
    }

    fn schema_check(&self) -> bool {
        true
    }
}

/// What the operators above a join, up to the one that merges its
/// partitions, need of them.
#[derive(Clone, Copy, PartialEq)]
enum Above {
    /// Nothing: one partition will do.
    Free,
    /// Nothing, but they do work on them that is worth more than one thread:
    /// a partial aggregate, a sort of all the rows.
    Parallel,
    /// The partitions the join has.
    Fixed,
}

fn fuse(node: Plan, above: Above) -> Result<Plan> {
    if let Some(chain) = chain(&node) {
        let partitioning = node.output_partitioning();
        let n = partitioning.partition_count();
        return match above {
            _ if n == 1 => Ok(Arc::new(chain)),
            Above::Free => Ok(Arc::new(chain)),
            Above::Parallel => Ok(Arc::new(chain.with_partitions(n))),
            Above::Fixed => {
                let chain = Arc::new(chain.with_partitions(n));
                match partitioning {
                    // Rows partitioned by a column the join does not output
                    // have a partitioning nothing above can rely on, and one
                    // that cannot be evaluated over the chain's rows.
                    Partitioning::Hash(by, _) if !by.iter().any(is_unknown) => Ok(Arc::new(
                        RepartitionExec::try_new(chain, partitioning.clone())?,
                    )),
                    _ => Ok(chain),
                }
            }
        };
    }
    let below = if node.downcast_ref::<CoalescePartitionsExec>().is_some()
        || node.downcast_ref::<SortPreservingMergeExec>().is_some()
        || node.downcast_ref::<RepartitionExec>().is_some()
        || node.downcast_ref::<PathSearchExec>().is_some()
        || node.downcast_ref::<GraphAlgorithmExec>().is_some()
        || node.downcast_ref::<GraphTraversalExec>().is_some()
    {
        Above::Free
    } else if node.downcast_ref::<ProjectionExec>().is_some()
        || node.downcast_ref::<FilterExec>().is_some()
        || node.downcast_ref::<LocalLimitExec>().is_some()
        || node.downcast_ref::<GlobalLimitExec>().is_some()
        || node.downcast_ref::<SchemaMetadataExec>().is_some()
    {
        above
    } else if node
        .downcast_ref::<AggregateExec>()
        .is_some_and(|a| matches!(a.mode(), AggregateMode::Partial))
        && above != Above::Fixed
    {
        Above::Parallel
    } else if let Some(sort) = node.downcast_ref::<SortExec>() {
        match (above, sort.fetch()) {
            (Above::Free, None) => Above::Parallel,
            _ => above,
        }
    } else {
        Above::Fixed
    };
    let children = node
        .children()
        .into_iter()
        .map(|child| fuse(Arc::clone(child), below))
        .collect::<Result<Vec<_>>>()?;
    replace_children_if_necessary(node, children)
}

/// Whether `expr` reads a column its plan no longer has.
fn is_unknown(expr: &Arc<dyn PhysicalExpr>) -> bool {
    expr.exists(|e| Ok(e.downcast_ref::<UnKnownColumn>().is_some()))
        .unwrap_or(true)
}

/// A column of a leaf of the join tree: the leaf, and the column of its
/// plan, or of a search's whole result.
type Col = (usize, usize);

/// A join tree taken apart.
#[derive(Default)]
struct Tree {
    leaves: Vec<LeafPlan>,
    /// The columns the joins equate.
    equal: Vec<(Col, Col)>,
    /// The conditions on a search's column, over a batch of it alone.
    filters: Vec<(Col, Arc<dyn PhysicalExpr>, Field)>,
    /// The vertex tables a cross join pairs with the rest of its rows, if a
    /// rule left one (see [`Tree::cross`]).
    crossed: Vec<usize>,
}

struct LeafPlan {
    plan: Plan,
    /// Whether it is read as the probe side of a join.
    probe: bool,
}

impl LeafPlan {
    fn search(&self) -> Option<&PathSearchExec> {
        self.plan.downcast_ref::<PathSearchExec>()
    }
}

/// A subtree: its columns, and its leaves in the order its rows come by.
struct Subtree {
    columns: Vec<Col>,
    order: Vec<usize>,
}

/// The column of `input` that `expr` gives: itself, or as another type of
/// string, which has the same values.
fn column(expr: &Arc<dyn PhysicalExpr>, input: &Plan) -> Option<usize> {
    if let Some(cast) = expr.downcast_ref::<CastExpr>() {
        let from = cast.expr().data_type(&input.schema()).ok()?;
        return match is_string(&from) && is_string(cast.cast_type()) {
            true => column(cast.expr(), input),
            false => None,
        };
    }
    expr.downcast_ref::<Column>().map(Column::index)
}

fn is_string(data_type: &DataType) -> bool {
    matches!(
        data_type,
        DataType::Utf8 | DataType::Utf8View | DataType::LargeUtf8
    )
}

impl Tree {
    fn add(&mut self, plan: &Plan, probe: bool, top: bool) -> Option<Subtree> {
        if let Some(join) = plan.downcast_ref::<HashJoinExec>() {
            if *join.join_type() != JoinType::Inner
                || join.filter().is_some()
                || join.null_equality() != NullEquality::NullEqualsNothing
                || join.null_aware
                || (join.fetch().is_some() && !top)
            {
                return None;
            }
            let build = self.add(join.left(), false, false)?;
            let probe = self.add(join.right(), true, false)?;
            for (l, r) in join.on() {
                self.equal.push((
                    build.columns[column(l, join.left())?],
                    probe.columns[column(r, join.right())?],
                ));
            }
            let mut columns = build.columns;
            columns.extend(probe.columns);
            if let Some(kept) = &join.projection {
                columns = kept.iter().map(|&i| columns[i]).collect();
            }
            // The probe side's rows, and for each the build side's.
            let mut order = probe.order;
            order.extend(build.order);
            return Some(Subtree { columns, order });
        }
        if let Some(join) = plan.downcast_ref::<CrossJoinExec>() {
            return self.cross(join);
        }
        if let Some(repartition) = plan.downcast_ref::<RepartitionExec>() {
            return self.add(repartition.input(), probe, false);
        }
        if let Some(merge) = plan.downcast_ref::<CoalescePartitionsExec>() {
            if merge.fetch().is_none() {
                return self.add(merge.input(), probe, false);
            }
        }
        let searches = plan
            .exists(|node| Ok(node.downcast_ref::<PathSearchExec>().is_some()))
            .ok()?;
        if let Some(filter) = plan.downcast_ref::<FilterExec>().filter(|_| searches) {
            if filter.fetch().is_some() {
                return None;
            }
            let mut inner = self.add(filter.input(), probe, false)?;
            for predicate in split_conjunction(filter.predicate()) {
                self.condition(predicate, &inner.columns, filter.input())?;
            }
            if let Some(kept) = filter.projection() {
                inner.columns = kept.iter().map(|&i| inner.columns[i]).collect();
            }
            return Some(inner);
        }
        let columns: Vec<usize> = match plan.downcast_ref::<PathSearchExec>() {
            Some(search) => search.columns().indices().collect(),
            None if searches => {
                // Between the joins, columns put in another order.
                let projection = plan.downcast_ref::<ProjectionExec>()?;
                let of: Vec<usize> = projection
                    .expr()
                    .iter()
                    .map(|e| column(&e.expr, projection.input()))
                    .collect::<Option<_>>()?;
                let mut inner = self.add(projection.input(), probe, false)?;
                inner.columns = of.into_iter().map(|i| inner.columns[i]).collect();
                return Some(inner);
            }
            None => (0..plan.schema().fields().len()).collect(),
        };
        // A relation that is a join of its own is left to the joins.
        let joins = plan.exists(|node| Ok(node.children().len() > 1)).ok()?;
        if joins && plan.downcast_ref::<PathSearchExec>().is_none() {
            return None;
        }
        let leaf = self.leaves.len();
        self.leaves.push(LeafPlan {
            plan: Arc::clone(plan),
            probe,
        });
        Some(Subtree {
            columns: columns.into_iter().map(|c| (leaf, c)).collect(),
            order: vec![leaf],
        })
    }
}

impl Tree {
    /// A vertex table paired with every row of the rest, for a join above to
    /// keep the pairs that match. A match is not lowered to one: its relations
    /// are joined along its edges (URSA-215). This is for a plan whose joins
    /// another rule put in an order of its own.
    ///
    /// A cross join's rows come in an order that depends on its batches. But
    /// where the leaves before the table bind its node, one of its rows is
    /// left, and the rest is in its own order: [`chain`] checks for that.
    fn cross(&mut self, join: &CrossJoinExec) -> Option<Subtree> {
        let left = self.add(join.left(), false, false)?;
        let right = self.add(join.right(), true, false)?;
        let is_table = |side: &Subtree| match side.order[..] {
            [leaf] => self.leaves[leaf].search().is_none(),
            _ => false,
        };
        let (table, rest) = match (is_table(&left), is_table(&right)) {
            (true, _) => (left.order, right.order),
            (_, true) => (right.order, left.order),
            _ => return None,
        };
        self.crossed.extend(&table);
        let mut columns = left.columns;
        columns.extend(right.columns);
        Some(Subtree {
            columns,
            order: [table, rest].concat(),
        })
    }

    /// Keep `predicate`, on `input`'s rows of `columns`, if it is a condition
    /// on one node's id.
    fn condition(
        &mut self,
        predicate: &Arc<dyn PhysicalExpr>,
        columns: &[Col],
        input: &Plan,
    ) -> Option<()> {
        let mut read = collect_columns(predicate).into_iter();
        let one = read.next()?;
        if read.next().is_some() || is_volatile(predicate) {
            return None;
        }
        let (leaf, column) = columns[one.index()];
        self.leaves[leaf].search()?;
        if column != START && column != END {
            return None;
        }
        let alone = Arc::clone(predicate)
            .transform_up(|e| match e.downcast_ref::<Column>() {
                Some(c) => Ok(Transformed::yes(
                    Arc::new(Column::new(c.name(), 0)) as Arc<dyn PhysicalExpr>
                )),
                None => Ok(Transformed::no(e)),
            })
            .data()
            .ok()?;
        let field = input.schema().field(one.index()).clone();
        self.filters.push(((leaf, column), alone, field));
        Some(())
    }
}

/// The search whose last nodes, each once, are all `starts` gives.
fn reached_by(starts: &Plan) -> Option<&PathSearchExec> {
    let mut plan = starts;
    let mut at = 0;
    loop {
        if let Some(search) = plan.downcast_ref::<PathSearchExec>() {
            let given: Vec<usize> = search.columns().indices().collect();
            return (*given.get(at)? == END).then_some(search);
        }
        if plan.fetch().is_some() {
            return None;
        }
        if let Some(aggregate) = plan.downcast_ref::<AggregateExec>() {
            let groups = aggregate.group_expr();
            if !groups.is_single()
                || !aggregate.aggr_expr().is_empty()
                || aggregate.limit_options().is_some()
            {
                return None;
            }
            at = column(&groups.expr().get(at)?.0, aggregate.input())?;
        } else if let Some(projection) = plan.downcast_ref::<ProjectionExec>() {
            at = column(&projection.expr().get(at)?.expr, projection.input())?;
        } else if plan.downcast_ref::<SortExec>().is_none()
            && plan.downcast_ref::<SortPreservingMergeExec>().is_none()
            && plan.downcast_ref::<CoalescePartitionsExec>().is_none()
            && plan.downcast_ref::<RepartitionExec>().is_none()
        {
            return None;
        }
        plan = *plan.children().first()?;
    }
}

/// Whether two searches are copies of one: lowered as one, and still from the
/// same nodes, whatever the optimizer made of each.
fn is_copy(a: &PathSearchExec, b: &PathSearchExec) -> bool {
    a.number() == b.number() && a.same_index(b) && inputs(a) == inputs(b)
}

/// The plans of a search's start and target nodes, as text. The optimizer
/// numbers the expressions it computes once afresh for each copy
/// (`__common_expr_7`); columns are by their index too, so the numbers go.
fn inputs(search: &PathSearchExec) -> String {
    const COMMON: &str = "__common_expr_";
    let mut text = String::new();
    for plan in std::iter::once(search.starts()).chain(search.targets()) {
        let shown = displayable(plan.as_ref()).indent(false).to_string();
        let mut parts = shown.split(COMMON);
        text.push_str(parts.next().unwrap_or_default());
        for part in parts {
            text.push_str(COMMON);
            text.push_str(part.trim_start_matches(|c: char| c.is_ascii_digit()));
        }
        text.push('\n');
    }
    text
}

/// The searches among `leaves`, first to last, if they make one chain.
fn hops(leaves: &[LeafPlan]) -> Option<Vec<usize>> {
    let searches: Vec<(usize, &PathSearchExec)> = leaves
        .iter()
        .enumerate()
        .filter_map(|(i, leaf)| leaf.search().map(|s| (i, s)))
        .collect();
    let (_, one) = searches.first()?;
    let mut after: HashMap<u64, usize> = HashMap::new();
    let mut first = None;
    for &(leaf, search) in &searches {
        if *search.search() != Search::one_edge(search.search().direction)
            || search.targets().is_some()
            || !search.same_index(one)
        {
            return None;
        }
        let from = reached_by(search.starts())
            .filter(|from| searches.iter().any(|(_, other)| is_copy(from, other)));
        let taken = match from {
            Some(from) => after.insert(from.number(), leaf),
            None => first.replace(leaf),
        };
        if taken.is_some() {
            return None;
        }
    }
    let mut chain = vec![first?];
    while let Some(next) = after.remove(&leaves[*chain.last()?].search()?.number()) {
        chain.push(next);
    }
    (chain.len() == searches.len()).then_some(chain)
}

/// The operator for the join tree under `node`, if it is one chain's (see the
/// module docs).
fn chain(node: &Plan) -> Option<PatternExpandExec> {
    node.downcast_ref::<HashJoinExec>()?;
    // An operator above may count on an order the plan says the rows have.
    if node.output_ordering().is_some() {
        return None;
    }
    let mut tree = Tree::default();
    let top = tree.add(node, false, true)?;
    let hops = hops(&tree.leaves)?;
    let root = tree.leaves[hops[0]].search()?;

    // The columns each node of the chain is, by the joins: a search's start
    // and end apart, then joined as the joins say.
    let mut class: HashMap<Col, usize> = HashMap::new();
    for (i, &leaf) in hops.iter().enumerate() {
        class.insert((leaf, START), 2 * i);
        class.insert((leaf, END), 2 * i + 1);
    }
    let mut fresh = 2 * hops.len();
    for &(a, b) in &tree.equal {
        let mut of = |c: Col| {
            *class.entry(c).or_insert_with(|| {
                fresh += 1;
                fresh
            })
        };
        let (a, b) = (of(a), of(b));
        class.values_mut().filter(|c| **c == b).for_each(|c| *c = a);
    }
    let node_class = |i: usize| match i {
        0 => class[&(hops[0], START)],
        i => class[&(hops[i - 1], END)],
    };
    let nodes: Vec<usize> = (0..=hops.len()).map(node_class).collect();
    for (i, class_i) in nodes.iter().enumerate() {
        // Each search starts where the one before it ends, and no two nodes
        // are made equal.
        if i > 0 && i < hops.len() && class[&(hops[i], START)] != *class_i {
            return None;
        }
        if nodes[..i].contains(class_i) {
            return None;
        }
    }

    // Every other leaf is joined by one column to one node.
    let mut vertices: Vec<VertexLeaf> = Vec::new();
    let mut place = vec![Leaf::Hop(0); tree.leaves.len()];
    for (i, leaf) in tree.leaves.iter().enumerate() {
        if let Some(hop) = hops.iter().position(|&h| h == i) {
            place[i] = Leaf::Hop(hop);
            continue;
        }
        let mut keys = class.iter().filter(|((l, _), _)| *l == i);
        let (&(_, key), of) = keys.next()?;
        if keys.next().is_some() {
            return None;
        }
        let schema = leaf.plan.schema();
        let data_type = schema.field(key).data_type();
        if data_type != &DataType::Int64 && !is_string(data_type) {
            return None;
        }
        let numbered = root
            .numbering_keys()
            .is_some_and(|keys| same_file(keys, &leaf.plan));
        if leaf.probe && !numbered {
            return None;
        }
        if tree.crossed.contains(&i) {
            // One row a node, as the vertex table's, some left out or not.
            // `walkable` checks that a leaf before any but the first binds it.
            let unique = root
                .numbering_keys()
                .is_some_and(|keys| rows_of(&leaf.plan, keys));
            if !unique || top.order[0] == i {
                return None;
            }
        }
        place[i] = Leaf::Vertex(vertices.len());
        vertices.push(VertexLeaf {
            plan: Arc::clone(&leaf.plan),
            key,
            node: nodes.iter().position(|n| n == of)?,
            numbered,
        });
    }
    let order: Vec<Leaf> = top.order.iter().map(|&leaf| place[leaf]).collect();
    if !walkable(&order, &vertices) {
        return None;
    }
    let output = top
        .columns
        .iter()
        .map(|&(leaf, column)| match (place[leaf], column) {
            (Leaf::Hop(h), START) => Some(Output::Node(h)),
            (Leaf::Hop(h), END) => Some(Output::Node(h + 1)),
            (Leaf::Hop(_), _) => None,
            (Leaf::Vertex(leaf), column) => Some(Output::Vertex { leaf, column }),
        })
        .collect::<Option<Vec<_>>>()?;
    let filters = tree
        .filters
        .iter()
        .map(|((leaf, column), predicate, field)| {
            let Leaf::Hop(hop) = place[*leaf] else {
                return None;
            };
            Some(NodeFilter {
                node: if *column == START { hop } else { hop + 1 },
                predicate: Arc::clone(predicate),
                id: Arc::new(Schema::new(vec![field.clone()])),
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let directions = hops
        .iter()
        .map(|&h| Some(tree.leaves[h].search()?.search().direction))
        .collect::<Option<Vec<_>>>()?;
    Some(PatternExpandExec::new(
        Arc::new(root.alone()),
        vertices,
        Chain {
            hops: directions,
            order,
            filters,
            output,
        },
        node.fetch(),
        node.schema(),
        1,
    ))
}

/// Whether each leaf after the first has a node the ones before it bind: a
/// hop one of its two, a vertex table its own.
fn walkable(order: &[Leaf], vertices: &[VertexLeaf]) -> bool {
    let mut bound: Vec<usize> = Vec::new();
    for (i, leaf) in order.iter().enumerate() {
        match *leaf {
            Leaf::Hop(h) => {
                if i > 0 && bound.contains(&h) == bound.contains(&(h + 1)) {
                    return false;
                }
                bound.extend([h, h + 1]);
            }
            Leaf::Vertex(v) => {
                if i > 0 && !bound.contains(&vertices[v].node) {
                    return false;
                }
                bound.push(vertices[v].node);
            }
        }
    }
    true
}

/// `plan` with one result for the copies of each search in it.
fn share(plan: Plan) -> Result<Plan> {
    struct Copies {
        n: usize,
        columns: Columns,
        inputs: String,
        /// Whether they are all still the same search.
        same: bool,
    }
    let mut copies: HashMap<u64, Copies> = HashMap::new();
    plan.apply(|node| {
        if let Some(search) = node.downcast_ref::<PathSearchExec>() {
            let inputs = inputs(search);
            match copies.get_mut(&search.number()) {
                Some(copies) => {
                    copies.n += 1;
                    copies.columns = copies.columns.union(search.columns())?;
                    copies.same &= copies.inputs == inputs;
                }
                None => {
                    let first = Copies {
                        n: 1,
                        columns: search.columns().clone(),
                        inputs,
                        same: true,
                    };
                    copies.insert(search.number(), first);
                }
            }
        }
        Ok(TreeNodeRecursion::Continue)
    })?;
    let shared: HashMap<u64, Arc<SharedSearch>> = copies
        .into_iter()
        .filter(|(_, c)| c.n > 1 && c.same)
        .map(|(number, c)| {
            (number, {
                let run = SharedRun::new(c.n);
                Arc::new(SharedSearch {
                    columns: c.columns,
                    run,
                })
            })
        })
        .collect();
    if shared.is_empty() {
        return Ok(plan);
    }
    plan.transform_up(|node| {
        let search = node.downcast_ref::<PathSearchExec>();
        match search.and_then(|s| Some((s, shared.get(&s.number())?))) {
            Some((search, shared)) => Ok(Transformed::yes(Arc::new(
                search.sharing(Arc::clone(shared)),
            ) as Plan)),
            None => Ok(Transformed::no(node)),
        }
    })
    .data()
}
