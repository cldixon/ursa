//! The rows a limit keeps from a graph function's result, the same on every
//! run and at any partition count or batch size (URSA-108).
//!
//! SQL leaves the order of rows that tie on an `ORDER BY` open, but Ursa
//! gives the same output for the same query however many threads run it.
//! `SELECT * FROM degree(g) WHERE degree > 2 ORDER BY degree LIMIT 20` did
//! not: DataFusion spreads the result's batches over partitions with a
//! round-robin repartition under the filter (or under a computed column the
//! sort reads), each partition's top-k sort keeps the first of the rows that
//! tie, and which rows a partition sees first, and how the partitions' rows
//! are merged, change with the run, the partition count and the batch size.
//! Even on one partition a top-k sort gives the rows that tie in an order
//! that follows its heap, and so the batch size.
//!
//! [`TieOrder`] settles ties by the function's own row order. Where a top-k
//! sort is above a [`GraphAlgorithmExec`] of one row per node, with only
//! operators between that pass its rows through (filters, projections,
//! repartitions), the algorithm also gives each row's number in its result
//! (its node's original, first-seen number) as a last column, which the
//! operators between carry along, the sort and the merge of its partitions
//! read as a last key, and a projection drops above them. Rows that do not
//! tie are sorted as they were; rows that tie come in the order the
//! function gives them, the rows a single partition kept, and nothing is
//! taken from the parallel filter.
//!
//! A `LIMIT` without `ORDER BY` keeps the first rows to reach it. Over a
//! round-robin repartition those change from run to run; with nothing to
//! sort by, the repartitions between such a limit and the algorithm are
//! taken out, so the limit keeps the first rows in the function's order.
//! The rows are counted as they come, so a limit stops reading early and
//! there is little to run in parallel.
//!
//! A shared CTE ([`crate::shared_cte`]) stands between an algorithm and the
//! sorts over it. Where only such operators are between the algorithm and
//! the whole CTE, [`in_own_order`] has the CTE give its rows in the
//! function's order, and each of its readers can number them in place of the
//! algorithm.

use std::sync::Arc;

use datafusion::arrow::compute::SortOptions;
use datafusion::arrow::datatypes::{DataType, Field};
use datafusion::common::config::ConfigOptions;
use datafusion::common::tree_node::{Transformed, TreeNode, TreeNodeRecursion};
use datafusion::error::Result;
use datafusion::physical_expr::expressions::Column;
use datafusion::physical_expr::{LexOrdering, PhysicalSortExpr};
use datafusion::physical_optimizer::PhysicalOptimizerRule;
use datafusion::physical_plan::coalesce_partitions::CoalescePartitionsExec;
use datafusion::physical_plan::filter::{FilterExec, FilterExecBuilder};
use datafusion::physical_plan::limit::LocalLimitExec;
use datafusion::physical_plan::projection::{ProjectionExec, ProjectionExpr};
use datafusion::physical_plan::repartition::RepartitionExec;
use datafusion::physical_plan::sorts::sort::SortExec;
use datafusion::physical_plan::sorts::sort_preserving_merge::SortPreservingMergeExec;
use datafusion::physical_plan::{
    replace_children_if_necessary, ExecutionPlan, ExecutionPlanProperties, Partitioning,
};

use super::exec::GraphAlgorithmExec;
use crate::shared_cte::SharedCteExec;

type Plan = Arc<dyn ExecutionPlan>;

/// The name of the column of row numbers.
pub(crate) const ROW: &str = "__ursa_row";

/// The field metadata key that marks the column of row numbers, so that a
/// column a query names `__ursa_row` is not taken for it.
const MARK: &str = "ursa.row_number";

/// The field of the column of row numbers.
pub(crate) fn row_field() -> Field {
    Field::new(ROW, DataType::UInt32, false)
        .with_metadata([(MARK.to_string(), "true".to_string())].into())
}

/// Whether `sort`'s last key is the column of row numbers, ascending: rows
/// it keeps, and their order, do not depend on the order they come in.
pub(crate) fn settled(sort: &SortExec) -> bool {
    let Some(last) = sort.expr().last() else {
        return false;
    };
    let schema = sort.input().schema();
    last.expr.downcast_ref::<Column>().is_some_and(|c| {
        let field = schema.field(c.index());
        c.name() == ROW && field.metadata().contains_key(MARK) && !last.options.descending
    })
}

/// The physical optimizer rule (see the module docs).
#[derive(Debug)]
pub struct TieOrder;

