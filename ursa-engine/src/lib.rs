//! Ursa's SQL engine session.
//!
//! [`new_session`] builds a DataFusion [`SessionContext`] on which a file is a
//! table: `SELECT * FROM 'edges.parquet'`, `'edges.csv.gz'`, `'edges/'`,
//! `'edges/*.parquet'`, `'events.jsonl'`, and the same over `s3://`, `gs://`,
//! `az://` and `https://`, with object stores registered the first time a URL
//! is read. `read_parquet`, `read_csv` and `read_json` read the same with
//! options ([`read_functions`]).
//!
//! Graphs are defined per session ([`graph`]). A session may have a `.ursa`
//! database ([`database`]), which keeps its catalog between processes.

use std::sync::Arc;

use datafusion::catalog::DynamicFileCatalog;
use datafusion::execution::SessionStateBuilder;
use datafusion::prelude::{SessionConfig, SessionContext};

mod blocking;
pub mod database;
pub mod dialect;
mod duckdb_functions;
pub mod error;
mod file_table;
pub mod foreign_keys;
mod freed_memory;
mod geo_functions;
pub mod graph;
pub mod hive;
mod json_nulls;
mod memory;
pub mod notices;
pub mod options;
pub mod paths;
mod planner_fixes;
pub mod read_functions;
#[cfg(not(target_arch = "wasm32"))]
pub mod remote_cache;
pub mod rows;
pub mod serial;
pub mod session_cache;
pub mod session_files;
pub mod shared_cte;
mod skipped_lines;
pub mod stores;

pub use blocking::{run_blocking, BlockingError};
pub use dialect::UrsaDialect;
pub use error::user_message;
pub use file_table::{open_file_table, open_files, FileFormat, FileOptions};
pub use memory::{reset_limit as reset_memory_limit, SETTING as MEMORY_LIMIT};
pub use stores::{ensure_object_store, ensure_object_store_for};

/// A session with Ursa's defaults.
///
/// Unlike DataFusion's default, a Parquet file's schema metadata is kept when
/// it is read (`datafusion.execution.parquet.skip_metadata = false`), so the
/// `ursa.*` column roles a result was written with (#431) come back with it,
/// as they do from an Arrow file. `SET datafusion.execution.parquet.skip_metadata = true`
/// drops them again.
pub fn new_session() -> SessionContext {
    let mut config = SessionConfig::new();
    config.options_mut().execution.parquet.skip_metadata = false;
    new_session_with_config(config)
}

