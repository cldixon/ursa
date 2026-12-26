//! Filters pushed down a physical plan reach the column they are on.
//!
//! DataFusion hands a filter from an operator to its inputs by rewriting its
//! columns for each input, and finds each one there by its *name*, the first
//! of that name. The input of a join is often a join, with two columns called
//! `id`; a filter on the second landed on the first, and dropped its rows
//! where they were read. Most such filters are dynamic, made by a hash join
//! from the keys it has seen, so a plain join over files could lose rows
//! (all of them, for `… JOIN … WHERE a.id IN (SELECT …)`) without a filter
//! that looks wrong. An aggregate's keys, a projection and the other side of
//! a semi join are looked up in the same way.
//!
//! [`FilterPushdown`] is DataFusion's rule with one step added: a filter that
//! an operator lets through to an input is rewritten again from the
//! operator's own filter, by the *position* of each column
//! ([`columns_below`]). What an operator lets through, and what it does with
//! it, is still for the operator to say.
//!
//! It also keeps a join from waiting for ever (URSA-230). A hash join that
//! collects its build side once for all partitions makes its dynamic filter
//! when every one of its partitions has started, and each waits for that. But
//! a partitioned join above it does not read a partition for which its own
//! build side is empty, so that partition never starts. (DataFusion counts
//! such a partition out for a partitioned join, not for a collected one.) A
//! collected join in that place makes no dynamic filter
//! ([`may_skip_partitions`]). Nor does any hash join whose partitions may
//! never be asked for at all, as a shared CTE's may ([`Skipped::Unasked`]).

use std::collections::HashSet;
use std::sync::Arc;

use datafusion::common::config::ConfigOptions;
use datafusion::common::tree_node::{Transformed, TransformedResult, TreeNode};
use datafusion::common::{internal_err, JoinType};
use datafusion::error::Result;
use datafusion::physical_expr::expressions::Column;
use datafusion::physical_expr::PhysicalExpr;
use datafusion::physical_expr_common::physical_expr::is_volatile;
use datafusion::physical_optimizer::PhysicalOptimizerRule;
use datafusion::physical_plan::aggregates::AggregateExec;
use datafusion::physical_plan::coalesce_partitions::CoalescePartitionsExec;
use datafusion::physical_plan::execution_plan::replace_children_if_necessary;
use datafusion::physical_plan::filter::FilterExec;
use datafusion::physical_plan::filter_pushdown::{
    ChildFilterPushdownResult, ChildPushdownResult, FilterPushdownPhase, FilterPushdownPropagation,
    PushedDown,
};
use datafusion::physical_plan::joins::{HashJoinExec, PartitionMode, SortMergeJoinExec};
use datafusion::physical_plan::projection::ProjectionExec;
use datafusion::physical_plan::repartition::RepartitionExec;
use datafusion::physical_plan::sorts::sort_preserving_merge::SortPreservingMergeExec;
use datafusion::physical_plan::union::UnionExec;
use datafusion::physical_plan::ExecutionPlan;

type Filter = Arc<dyn PhysicalExpr>;

/// DataFusion's rule of the same name, for one of its two phases, with the
/// columns followed by position (see the module's documentation).
#[derive(Debug)]
pub(super) struct FilterPushdown {
    phase: FilterPushdownPhase,
    name: &'static str,
    /// What may be left unread of the plan's own partitions.
    skipped: Skipped,
}

/// Which partitions of an operator may stay unread while others are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Skipped {
    None,
    /// Some may end before they start: made, and dropped unread.
    Unread,
    /// Some may not even be made, so that nothing counts them out.
    Unasked,
}

impl FilterPushdown {
    /// The rule that takes the place of DataFusion's rule `name`, if one does.
    pub(super) fn in_place_of(name: &str, skipped: Skipped) -> Option<Self> {
        match name {
            "FilterPushdown" => Some(Self {
                phase: FilterPushdownPhase::Pre,
                name: "FilterPushdown",
                skipped,
            }),
            "FilterPushdown(Post)" => Some(Self {
                phase: FilterPushdownPhase::Post,
                name: "FilterPushdown(Post)",
                skipped,
            }),
            _ => None,
        }
    }
}

