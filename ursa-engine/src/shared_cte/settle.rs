//! Which CTEs of a statement are shared (see the module docs).

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use datafusion::catalog::cte_worktable::CteWorkTable;
use datafusion::common::tree_node::{Transformed, TransformedResult, TreeNode, TreeNodeRecursion};
use datafusion::common::{Column, DFSchemaRef, TableReference};
use datafusion::datasource::source_as_provider;
use datafusion::error::Result;
use datafusion::logical_expr::logical_plan::Projection;
use datafusion::logical_expr::{Expr, Extension, LogicalPlan};

use super::node::SharedCte;
use crate::graph::{holds_graph_node, GraphAlgorithmNode, GraphTraversalNode};

/// The CTEs of one statement, each with the alias that marks its query.
#[derive(Debug, Default)]
pub struct Marks(Vec<Mark>);

#[derive(Debug)]
struct Mark {
    name: String,
    materialized: bool,
}

const MARK: &str = "__ursa_cte_";

impl Marks {
    /// The alias to give the query of the CTE `name`, written `AS
    /// MATERIALIZED` or not.
    pub fn mark(&mut self, name: String, materialized: bool) -> String {
        self.0.push(Mark { name, materialized });
        format!("{MARK}{}", self.0.len() - 1)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Which CTE's query `plan` is, and that query, if it is a marked one.
    fn read<'a>(&self, plan: &'a LogicalPlan) -> Option<(usize, &'a Arc<LogicalPlan>)> {
        let LogicalPlan::SubqueryAlias(alias) = plan else {
            return None;
        };
        let TableReference::Bare { table } = &alias.alias else {
            return None;
        };
        let cte: usize = table.strip_prefix(MARK)?.parse().ok()?;
        (cte < self.0.len()).then_some((cte, &alias.input))
    }
}

/// How often a reference in a recursive term counts, or in a graph call made
/// for each row of a `LATERAL` join: it is read again at each step or call.
const MANY: usize = 2;

/// What a plan holds outside the CTEs it reads.
#[derive(Default)]
struct Holds {
    /// The CTEs it reads, and how often.
    reads: HashMap<usize, usize>,
    /// The first plan met of each.
    queries: HashMap<usize, Arc<LogicalPlan>>,
    /// A volatile function, or a graph algorithm or traversal.
    once: bool,
    /// Rows that depend on where the plan is read: a column of an outer
    /// query, or the working table of a recursive CTE around it.
    elsewhere: bool,
    /// The recursive CTEs whose working tables it reads.
    working: BTreeSet<String>,
}

impl Holds {
    fn of(plan: &LogicalPlan, marks: &Marks) -> Result<Self> {
        let mut holds = Self::default();
        holds.look(plan, marks, 1, &mut Vec::new())?;
        Ok(holds)
    }

    /// Look through `plan`, read `times` times, where the columns of `scopes`
    /// are an outer query's.
    fn look(
        &mut self,
        plan: &LogicalPlan,
        marks: &Marks,
        times: usize,
        scopes: &mut Vec<DFSchemaRef>,
    ) -> Result<()> {
        if let Some((cte, query)) = marks.read(plan) {
            *self.reads.entry(cte).or_default() += times;
            self.queries.entry(cte).or_insert_with(|| Arc::clone(query));
            return Ok(());
        }
        match plan {
            LogicalPlan::RecursiveQuery(query) => {
                self.look(&query.static_term, marks, times, scopes)?;
                let outside = std::mem::take(&mut self.working);
                self.look(&query.recursive_term, marks, times * MANY, scopes)?;
                self.working.remove(&query.name);
                self.working.extend(outside);
                return Ok(());
            }
            LogicalPlan::TableScan(scan) => {
                if let Ok(table) = source_as_provider(&scan.source) {
                    if let Some(table) = table.downcast_ref::<CteWorkTable>() {
                        self.working.insert(table.name().to_string());
                    }
                }
            }
            LogicalPlan::Extension(Extension { node }) => {
                let any = node.as_any();
                self.once |= any.is::<GraphAlgorithmNode>() || any.is::<GraphTraversalNode>();
            }
            _ => {}
        }
        for expr in plan.expressions() {
            expr.apply(|e| {
                self.once |= e.is_volatile_node();
                if let Expr::OuterReferenceColumn(_, column) = e {
                    let known = |s: &DFSchemaRef| s.maybe_index_of_column(column).is_some();
                    self.elsewhere |= !scopes.iter().any(known);
                }
                Ok(TreeNodeRecursion::Continue)
            })?;
        }
        // A subquery refers to the columns of the node it is in; a lateral
        // one to those of the join.
        let outside = scopes.len();
        let inputs = plan.inputs();
        scopes.extend(inputs.iter().map(|input| Arc::clone(input.schema())));
        let mut looked = Ok(());
        plan.apply_subqueries(|subquery| {
            looked = self.look(subquery, marks, times, scopes);
            Ok(match looked {
                Ok(()) => TreeNodeRecursion::Continue,
                Err(_) => TreeNodeRecursion::Stop,
            })
        })?;
        looked?;
        if !matches!(plan, LogicalPlan::Join(_)) {
            scopes.truncate(outside);
        }
        let calls = matches!(plan, LogicalPlan::Join(join) if holds_graph_node(&join.right));
        for (i, input) in inputs.into_iter().enumerate() {
            let times = if calls && i == 1 { times * MANY } else { times };
            self.look(input, marks, times, scopes)?;
        }
        scopes.truncate(outside);
        Ok(())
    }
}

