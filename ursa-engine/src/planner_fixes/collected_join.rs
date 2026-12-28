//! A join does not hold millions of rows in one hash table built on one core
//! because their number was estimated at a few thousand (URSA-231).
//!
//! DataFusion estimates the rows of an inner join from the distinct values of
//! its keys. Parquet files seldom say how many those are, and it then takes
//! every key of both inputs for distinct: `person JOIN message ON person.id =
//! message.creator_id` is estimated at the rows of `person`, when it gives a
//! row for every message. `join_selection` reads that estimate one join up,
//! finds the input small enough to collect into a single hash table
//! (`CollectLeft`), and a chain of joins is then built on one core each. The
//! seventh LDBC interactive query at scale factor 1 took 7 s that way and 1 s
//! with its joins partitioned.
//!
//! It only showed with a stored graph index: a vertex table whose keys are
//! still to be checked is read under a node that reports no statistics.
//!
//! [`PartitionLargeBuilds`] runs after that rule and estimates again, on the
//! side of caution: where the smaller input of an inner join is a whole
//! table, every row of the larger may find its match, as each row of a table
//! does in the table it references. A collected join whose build side may be
//! over `hash_join_single_partition_threshold_rows` becomes a partitioned one.
//! Wrong, that costs the repartitioning of a small input; the other way round
//! it cost the seconds above.

use std::sync::Arc;

use datafusion::common::config::ConfigOptions;
use datafusion::common::stats::Precision;
use datafusion::common::JoinType;
use datafusion::error::Result;
use datafusion::physical_optimizer::PhysicalOptimizerRule;
use datafusion::physical_plan::execution_plan::replace_children_if_necessary;
use datafusion::physical_plan::filter::FilterExec;
use datafusion::physical_plan::joins::{HashJoinExec, PartitionMode};
use datafusion::physical_plan::statistics::{StatisticsArgs, StatisticsContext};
use datafusion::physical_plan::ExecutionPlan;

#[derive(Debug)]
pub(super) struct PartitionLargeBuilds;

impl PhysicalOptimizerRule for PartitionLargeBuilds {
    fn optimize(
        &self,
        plan: Arc<dyn ExecutionPlan>,
        config: &ConfigOptions,
    ) -> Result<Arc<dyn ExecutionPlan>> {
        let threshold = config.optimizer.hash_join_single_partition_threshold_rows;
        if !config.optimizer.join_reordering || threshold == 0 {
            return Ok(plan);
        }
        partitioned(plan, threshold)
    }

    fn name(&self) -> &str {
        "partition_large_builds"
    }

    fn schema_check(&self) -> bool {
        true
    }
}

fn partitioned(plan: Arc<dyn ExecutionPlan>, threshold: usize) -> Result<Arc<dyn ExecutionPlan>> {
    let children = plan.children().into_iter().cloned();
    let children = children
        .map(|child| partitioned(child, threshold))
        .collect::<Result<Vec<_>>>()?;
    let plan = replace_children_if_necessary(plan, children)?;
    let Some(join) = plan.downcast_ref::<HashJoinExec>() else {
        return Ok(plan);
    };
    if *join.partition_mode() != PartitionMode::CollectLeft || join.on().is_empty() {
        return Ok(plan);
    }
    match rows_at_most(join.left())? {
        Some(rows) if rows >= threshold => join
            .builder()
            .with_partition_mode(PartitionMode::Partitioned)
            .build_exec(),
        _ => Ok(plan),
    }
}

/// The rows `plan` may give, where that is more than DataFusion estimates:
/// see the module's documentation. `None` where neither is known.
fn rows_at_most(plan: &Arc<dyn ExecutionPlan>) -> Result<Option<usize>> {
    let estimated = rows(plan)?.get_value().copied();
    if let Some(join) = plan.downcast_ref::<HashJoinExec>() {
        if *join.join_type() != JoinType::Inner {
            return Ok(estimated);
        }
        let (left, right) = (join.left(), join.right());
        let (Some(left_rows), Some(right_rows)) = (rows_at_most(left)?, rows_at_most(right)?)
        else {
            return Ok(estimated);
        };
        let smaller = if left_rows <= right_rows { left } else { right };
        let whole = matches!(rows(smaller)?, Precision::Exact(_));
        let larger = left_rows.max(right_rows);
        return Ok(Some(match estimated {
            _ if whole => larger,
            Some(estimated) => estimated.max(left_rows.min(right_rows)),
            None => larger,
        }));
    }
    let [child] = plan.children()[..] else {
        return Ok(estimated);
    };
    let (Some(estimated), Some(below)) = (estimated, rows(child)?.get_value().copied()) else {
        return Ok(estimated);
    };
    let Some(below_at_most) = rows_at_most(child)? else {
        return Ok(Some(estimated));
    };
    Ok(Some(if estimated == below {
        // The node passes its input's rows on.
        below_at_most
    } else if plan.is::<FilterExec>() && below > 0 {
        // A filter keeps the same share of more rows.
        let kept = estimated as u128 * below_at_most as u128 / below as u128;
        usize::try_from(kept).unwrap_or(usize::MAX)
    } else {
        estimated
    }))
}

fn rows(plan: &Arc<dyn ExecutionPlan>) -> Result<Precision<usize>> {
    let statistics = StatisticsContext::new().compute(plan.as_ref(), &StatisticsArgs::new())?;
    Ok(statistics.num_rows)
}
