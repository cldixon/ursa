//! Corrections of DataFusion's planner, where it gives a wrong answer or
//! refuses a query that is right.
//!
//! Each was found in DataFusion 55.2 and is still in 56.0. They are rules and
//! planners of Ursa's session, not a patched DataFusion, because a
//! `[patch.crates-io]` does not reach `cargo install ursa-cli`. When a
//! DataFusion upgrade fixes one, its tests
//! (`ursa-sql/tests/planner_fixes.rs`) pass without it and it can go.
//!
//! - [`dependencies`]: a column taken for unique, or for determined by
//!   another, after a grouped join or an `unnest` (URSA-219). It dropped
//!   `ORDER BY` and `GROUP BY` keys, `DISTINCT`s and join rows.
//! - [`cross_join`]: a join condition dropped when joins are reordered, and
//!   `=` and `IS NOT DISTINCT FROM` taken for one another (URSA-219).
//! - [`union_schema`]: an internal error aggregating over a `UNION ALL` of
//!   relations whose schemas have different metadata (URSA-214).
//! - [`filter_pushdown`]: a filter pushed below a join to another table's
//!   column of the same name, which dropped rows (URSA-222), and a join that
//!   waited for ever for a partition no one reads (URSA-230).
//! - [`build_side`]: a cross join that held its larger side in memory, when no
//!   column of it is used or its size is not known (URSA-231).
//! - [`collected_join`]: a chain of joins built on one core each, because the
//!   rows of a join were estimated at those of its smaller input (URSA-231).
//! - [`leaf_projections`]: a struct's field read through a projection that
//!   redefines the struct's column under its name, refused with "Cannot
//!   access field" (URSA-143).
//! - [`total_filter`]: a filter on a constant column moved below an aggregate
//!   with no `GROUP BY`, which kept the row the filter drops (URSA-170).
//! - [`stoppable`]: a cross join, or a join on any condition, that kept every
//!   core after its query was stopped (URSA-247).
//! - [`subqueries`]: `EXISTS`, `IN (SELECT …)` and correlated subqueries
//!   refused outside `WHERE` (URSA-179), and wrong in some conditions of it.

use std::sync::Arc;

use datafusion::error::Result;
use datafusion::optimizer::OptimizerRule;
use datafusion::physical_optimizer::PhysicalOptimizerRule;
use datafusion::prelude::SessionContext;

mod build_side;
mod collected_join;
mod cross_join;
mod dependencies;
mod filter_pushdown;
mod leaf_projections;
mod stoppable;
mod subqueries;
mod total_filter;
mod union_schema;

use filter_pushdown::Skipped;

pub(crate) use subqueries::HoistSubqueries;
pub(crate) use union_schema::{plan_union_schema, with_union_schemas};

type Rule = Arc<dyn OptimizerRule + Send + Sync>;

/// DataFusion's optimizer `rules` with the corrections in place.
pub(crate) fn optimizer_rules(rules: &[Rule]) -> Vec<Rule> {
    let mut corrected: Vec<Rule> = Vec::with_capacity(rules.len() + 5);
    for rule in rules {
        if rule.name() == cross_join::NAME {
            corrected.push(Arc::new(cross_join::EliminateCrossJoin));
            continue;
        }
        if rule.name() == leaf_projections::NAME {
            let rule = leaf_projections::PushDownLeafProjections(Arc::clone(rule));
            corrected.push(Arc::new(rule));
            continue;
        }
        if rule.name() == total_filter::NAME {
            corrected.push(Arc::new(total_filter::PushDownFilter(Arc::clone(rule))));
            continue;
        }
        if rule.name() == subqueries::DECORRELATE {
            corrected.push(Arc::new(subqueries::SubqueryValues));
        }
        // The rules that read functional dependencies. Rules recompute them,
        // wrongly again, so they are corrected before each reader.
        if dependencies::READERS.contains(&rule.name()) {
            corrected.push(Arc::new(dependencies::CorrectDependencies));
        }
        corrected.push(Arc::clone(rule));
    }
    corrected
}

type PhysicalRule = Arc<dyn PhysicalOptimizerRule + Send + Sync>;

/// DataFusion's physical optimizer `rules` with the corrections in place.
pub(crate) fn physical_optimizer_rules(rules: &[PhysicalRule]) -> Vec<PhysicalRule> {
    let mut rules = corrected(rules, Skipped::None);
    if let Some(at) = rules.iter().position(|r| r.name() == build_side::AFTER) {
        rules.insert(at + 1, Arc::new(build_side::SmallerBuildSide));
        rules.insert(at + 2, Arc::new(collected_join::PartitionLargeBuilds));
    }
    // After DataFusion's rules, which know its joins by their types, and
    // before the session's last, which draws the plan.
    let at = rules.len().saturating_sub(1);
    rules.insert(at, Arc::new(stoppable::StoppableJoins));
    rules
}

/// The session's physical optimizer `rules` for a plan of which some
/// partitions may never be asked for: a shared CTE's, whose readers may each
/// read some ([`crate::shared_cte`]).
pub(crate) fn partly_read_rules(rules: &[PhysicalRule]) -> Vec<PhysicalRule> {
    corrected(rules, Skipped::Unasked)
}

fn corrected(rules: &[PhysicalRule], skipped: Skipped) -> Vec<PhysicalRule> {
    rules
        .iter()
        .map(
            |rule| match filter_pushdown::FilterPushdown::in_place_of(rule.name(), skipped) {
                Some(corrected) => Arc::new(corrected) as PhysicalRule,
                None => Arc::clone(rule),
            },
        )
        .collect()
}

/// Register the relation planner that corrects each relation in `FROM`. It
/// must be registered last: the last one registered is asked first.
pub(crate) fn register(ctx: &SessionContext) -> Result<()> {
    ctx.register_relation_planner(Arc::new(dependencies::CorrectRelations))
}
