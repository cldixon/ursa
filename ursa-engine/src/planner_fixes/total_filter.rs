//! A filter above an aggregate with no `GROUP BY` stays above it (URSA-170).
//!
//! DataFusion's `push_down_filter` moves a condition below an aggregate when
//! every column the condition reads is a grouping column: the condition then
//! keeps or drops whole groups, so it can as well drop their rows first. A
//! condition that reads no column at all passes that test for any aggregate.
//! For one with no `GROUP BY` that is wrong: it returns one row whatever its
//! input holds, so a condition that is false must drop that row, and below
//! the aggregate it only empties the input, of which the count is then 0.
//!
//! Such a condition is rare as written, and the simplifier removes it. It
//! arises when a filter on a column that is a constant is moved through the
//! projection that defines the column:
//!
//! ```sql
//! SELECT * FROM (SELECT false AS x, count(*) AS n FROM v) WHERE x;
//! -- returned (false, 0); the answer is no rows
//! ```
//!
//! [`PushDownFilter`] takes the rule's place, under its name, and leaves a
//! filter directly above an aggregate with no `GROUP BY` where it is. Nothing
//! is lost by it: such an aggregate has no grouping column, so a condition
//! that reads no column is the only one the rule would have moved.

use std::sync::Arc;

use datafusion::common::tree_node::Transformed;
use datafusion::error::Result;
use datafusion::logical_expr::LogicalPlan;
use datafusion::optimizer::{ApplyOrder, OptimizerConfig, OptimizerRule};

/// The name of DataFusion's rule, and of this one.
pub(super) const NAME: &str = "push_down_filter";

/// DataFusion's rule, except above an aggregate with no `GROUP BY`.
#[derive(Debug)]
pub(super) struct PushDownFilter(pub(super) Arc<dyn OptimizerRule + Send + Sync>);

impl OptimizerRule for PushDownFilter {
    fn name(&self) -> &str {
        NAME
    }

    fn apply_order(&self) -> Option<ApplyOrder> {
        self.0.apply_order()
    }

    fn supports_rewrite(&self) -> bool {
        true
    }

    fn rewrite(
        &self,
        plan: LogicalPlan,
        config: &dyn OptimizerConfig,
    ) -> Result<Transformed<LogicalPlan>> {
        if is_above_a_total(&plan) {
            return Ok(Transformed::no(plan));
        }
        self.0.rewrite(plan, config)
    }
}

/// Whether `plan` is a filter over an aggregate with no `GROUP BY`. Filters
/// in between count: the rule merges a filter with the one below it and goes
/// on with the result, without coming back here.
fn is_above_a_total(plan: &LogicalPlan) -> bool {
    let LogicalPlan::Filter(filter) = plan else {
        return false;
    };
    let mut input = filter.input.as_ref();
    while let LogicalPlan::Filter(below) = input {
        input = below.input.as_ref();
    }
    matches!(input, LogicalPlan::Aggregate(aggregate) if aggregate.group_expr.is_empty())
}