impl PhysicalOptimizerRule for TieOrder {
    fn optimize(
        &self,
        plan: Arc<dyn ExecutionPlan>,
        _config: &ConfigOptions,
    ) -> Result<Arc<dyn ExecutionPlan>> {
        plan.transform_down(|node| {
            let rewritten = match top_k(&node)? {
                Some(plan) => Some(plan),
                None => limit(&node)?,
            };
            match rewritten {
                Some(plan) => Ok(Transformed::new(plan, true, TreeNodeRecursion::Jump)),
                None => Ok(Transformed::no(node)),
            }
        })
        .map(|t| t.data)
    }

    fn name(&self) -> &str {
        "graph_tie_order"
    }

    fn schema_check(&self) -> bool {
        true
    }
}

/// Whether `plan` gives rows in a function's order: the algorithm, or a
/// reader of a shared CTE that keeps it.
fn is_source(plan: &Arc<dyn ExecutionPlan>) -> bool {
    plan.is::<GraphAlgorithmExec>()
        || plan
            .downcast_ref::<SharedCteExec>()
            .is_some_and(SharedCteExec::in_function_order)
}

/// `source` with its rows' numbers as a last column, if it can give them.
fn numbered(source: &Arc<dyn ExecutionPlan>) -> Option<Plan> {
    if let Some(algorithm) = source.downcast_ref::<GraphAlgorithmExec>() {
        return algorithm.with_row_numbers().map(|n| n as Plan);
    }
    let reader = source.downcast_ref::<SharedCteExec>()?;
    reader.with_row_numbers().map(|n| Arc::new(n) as Plan)
}

/// Whether `op` is a round-robin repartition.
fn round_robin(op: &Arc<dyn ExecutionPlan>) -> bool {
    op.downcast_ref::<RepartitionExec>()
        .is_some_and(|r| matches!(r.partitioning(), Partitioning::RoundRobinBatch(_)))
}

/// `plan`, a shared CTE's, giving its rows in the order of the algorithm
/// under it, in one partition: the round-robin repartitions between taken
/// out. `None` if more than filters, projections and limits is between.
pub(crate) fn in_own_order(plan: &Arc<dyn ExecutionPlan>) -> Result<Option<Plan>> {
    let passes = |op: &Arc<dyn ExecutionPlan>| {
        op.is::<FilterExec>()
            || op.is::<ProjectionExec>()
            || op.is::<CoalescePartitionsExec>()
            || op.is::<LocalLimitExec>()
            || round_robin(op)
    };
    let Some((ops, source)) = chain(plan, passes) else {
        return Ok(None);
    };
    if numbered(&source).is_none() {
        return Ok(None);
    }
    let mut plan = source;
    for op in ops.iter().rev().filter(|op| !round_robin(op)) {
        plan = replace_children_if_necessary(Arc::clone(op), vec![plan])?;
    }
    let one = plan.output_partitioning().partition_count() == 1;
    Ok(one.then_some(plan))
}

/// The operators from `top` down (`top` first, the algorithm's parent
/// last) and the algorithm under them (or a shared CTE's reader in its
/// place), if each operator has one child and `passes` it.
fn chain(
    top: &Arc<dyn ExecutionPlan>,
    passes: impl Fn(&Arc<dyn ExecutionPlan>) -> bool,
) -> Option<(Vec<Plan>, Plan)> {
    let mut ops = Vec::new();
    let mut at = Arc::clone(top);
    while !is_source(&at) {
        let children = at.children();
        if children.len() != 1 || !passes(&at) {
            return None;
        }
        let child = Arc::clone(children[0]);
        ops.push(at);
        at = child;
    }
    Some((ops, at))
}

/// Whether `op` passes each row of its input on unchanged but for the
/// columns a projection computes, and never stops early: a filter, a
/// projection or a repartition, without a limit of its own.
fn passes_rows(op: &Arc<dyn ExecutionPlan>) -> bool {
    op.fetch().is_none()
        && (op.downcast_ref::<FilterExec>().is_some()
            || op.downcast_ref::<ProjectionExec>().is_some()
            || op.downcast_ref::<RepartitionExec>().is_some()
            || op.downcast_ref::<CoalescePartitionsExec>().is_some())
}

