//! The side of a cross join held in memory is the smaller one (URSA-231).
//!
//! A cross join holds its left input in memory, whole and read on one core,
//! and streams its right one past each of its rows: a million rows on the
//! left of one row are a million batches of a row each. DataFusion's
//! `join_selection` puts the smaller input on the left, but does not see
//! which that is in two cases:
//!
//! - It takes the input of fewer *bytes* for the smaller. An input none of
//!   whose columns is used has no columns left, and its rows, however many,
//!   are estimated at no bytes at all. `SELECT count(*), max(one.x) FROM big
//!   CROSS JOIN one` held `big`, and so did the join written the right way
//!   round, which was turned round.
//! - It leaves a join as it is written when the rows of an input are not
//!   known, as those of a graph function or a CSV file are not, though a
//!   right input of one row is hardly the larger.
//!
//! [`SmallerBuildSide`] runs right after that rule and corrects both, the
//! first by comparing *rows*. The second it does only where nothing can see
//! the order of the join's rows, as under an aggregate: with the large input
//! streamed on all cores, `SELECT * FROM pagerank(g) CROSS JOIN one` would no
//! longer give its rows in the function's order.

use std::sync::Arc;

use datafusion::common::config::ConfigOptions;
use datafusion::common::stats::Precision;
use datafusion::error::Result;
use datafusion::physical_optimizer::PhysicalOptimizerRule;
use datafusion::physical_plan::aggregates::AggregateExec;
use datafusion::physical_plan::execution_plan::replace_children_if_necessary;
use datafusion::physical_plan::filter::FilterExec;
use datafusion::physical_plan::joins::{CrossJoinExec, HashJoinExec};
use datafusion::physical_plan::projection::ProjectionExec;
use datafusion::physical_plan::statistics::{StatisticsArgs, StatisticsContext};
use datafusion::physical_plan::ExecutionPlan;

/// DataFusion's rule that this one follows.
pub(super) const AFTER: &str = "join_selection";

#[derive(Debug)]
pub(super) struct SmallerBuildSide;

impl PhysicalOptimizerRule for SmallerBuildSide {
    fn optimize(
        &self,
        plan: Arc<dyn ExecutionPlan>,
        config: &ConfigOptions,
    ) -> Result<Arc<dyn ExecutionPlan>> {
        if !config.optimizer.join_reordering {
            return Ok(plan);
        }
        turned(plan, false)
    }

    fn name(&self) -> &str {
        "smaller_build_side"
    }

    fn schema_check(&self) -> bool {
        true
    }
}

/// `plan` with its cross joins turned. `unordered` says that nothing above
/// can see the order of its rows.
fn turned(plan: Arc<dyn ExecutionPlan>, unordered: bool) -> Result<Arc<dyn ExecutionPlan>> {
    let below = if plan.is::<AggregateExec>() {
        true
    } else {
        let passes_rows_on = plan.is::<FilterExec>()
            || plan.is::<ProjectionExec>()
            || plan.is::<HashJoinExec>()
            || plan.is::<CrossJoinExec>();
        unordered && passes_rows_on
    };
    let children = plan.children().into_iter().cloned();
    let children = children
        .map(|child| turned(child, below))
        .collect::<Result<Vec<_>>>()?;
    let plan = replace_children_if_necessary(plan, children)?;
    match plan.downcast_ref::<CrossJoinExec>() {
        Some(join) if holds_the_larger(join, unordered)? => join.swap_inputs(),
        _ => Ok(plan),
    }
}

/// Whether `join` holds the larger input, and DataFusion's rule does not see
/// it (see the module's documentation).
fn holds_the_larger(join: &CrossJoinExec, unordered: bool) -> Result<bool> {
    let (left, right) = (join.left(), join.right());
    // All rows of an input without columns are the same: they have no order.
    let bare_left = left.schema().fields().is_empty();
    let bare = bare_left || right.schema().fields().is_empty();
    if !bare && !unordered {
        return Ok(false);
    }
    let right = rows(right)?;
    Ok(match (rows(left)?.get_value(), right.get_value()) {
        (Some(left), Some(right)) => bare && left > right,
        (None, Some(_)) => {
            (bare_left || unordered) && matches!(right, Precision::Exact(rows) if rows <= 1)
        }
        _ => false,
    })
}

fn rows(plan: &Arc<dyn ExecutionPlan>) -> Result<Precision<usize>> {
    let statistics = StatisticsContext::new().compute(plan.as_ref(), &StatisticsArgs::new())?;
    Ok(statistics.num_rows)
}
