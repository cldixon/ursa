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

use std::sync::Arc;

use datafusion::error::Result;
use datafusion::optimizer::OptimizerRule;
use datafusion::prelude::SessionContext;

mod cross_join;
mod dependencies;
mod union_schema;

pub(crate) use union_schema::{plan_union_schema, with_union_schemas};

type Rule = Arc<dyn OptimizerRule + Send + Sync>;

/// DataFusion's optimizer `rules` with the corrections in place.
pub(crate) fn optimizer_rules(rules: &[Rule]) -> Vec<Rule> {
    let mut corrected: Vec<Rule> = Vec::with_capacity(rules.len() + 4);
    for rule in rules {
        if rule.name() == cross_join::NAME {
            corrected.push(Arc::new(cross_join::EliminateCrossJoin));
            continue;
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

/// Register the relation planner that corrects each relation in `FROM`. It
/// must be registered last: the last one registered is asked first.
pub(crate) fn register(ctx: &SessionContext) -> Result<()> {
    ctx.register_relation_planner(Arc::new(dependencies::CorrectRelations))
}