impl PhysicalOptimizerRule for FilterPushdown {
    fn optimize(
        &self,
        plan: Arc<dyn ExecutionPlan>,
        config: &ConfigOptions,
    ) -> Result<Arc<dyn ExecutionPlan>> {
        let pushed = push_down(&plan, vec![], config, self.phase, self.skipped)?;
        Ok(pushed.updated_node.unwrap_or(plan))
    }

    fn name(&self) -> &str {
        self.name
    }

    fn schema_check(&self) -> bool {
        true
    }
}

/// Offer `filters`, on the columns of `node`, to `node` and what is below it,
/// with the filters that the nodes there have to push down. `skipped` says
/// that an operator above may leave some of `node`'s partitions unread while
/// it reads others.
fn push_down(
    node: &Arc<dyn ExecutionPlan>,
    filters: Vec<Filter>,
    config: &ConfigOptions,
    phase: FilterPushdownPhase,
    skipped: Skipped,
) -> Result<FilterPushdownPropagation<Arc<dyn ExecutionPlan>>> {
    let children = node.children();
    let mut without_dynamic_filter = None;
    if waits_for_all_partitions(node, skipped) {
        let mut config = config.clone();
        config.optimizer.enable_join_dynamic_filter_pushdown = false;
        without_dynamic_filter = Some(config);
    }
    let own_config = without_dynamic_filter.as_ref().unwrap_or(config);
    // Positions in `filters` of those that may move: not a volatile one.
    let movable: Vec<usize> = (0..filters.len())
        .filter(|&i| may_move(&filters[i]))
        .collect();
    let offered = movable.iter().map(|&i| Arc::clone(&filters[i])).collect();
    let description = node.gather_filters_for_pushdown(phase, offered, own_config)?;
    let (from_above, own) = (description.parent_filters(), description.self_filters());
    if from_above.len() != children.len()
        || own.len() != children.len()
        || from_above.iter().any(|f| f.len() != movable.len())
    {
        return internal_err!("{} described its filters for other inputs", node.name());
    }

    let mut taken = vec![vec![PushedDown::No; children.len()]; filters.len()];
    let mut own_taken = Vec::with_capacity(children.len());
    let mut new_children = Vec::with_capacity(children.len());
    for (at, (from_above, own)) in from_above.into_iter().zip(own).enumerate() {
        let child = children[at];
        // What the child is offered: the node's own filters, then the ones
        // from above that the node lets through.
        let own_movable: Vec<usize> = (0..own.len()).filter(|&i| may_move(&own[i])).collect();
        let mut offers: Vec<Filter> = own_movable.iter().map(|&i| Arc::clone(&own[i])).collect();
        let mut let_through = Vec::new();
        let below = columns_below(node.as_ref(), at);
        for (&i, described) in movable.iter().zip(from_above) {
            if !matches!(described.discriminant, PushedDown::Yes) {
                continue;
            }
            if let Some(filter) = rewritten(&filters[i], described.predicate, &below, node, child)?
            {
                let_through.push(i);
                offers.push(filter);
            }
        }
        let expected = offers.len();
        let skipped = may_skip_partitions(node, at, skipped);
        let result = push_down(child, offers, config, phase, skipped)?;
        if result.filters.len() != expected {
            return internal_err!("{} answered for other filters", child.name());
        }
        new_children.push(result.updated_node.unwrap_or_else(|| Arc::clone(child)));
        let (for_own, for_above) = result.filters.split_at(own_movable.len());
        let mut own_results = vec![PushedDown::No; own.len()];
        for (&i, &answer) in own_movable.iter().zip(for_own) {
            own_results[i] = answer;
        }
        own_taken.push(
            own_results
                .into_iter()
                .zip(own)
                .map(|(answer, filter)| answer.wrap_expression(filter))
                .collect(),
        );
        for (&i, &answer) in let_through.iter().zip(for_above) {
            taken[i][at] = answer;
        }
    }

    let updated = replace_children_if_necessary(Arc::clone(node), new_children)?;
    let result = ChildPushdownResult {
        parent_filters: filters
            .into_iter()
            .zip(taken)
            .map(|(filter, child_results)| ChildFilterPushdownResult {
                filter,
                child_results,
            })
            .collect(),
        self_filters: own_taken,
    };
    let mut answer = updated.handle_child_pushdown_result(phase, result, config)?;
    if answer.updated_node.is_none() && !Arc::ptr_eq(&updated, node) {
        answer.updated_node = Some(updated);
    }
    Ok(answer)
}

