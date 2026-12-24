//! Counting a match on the graph index without a row for each (URSA-80): the
//! logical optimizer rule.
//!
//! [`super::factorized`] counts a match planned as joins. A match that is one
//! relation of the graph index has no join to factor: a triangle
//! ([`super::triangles`]), or the walks of a quantified edge
//! ([`super::path_search`]). [`MatchCount`] rewrites an aggregate of nothing
//! but `count(*)` over one:
//!
//! - over a triangle, with no `GROUP BY`: the kernel counts, and gives one
//!   number;
//! - over the walks of `-[]->{m,n}` (no selector, `WALK`), grouped by nothing
//!   or by any of the length and one end: a [`WalkCountNode`], which counts
//!   the walks at each node, length by length ([`super::walk_count`]).
//!
//! Between the aggregate and the relation there may be projections, aliases
//! and filters. A filter on a walk's first node goes to the search's start
//! nodes, and one on its last to its targets, when it has them; any other
//! column a filter reads is counted by as well, and the filter is applied to
//! the counts.
//!
//! Not rewritten: a count by both ends of a walk, paths of any other mode
//! (`TRAIL`, `SIMPLE` and `ACYCLIC` depend on the whole path) or with a
//! selector, a single edge (`{1,1}`, which has no paths to multiply), and a
//! match that still joins a vertex table for a node's other properties.

use std::collections::BTreeSet;
use std::sync::Arc;

use datafusion::common::tree_node::Transformed;
use datafusion::common::{Column, DFSchema, Result};
use datafusion::functions_aggregate::sum::sum;
use datafusion::logical_expr::utils::{conjunction, split_conjunction};
use datafusion::logical_expr::{
    cast, col, Aggregate, Expr, Extension, LogicalPlan, LogicalPlanBuilder,
};
use datafusion::optimizer::{ApplyOrder, OptimizerConfig, OptimizerRule};

use super::factorized::{by_position, in_place_of, is_count_star, through};
use super::path_search::{PathSearchNode, END, LENGTH, START};
use super::pattern::{Mode, Selector};
use super::schema_metadata::SchemaMetadataNode;
use super::triangles::{TriangleNode, MATCHES};
use super::walk_count::{By, WalkCountNode, WALKS};

/// The logical optimizer rule (see the module docs).
#[derive(Debug, Default)]
pub struct MatchCount;

impl OptimizerRule for MatchCount {
    fn name(&self) -> &str {
        "ursa_match_count"
    }

    fn apply_order(&self) -> Option<ApplyOrder> {
        Some(ApplyOrder::TopDown)
    }

    fn rewrite(
        &self,
        plan: LogicalPlan,
        config: &dyn OptimizerConfig,
    ) -> Result<Transformed<LogicalPlan>> {
        let LogicalPlan::Aggregate(aggregate) = &plan else {
            return Ok(Transformed::no(plan));
        };
        if !crate::options::match_kernels(&config.options()) {
            return Ok(Transformed::no(plan));
        }
        match rewrite_count(aggregate)? {
            Some(rewritten) => Ok(Transformed::yes(rewritten)),
            None => Ok(Transformed::no(plan)),
        }
    }
}

fn rewrite_count(aggregate: &Aggregate) -> Result<Option<LogicalPlan>> {
    if aggregate.aggr_expr.is_empty() || !aggregate.aggr_expr.iter().all(is_count_star) {
        return Ok(None);
    }
    let keys: Vec<Expr> = aggregate
        .group_expr
        .iter()
        .map(|e| e.clone().unalias())
        .collect();
    if !keys.iter().all(|e| matches!(e, Expr::Column(_))) {
        return Ok(None); // an expression, or grouping sets
    }
    let Some(found) = relation_below(&aggregate.input, keys, Vec::new())? else {
        return Ok(None);
    };
    if found
        .keys
        .iter()
        .chain(&found.filters)
        .any(Expr::is_volatile)
    {
        return Ok(None);
    }
    let node = found.node.as_any();
    if let Some(triangle) = node.downcast_ref::<TriangleNode>() {
        if triangle.counted || !found.keys.is_empty() || !found.filters.is_empty() {
            return Ok(None);
        }
        let plan = LogicalPlan::Extension(Extension {
            node: Arc::new(triangle.count()?),
        });
        // One row, or none for no matches: summed, for the row of the 0.
        let plan = LogicalPlanBuilder::from(plan)
            .aggregate(Vec::<Expr>::new(), vec![sum(col(MATCHES)).alias(MATCHES)])?
            .build()?;
        return in_place_of(aggregate, plan, Vec::new(), col(MATCHES)).map(Some);
    }
    match node.downcast_ref::<PathSearchNode>() {
        Some(search) => count_walks(aggregate, search, found.keys, found.filters),
        None => Ok(None),
    }
}

/// A relation of the graph index, with the group columns and the filters
/// above it as expressions over its schema.
struct Found<'a> {
    node: &'a dyn datafusion::logical_expr::UserDefinedLogicalNode,
    keys: Vec<Expr>,
    filters: Vec<Expr>,
}