/// A session with Ursa's file tables over `config`. `information_schema` is
/// turned on, so `SHOW TABLES` and `SHOW COLUMNS` work. Its operators hold at
/// most 80% of the memory there is, or spill or give an error ([`memory`]).
///
/// In the browser (wasm32) the session plans for one partition. DataFusion runs
/// each extra partition as a spawned Tokio task, and the browser build has no
/// runtime to spawn on; its futures are driven from JavaScript's event loop, as
/// in DataFusion's own `wasmtest` crate (#278).
pub fn new_session_with_config(config: SessionConfig) -> SessionContext {
    #[cfg(target_arch = "wasm32")]
    let config = serial::single_task_config(config);
    let config = graph::with_algorithms(graph::with_registry(config.with_information_schema(true)));
    let config = database::with_database_slot(options::with_options(config));
    let config = notices::with_notice_slot(config);
    let config = read_functions::with_read_tables(config);
    let config = foreign_keys::with_foreign_keys(config);
    let ctx = SessionContext::new_with_config_rt(config, memory::runtime());
    // Graph schemas are added to and dropped from the unwrapped catalogs.
    graph::registry_of(&ctx).set_catalogs(Arc::clone(ctx.state().catalog_list()));
    // As `SessionContext::enable_url_table` does, with Ursa's factory in place
    // of DataFusion's.
    let factory = Arc::new(file_table::FileTableFactory::default());
    let catalogs = Arc::new(DynamicFileCatalog::new(
        Arc::clone(ctx.state().catalog_list()),
        Arc::clone(&factory) as _,
    ));
    let session_id = ctx.session_id();
    let ctx = ctx
        .into_state_builder()
        .with_session_id(session_id)
        .with_catalog_list(catalogs)
        .with_query_planner(graph::query_planner())
        // A graph function in a LATERAL join, once per row (URSA-131).
        .with_analyzer_rule(graph::apply_rule())
        // A count of a match's paths without listing them (URSA-146).
        .with_optimizer_rule(graph::factorized_count_rule())
        // A count of a triangle's matches or of walks, by the index (URSA-80).
        .with_optimizer_rule(graph::match_count_rule())
        .with_physical_optimizer_rule(graph::edge_order_rule())
        // Ties under a limit settled by the function's row order (URSA-108).
        .with_physical_optimizer_rule(graph::tie_order_rule())
        // Ids read only for the rows a limit keeps (URSA-98).
        .with_physical_optimizer_rule(graph::late_ids_rule())
        // A pattern's chain of edges as one operator (URSA-79).
        .with_physical_optimizer_rule(graph::pattern_fuse_rule())
        // COPY … TO a JSON file keeps the keys of NULL values (URSA-216).
        .with_physical_optimizer_rule(Arc::new(json_nulls::WriteNulls));
    // In the browser, after the graph rules: every plan runs on the task
    // that polls it.
    #[cfg(target_arch = "wasm32")]
    let ctx = ctx.with_physical_optimizer_rule(Arc::new(serial::SingleTask));
    // Hide the inputs a path search over a held index skips.
    let ctx = ctx.with_physical_optimizer_rule(graph::collapse_held_rule());
    // Last of all: draw each shared CTE's plan (URSA-233).
    let ctx = ctx.with_physical_optimizer_rule(Arc::new(shared_cte::Reveal));
    let state = ctx.build();
    // First of the analyzer rules, before type coercion: graph results' id
    // type as `ursa.id_output` says (URSA-78 spike).
    let analyzer: Vec<_> = std::iter::once(graph::id_output_rule())
        .chain(state.analyzer().rules.iter().cloned())
        .chain([
            // Subqueries where the rules that make joins of them look.
            Arc::new(planner_fixes::HoistSubqueries) as _,
            // Last: CTEs evaluated once, out of the optimizer's reach
            // (URSA-233).
            Arc::new(shared_cte::Seal) as _,
        ])
        .collect();
    // DataFusion's rules, with the ones that give wrong answers corrected.
    let optimizer = planner_fixes::optimizer_rules(state.optimizers());
    let physical = planner_fixes::physical_optimizer_rules(state.physical_optimizers());
    let mut state = SessionStateBuilder::new_from_existing(state)
        .with_analyzer_rules(analyzer)
        .with_optimizer_rules(optimizer)
        .with_physical_optimizer_rules(physical)
        .build();
    // Parquet files have their footers checked before the parquet crate
    // reads them: a truncated or fake file is an error, not a panic (#332).
    state
        .register_file_format(
            Arc::new(ursa_io::parquet_footer::ValidParquetFactory::new()),
            true,
        )
        .expect("registering a file format cannot fail");
    // ... and an empty one is an error, not zero rows: DataFusion's listing
    // skips a 0-byte file before the format sees it.
    if let Some(parquet) = state.table_factories_mut().get_mut("PARQUET") {
        *parquet = Arc::new(file_table::CheckedParquetTables(Arc::clone(parquet)));
    }
    for ext in ["jsonl", "ndjson"] {
        state
            .register_file_format(Arc::new(file_table::JsonLines(ext)), false)
            .expect("registering a file format cannot fail");
    }
    let ctx: SessionContext = state.into();
    graph::register_functions(&ctx).expect("registering a relation planner cannot fail");
    // DuckDB's names for DataFusion's functions: list_value, strftime, … (#417).
    duckdb_functions::register(&ctx);
    // haversine(lat1, lon1, lat2, lon2), in kilometres (URSA-134).
    geo_functions::register(&ctx);
    let reads = read_functions::ReadFunctions::new(ctx.state().config())
        .expect("the session config has a place for read_* tables");
    ctx.register_relation_planner(Arc::new(reads))
        .expect("registering a relation planner cannot fail");
    // Last, so it is asked first.
    planner_fixes::register(&ctx).expect("registering a relation planner cannot fail");
    factory.attach(ctx.state_weak_ref());
    ctx
}