/// Whether a partition of `node` waits, for a dynamic filter, for one that is
/// `skipped`: until all of them have started, with no way to be counted out.
fn waits_for_all_partitions(node: &Arc<dyn ExecutionPlan>, skipped: Skipped) -> bool {
    node.downcast_ref::<HashJoinExec>()
        .is_some_and(|join| match skipped {
            Skipped::None => false,
            Skipped::Unread => *join.partition_mode() == PartitionMode::CollectLeft,
            Skipped::Unasked => true,
        })
}

/// Which partitions of `node`'s input number `at` may stay unread while
/// others are read, when `skipped` says so of `node`'s own.
fn may_skip_partitions(node: &Arc<dyn ExecutionPlan>, at: usize, skipped: Skipped) -> Skipped {
    // These read every partition of their input, whichever of their own are
    // read.
    if node.is::<RepartitionExec>()
        || node.is::<CoalescePartitionsExec>()
        || node.is::<SortPreservingMergeExec>()
    {
        return Skipped::None;
    }
    if let Some(join) = node.downcast_ref::<HashJoinExec>() {
        return match (join.partition_mode(), at) {
            // A partition with nothing to match may end without its probe side.
            (PartitionMode::Partitioned, 1)
                if join.join_type().empty_build_side_produces_empty_result() =>
            {
                skipped.max(Skipped::Unread)
            }
            (PartitionMode::Partitioned, _) => skipped,
            // One build side, of one partition: nothing to match for one
            // partition is nothing for all.
            (_, 0) => Skipped::None,
            _ => skipped,
        };
    }
    // A merge join ends a partition when either side of it does.
    if node.is::<SortMergeJoinExec>() {
        return skipped.max(Skipped::Unread);
    }
    skipped
}

/// Whether `filter` gives the same answer wherever it is evaluated.
fn may_move(filter: &Filter) -> bool {
    !filter
        .exists(|e| Ok(is_volatile(e)))
        .expect("the visitor cannot fail")
}

/// `filter`, on the columns of `node`, for `child`, or `None` if it cannot be
/// rewritten for it. `by_name` is what `node` made of it.
fn rewritten(
    filter: &Filter,
    by_name: Filter,
    below: &Below,
    node: &Arc<dyn ExecutionPlan>,
    child: &Arc<dyn ExecutionPlan>,
) -> Result<Option<Filter>> {
    let Below::Known(columns) = below else {
        // An operator this does not know: its answer holds if no column it
        // names could be another.
        let (above, below) = (repeated_names(node), repeated_names(child));
        let ambiguous = |filter: &Filter, names: &HashSet<String>| {
            filter.exists(|e| {
                Ok(e.downcast_ref::<Column>()
                    .is_some_and(|c| names.contains(c.name())))
            })
        };
        let unsure = ambiguous(filter, &above)? || ambiguous(&by_name, &below)?;
        return Ok((!unsure).then_some(by_name));
    };
    let mut found = true;
    // Upwards, so that what takes a column's place is not looked at again.
    let filter = Arc::clone(filter)
        .transform_up(|e| {
            let Some(column) = e.downcast_ref::<Column>() else {
                return Ok(Transformed::no(e));
            };
            match columns.get(column.index()) {
                Some(Some(below)) => Ok(Transformed::yes(Arc::clone(below))),
                _ => {
                    found = false;
                    Ok(Transformed::no(e))
                }
            }
        })
        .data()?;
    Ok(found.then_some(filter))
}