/// `plan`, of a statement whose CTEs are marked with `marks`, with those that
/// are read more than once and must be the same each time shared, and the
/// marks of the others taken out (see the module docs).
pub fn settle(plan: LogicalPlan, marks: &Marks) -> Result<LogicalPlan> {
    let main = Holds::of(&plan, marks)?;
    if main.reads.is_empty() {
        return Ok(plan);
    }
    let mut ctes: HashMap<usize, Holds> = HashMap::new();
    let mut inside_out = Vec::new();
    for (&cte, query) in &main.queries {
        visit(cte, query, marks, &mut ctes, &mut inside_out)?;
    }

    // What holds of the CTEs that a CTE reads holds of it.
    for &cte in &inside_out {
        let holds = &ctes[&cte];
        let read = || holds.reads.keys().map(|read| &ctes[read]);
        let once = holds.once || read().any(|cte| cte.once);
        let elsewhere =
            holds.elsewhere || !holds.working.is_empty() || read().any(|cte| cte.elsewhere);
        let holds = ctes.get_mut(&cte).expect("visited");
        (holds.once, holds.elsewhere) = (once, elsewhere);
    }

    // From the outside in, so that how often a CTE is read is known when it
    // is its turn.
    let mut reads = main.reads.clone();
    let mut shared = BTreeSet::new();
    for &cte in inside_out.iter().rev() {
        let holds = &ctes[&cte];
        let times = reads.get(&cte).copied().unwrap_or(0);
        let share = times > 1 && (marks.0[cte].materialized || holds.once) && !holds.elsewhere;
        if share {
            shared.insert(cte);
        }
        for (&read, &each) in &holds.reads {
            let all = if share {
                each
            } else {
                each.saturating_mul(times)
            };
            let reads = reads.entry(read).or_default();
            *reads = reads.saturating_add(all);
        }
    }

    let mut settled: HashMap<usize, LogicalPlan> = HashMap::new();
    let mut queries = main.queries;
    for holds in ctes.into_values() {
        queries.extend(holds.queries);
    }
    for cte in inside_out {
        let query = unmarked(queries[&cte].as_ref().clone(), marks, &settled)?;
        let query = if shared.contains(&cte) {
            SharedCte::new(marks.0[cte].name.clone(), Arc::new(query)).into_plan()
        } else {
            query
        };
        settled.insert(cte, query);
    }
    unmarked(plan, marks, &settled)
}

/// Look through the CTE `cte` and the ones it reads, adding each to `order`
/// after those.
fn visit(
    cte: usize,
    query: &Arc<LogicalPlan>,
    marks: &Marks,
    ctes: &mut HashMap<usize, Holds>,
    order: &mut Vec<usize>,
) -> Result<()> {
    if ctes.contains_key(&cte) {
        return Ok(());
    }
    let holds = Holds::of(query, marks)?;
    let queries = holds.queries.clone();
    ctes.insert(cte, holds);
    for (read, query) in &queries {
        visit(*read, query, marks, ctes, order)?;
    }
    order.push(cte);
    Ok(())
}

/// `plan` with what `settled` says in place of each marked query.
fn unmarked(
    plan: LogicalPlan,
    marks: &Marks,
    settled: &HashMap<usize, LogicalPlan>,
) -> Result<LogicalPlan> {
    let done = |plan| Transformed::new(plan, true, TreeNodeRecursion::Jump);
    plan.transform_down_with_subqueries(|node| {
        if let Some((cte, _)) = marks.read(&node) {
            return Ok(done(settled[&cte].clone()));
        }
        // `WITH t(a, b) AS (…)` names the columns in a projection over the
        // query, which refers to them by the mark.
        if let LogicalPlan::Projection(projection) = &node {
            if let Some((cte, _)) = marks.read(&projection.input) {
                let query = settled[&cte].clone();
                let (marked, own) = (projection.input.schema(), query.schema());
                let exprs = projection.expr.iter().map(|expr| {
                    let column = |e: Expr| match &e {
                        Expr::Column(c) => match marked.maybe_index_of_column(c) {
                            Some(i) => {
                                Transformed::yes(Expr::Column(Column::from(own.qualified_field(i))))
                            }
                            None => Transformed::no(e),
                        },
                        _ => Transformed::no(e),
                    };
                    expr.clone().transform_up(|e| Ok(column(e))).data()
                });
                let exprs = exprs.collect::<Result<Vec<_>>>()?;
                let projection = Projection::try_new(exprs, Arc::new(query))?;
                return Ok(done(LogicalPlan::Projection(projection)));
            }
        }
        Ok(Transformed::no(node))
    })
    .data()
}
