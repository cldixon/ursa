//! What `new_session` installs for graph algorithms.

use std::sync::Arc;

use datafusion::error::Result;
use datafusion::execution::context::QueryPlanner;
use datafusion::prelude::{SessionConfig, SessionContext};

use super::catalog_table::UrsaFunctions;
use datafusion::physical_optimizer::PhysicalOptimizerRule;

use super::exec::{CollapseHeldInputs, KeepEdgeOrder, UrsaQueryPlanner};
use super::relation::GraphFunctions;

/// `config` with an index cache and a cache of the bytes read for rows by
/// number ([`super::view::rows`]), and with file-scan work stealing off so a
/// graph's edges are read in file order (see [`super::exec`]).
pub(crate) fn with_algorithms(config: SessionConfig) -> SessionConfig {
    let mut config = super::vertex_keys::with_key_checks(super::index::with_index_cache(config));
    config = super::view::rows::with_read_cache(config);
    config
        .options_mut()
        .execution
        .enable_file_stream_work_stealing = false;
    config
}

/// The physical optimizer rule that keeps graph nodes' edge rows in order.
pub(crate) fn edge_order_rule() -> Arc<dyn PhysicalOptimizerRule + Send + Sync> {
    Arc::new(KeepEdgeOrder)
}

/// The physical optimizer rule that settles the ties of a top-k sort over an
/// algorithm by the algorithm's row order (URSA-108).
pub(crate) fn tie_order_rule() -> Arc<dyn PhysicalOptimizerRule + Send + Sync> {
    Arc::new(super::tie_order::TieOrder)
}

/// The physical optimizer rule that reads an algorithm result's ids only for
/// the rows a limit keeps (URSA-98).
pub(crate) fn late_ids_rule() -> Arc<dyn PhysicalOptimizerRule + Send + Sync> {
    Arc::new(super::late_ids::LateIds)
}

/// The physical optimizer rule that runs a pattern's anchored chain of edges
/// as one operator (URSA-79).
pub(crate) fn pattern_fuse_rule() -> Arc<dyn PhysicalOptimizerRule + Send + Sync> {
    Arc::new(super::pattern_fuse::PatternFuse)
}

/// The logical optimizer rule that counts a match's paths per key instead
/// of listing them (URSA-146).
pub(crate) fn factorized_count_rule() -> Arc<dyn datafusion::optimizer::OptimizerRule + Send + Sync>
{
    Arc::new(super::factorized::FactorizedCount)
}

/// The logical optimizer rule that counts a triangle's matches, and a path
/// search's walks, without a row for each (URSA-80).
pub(crate) fn match_count_rule() -> Arc<dyn datafusion::optimizer::OptimizerRule + Send + Sync> {
    Arc::new(super::match_count::MatchCount)
}

/// The physical optimizer rule, run last, that stops drawing the inputs a
/// path search over a held index does not read.
pub(crate) fn collapse_held_rule() -> Arc<dyn PhysicalOptimizerRule + Send + Sync> {
    Arc::new(CollapseHeldInputs)
}

/// The analyzer rule that gives graph results' node ids the session's
/// `ursa.id_output` type (URSA-78).
pub(crate) fn id_output_rule() -> Arc<dyn datafusion::optimizer::AnalyzerRule + Send + Sync> {
    Arc::new(super::id_output::IdOutputRule)
}

/// The analyzer rule that runs a graph function in a `LATERAL` join once per
/// row (URSA-131; see [`super::apply`]).
pub(crate) fn apply_rule() -> Arc<dyn datafusion::optimizer::AnalyzerRule + Send + Sync> {
    Arc::new(super::apply::GraphApplyRule)
}

/// The query planner that plans graph nodes.
pub(crate) fn query_planner() -> Arc<dyn QueryPlanner + Send + Sync> {
    Arc::new(UrsaQueryPlanner)
}

/// Plan graph functions in `FROM` on `ctx`, over its graph registry.
pub(crate) fn register_functions(ctx: &SessionContext) -> Result<()> {
    let catalogs = Arc::clone(ctx.state().catalog_list());
    ctx.register_udtf(super::functions::URSA_FUNCTIONS, Arc::new(UrsaFunctions));
    ctx.register_relation_planner(Arc::new(GraphFunctions::new(
        super::registry_of(ctx),
        catalogs,
    )))
}