/// The names that more than one column of `plan` has.
fn repeated_names(plan: &Arc<dyn ExecutionPlan>) -> HashSet<String> {
    let schema = plan.schema();
    let mut seen = HashSet::new();
    schema
        .fields()
        .iter()
        .filter(|f| !seen.insert(f.name()))
        .map(|f| f.name().clone())
        .collect()
}

/// What an operator's columns are in terms of one of its inputs.
enum Below {
    /// For each column of the operator, the expression over the input's
    /// columns that has its value, if there is one.
    Known(Vec<Option<Filter>>),
    Unknown,
}

/// The columns of `node` as expressions over its input number `at`.
fn columns_below(node: &dyn ExecutionPlan, at: usize) -> Below {
    let children = node.children();
    let input = children[at].schema();
    let column = |i: usize| -> Option<Filter> {
        let field = input.fields().get(i)?;
        Some(Arc::new(Column::new(field.name(), i)))
    };
    let projected = |columns: Vec<Option<Filter>>, projection: Option<&[usize]>| match projection {
        Some(kept) => kept
            .iter()
            .map(|&i| columns.get(i).cloned().flatten())
            .collect(),
        None => columns,
    };
    if let Some(projection) = node.downcast_ref::<ProjectionExec>() {
        let exprs = projection.expr().iter();
        return Below::Known(exprs.map(|e| Some(Arc::clone(&e.expr))).collect());
    }
    if let Some(filter) = node.downcast_ref::<FilterExec>() {
        let columns = (0..input.fields().len()).map(column).collect();
        return Below::Known(projected(columns, filter.projection().as_deref()));
    }
    if let Some(aggregate) = node.downcast_ref::<AggregateExec>() {
        // Its keys come first. One that is computed has no column below, and
        // a second stage reads the keys of the first.
        let keys = aggregate.group_expr().expr().iter();
        return Below::Known(
            keys.map(|(e, _)| e.is::<Column>().then(|| Arc::clone(e)))
                .collect(),
        );
    }
    if let Some(join) = node.downcast_ref::<HashJoinExec>() {
        let columns = join_columns_below(join, at, &column);
        return Below::Known(projected(columns, join.projection.as_deref()));
    }
    let schema = node.schema();
    let same = schema.fields().len() == input.fields().len()
        && (node.is::<UnionExec>()
            || children.len() == 1
                && schema
                    .fields()
                    .iter()
                    .zip(input.fields())
                    .all(|(a, b)| a.name() == b.name()));
    match same {
        true => Below::Known((0..input.fields().len()).map(column).collect()),
        false => Below::Unknown,
    }
}

/// [`columns_below`] of a hash join, before its projection: the left input's
/// columns, then the right's, or one of them for a semi, anti or mark join.
fn join_columns_below(
    join: &HashJoinExec,
    at: usize,
    column: &dyn Fn(usize) -> Option<Filter>,
) -> Vec<Option<Filter>> {
    use JoinType::*;
    let left = join.left().schema().fields().len();
    let right = join.right().schema().fields().len();
    // The keys that equal a key of the side a semi join gives.
    let equal_key = |i: usize, of_left: bool| {
        join.on().iter().find_map(|(l, r)| {
            let (key, other) = if of_left { (l, r) } else { (r, l) };
            let key = key.downcast_ref::<Column>()?;
            (key.index() == i).then(|| Arc::clone(other))
        })
    };
    let all = |n: usize| (0..n).map(column).collect::<Vec<_>>();
    match (join.join_type(), at) {
        (Inner | Left | Right | Full, 0) => {
            let mut columns = all(left);
            columns.resize(left + right, None);
            columns
        }
        (Inner | Left | Right | Full, _) => {
            let mut columns = vec![None; left];
            columns.extend(all(right));
            columns
        }
        (LeftSemi | LeftAnti | LeftMark, 0) => all(left),
        (RightSemi | RightAnti | RightMark, 1) => all(right),
        (LeftSemi, _) => (0..left).map(|i| equal_key(i, true)).collect(),
        (RightSemi, _) => (0..right).map(|i| equal_key(i, false)).collect(),
        (LeftAnti | LeftMark | RightAnti | RightMark, _) => Vec::new(),
    }
}