/// The relation `plan` gives the rows of, looked for through projections,
/// aliases and filters. `keys` and `filters` are over `plan`'s schema.
fn relation_below(
    plan: &LogicalPlan,
    keys: Vec<Expr>,
    filters: Vec<Expr>,
) -> Result<Option<Found<'_>>> {
    let renamed = |from: &DFSchema, to: &DFSchema| -> Result<(Vec<Expr>, Vec<Expr>)> {
        Ok((
            by_position(&keys, from, to)?,
            by_position(&filters, from, to)?,
        ))
    };
    match plan {
        LogicalPlan::Projection(p) => {
            let below = |exprs: &[Expr]| {
                exprs
                    .iter()
                    .map(|e| through(e, p.schema.as_ref(), |i| p.expr[i].clone().unalias()))
                    .collect::<Result<Vec<_>>>()
            };
            relation_below(&p.input, below(&keys)?, below(&filters)?)
        }
        LogicalPlan::SubqueryAlias(s) => {
            let (keys, filters) = renamed(&s.schema, s.input.schema())?;
            relation_below(&s.input, keys, filters)
        }
        LogicalPlan::Filter(f) => {
            let mut filters = filters;
            filters.extend(split_conjunction(&f.predicate).into_iter().cloned());
            relation_below(&f.input, keys, filters)
        }
        LogicalPlan::Extension(Extension { node }) => {
            if let Some(m) = node.as_any().downcast_ref::<SchemaMetadataNode>() {
                let (keys, filters) = renamed(node.schema(), m.input.schema())?;
                return relation_below(&m.input, keys, filters);
            }
            Ok(Some(Found {
                node: node.as_ref(),
                keys,
                filters,
            }))
        }
        _ => Ok(None),
    }
}

/// `aggregate`, the walks of `search` that `filters` keep counted by `keys`,
/// if they can be (see the module docs).
fn count_walks(
    aggregate: &Aggregate,
    search: &PathSearchNode,
    keys: Vec<Expr>,
    filters: Vec<Expr>,
) -> Result<Option<LogicalPlan>> {
    let quantifier = search.search.quantifier;
    if search.search.mode != Mode::Walk
        || search.search.selector != Selector::All
        || (quantifier.min, quantifier.max) == (1, Some(1))
        || quantifier.max.is_none()
    {
        return Ok(None);
    }
    // The columns an expression reads: a subquery's own are not seen here.
    let reads = |e: &Expr| -> Option<BTreeSet<String>> {
        let subquery = datafusion::common::tree_node::TreeNode::exists(e, |e| {
            Ok(matches!(
                e,
                Expr::ScalarSubquery(_) | Expr::InSubquery(_) | Expr::Exists(_)
            ))
        });
        (!subquery.unwrap_or(true)).then(|| {
            e.column_refs()
                .into_iter()
                .map(|c| c.name.clone())
                .collect()
        })
    };
    let mut search = search.clone();
    let mut read = BTreeSet::new();
    let mut kept = Vec::new();
    for filter in filters {
        let Some(columns) = reads(&filter) else {
            return Ok(None);
        };
        let only = |name: &str| columns.len() == 1 && columns.contains(name);
        // The start nodes' keys are the paths' first nodes, and the targets'
        // their last, so a filter keeps the same ones there.
        if only(START) {
            search.starts = filtered(&search, START, &search.starts, &filter)?;
            continue;
        }
        if let (true, Some(targets)) = (only(END), &search.targets) {
            search.targets = Some(filtered(&search, END, targets, &filter)?);
            continue;
        }
        read.extend(columns);
        kept.push(filter);
    }
    for key in &keys {
        match reads(key) {
            Some(columns) => read.extend(columns),
            None => return Ok(None),
        }
    }
    let by = By {
        start: read.remove(START),
        end: read.remove(END),
        length: read.remove(LENGTH),
    };
    if !read.is_empty() || (by.start && by.end) {
        return Ok(None);
    }
    // Each group is one of the node's rows when the keys are its columns,
    // all of them; else its rows are summed.
    let mut columns: Vec<&str> = keys
        .iter()
        .filter_map(|k| match k {
            Expr::Column(c) => Some(c.name.as_str()),
            _ => None,
        })
        .collect();
    let bare = columns.len() == keys.len() && !keys.is_empty();
    columns.sort_unstable();
    columns.dedup();
    let one_row_each = bare && columns.len() == by.columns().count();
    let node = WalkCountNode::try_new(search, by, !one_row_each)?;
    let mut plan = LogicalPlanBuilder::from(LogicalPlan::Extension(Extension {
        node: Arc::new(node),
    }));
    if let Some(predicate) = conjunction(kept) {
        plan = plan.filter(predicate)?;
    }
    if one_row_each {
        return in_place_of(aggregate, plan.build()?, keys, col(WALKS)).map(Some);
    }
    let names: Vec<String> = (0..keys.len()).map(|i| format!("__ursa_wk{i}")).collect();
    let groups = keys.into_iter().zip(&names).map(|(k, n)| k.alias(n));
    let plan = plan
        .aggregate(groups, vec![sum(col(WALKS)).alias(WALKS)])?
        .build()?;
    let keys = names.iter().map(|n| col(n.as_str())).collect();
    in_place_of(aggregate, plan, keys, col(WALKS)).map(Some)
}

/// `nodes`, the start or target keys of `search`, without the ones `filter`
/// drops, which reads nothing but the search's column `column`. The search
/// reads the keys as its columns' type (`Utf8` of a `Utf8View` key), and so
/// does the filter.
fn filtered(
    search: &PathSearchNode,
    column: &str,
    nodes: &Arc<LogicalPlan>,
    filter: &Expr,
) -> Result<Arc<LogicalPlan>> {
    let schema = datafusion::logical_expr::UserDefinedLogicalNodeCore::schema(search);
    let given = schema.field_with_unqualified_name(column)?.data_type();
    let (qualifier, field) = nodes.schema().qualified_field(0);
    let key = Expr::Column(Column::new(qualifier.cloned(), field.name()));
    let key = match given == field.data_type() {
        true => key,
        false => cast(key, given.clone()),
    };
    let filter = through(filter, schema, |_| key.clone())?;
    LogicalPlanBuilder::from(nodes.as_ref().clone())
        .filter(filter)?
        .build()
        .map(Arc::new)
}