/// `op` over `input`, which has one more column than `op`'s input, the
/// row numbers, last: `op` passing them on as its own last column.
fn carry(
    op: &Arc<dyn ExecutionPlan>,
    input: Arc<dyn ExecutionPlan>,
) -> Result<Arc<dyn ExecutionPlan>> {
    let row = input.schema().fields().len() - 1;
    if let Some(filter) = op.downcast_ref::<FilterExec>() {
        let mut builder = FilterExecBuilder::new(Arc::clone(filter.predicate()), input)
            .with_default_selectivity(filter.default_selectivity())
            .with_batch_size(filter.batch_size())
            .with_fetch(filter.fetch());
        if let Some(projection) = filter.projection() {
            let kept = projection.iter().copied().chain([row]).collect();
            builder = builder.apply_projection(Some(kept))?;
        }
        return Ok(Arc::new(builder.build()?));
    }
    if let Some(projection) = op.downcast_ref::<ProjectionExec>() {
        let mut exprs = projection.expr().to_vec();
        exprs.push(ProjectionExpr {
            expr: Arc::new(Column::new(ROW, row)),
            alias: ROW.to_string(),
        });
        return Ok(Arc::new(ProjectionExec::try_new(exprs, input)?));
    }
    replace_children_if_necessary(Arc::clone(op), vec![input])
}

/// A top-k sort (and the merge of its partitions) over an algorithm, with
/// ties settled by the algorithm's row numbers (see the module docs).
fn top_k(node: &Arc<dyn ExecutionPlan>) -> Result<Option<Arc<dyn ExecutionPlan>>> {
    let (merge, sort) = match node.downcast_ref::<SortPreservingMergeExec>() {
        Some(merge) => match merge.input().downcast_ref::<SortExec>() {
            Some(sort) => (Some(merge), sort),
            None => return Ok(None),
        },
        None => match node.downcast_ref::<SortExec>() {
            Some(sort) => (None, sort),
            None => return Ok(None),
        },
    };
    // A full sort is left as it is.
    if sort.fetch().is_none() || settled(sort) {
        return Ok(None);
    }
    let Some((ops, algorithm)) = chain(sort.input(), passes_rows) else {
        return Ok(None);
    };
    let Some(mut plan) = numbered(&algorithm) else {
        return Ok(None);
    };
    for op in ops.iter().rev() {
        plan = carry(op, plan)?;
    }
    let row = plan.schema().fields().len() - 1;
    let tie = PhysicalSortExpr::new(
        Arc::new(Column::new(ROW, row)),
        SortOptions {
            descending: false,
            nulls_first: false,
        },
    );
    let Some(keys) = LexOrdering::new(sort.expr().iter().cloned().chain([tie])) else {
        return Ok(None);
    };
    // Partitioning first: the fetch sizes the sort's dynamic filter by it.
    let sorted = SortExec::new(keys.clone(), plan)
        .with_preserve_partitioning(sort.preserve_partitioning())
        .with_fetch(sort.fetch());
    plan = Arc::new(sorted);
    if let Some(merge) = merge {
        plan = Arc::new(SortPreservingMergeExec::new(keys, plan).with_fetch(merge.fetch()));
    }
    // The row numbers dropped: the columns are what they were.
    let schema = node.schema();
    let exprs = schema
        .fields()
        .iter()
        .enumerate()
        .map(|(i, field)| ProjectionExpr {
            expr: Arc::new(Column::new(field.name(), i)),
            alias: field.name().clone(),
        })
        .collect::<Vec<_>>();
    let dropped = ProjectionExec::try_new(exprs, plan)?;
    if dropped.schema() != schema {
        return Ok(None);
    }
    Ok(Some(Arc::new(dropped)))
}

/// A `LIMIT` without `ORDER BY` over an algorithm, with the round-robin
/// repartitions between taken out (see the module docs).
fn limit(node: &Arc<dyn ExecutionPlan>) -> Result<Option<Arc<dyn ExecutionPlan>>> {
    let Some(coalesce) = node.downcast_ref::<CoalescePartitionsExec>() else {
        return Ok(None);
    };
    if coalesce.fetch().is_none() {
        return Ok(None);
    }
    let passes = |op: &Arc<dyn ExecutionPlan>| {
        op.downcast_ref::<FilterExec>().is_some()
            || op.downcast_ref::<ProjectionExec>().is_some()
            || op.downcast_ref::<LocalLimitExec>().is_some()
            || round_robin(op)
    };
    let Some((ops, algorithm)) = chain(coalesce.input(), passes) else {
        return Ok(None);
    };
    if !ops.iter().any(round_robin) {
        return Ok(None);
    }
    let mut plan = algorithm;
    for op in ops.iter().rev().filter(|op| !round_robin(op)) {
        plan = replace_children_if_necessary(Arc::clone(op), vec![plan])?;
    }
    Ok(Some(replace_children_if_necessary(
        Arc::clone(node),
        vec![plan],
    )?))
}
