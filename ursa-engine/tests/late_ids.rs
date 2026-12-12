//! An algorithm result's ids read only for the rows a limit keeps (URSA-98):
//! the rows, their order (ties included) and the schema are those of the
//! plan without the rewrite, on graphs of integer and string ids, relabelled
//! and not, built in memory and read from a `.ursa` file.

use std::path::Path;
use std::sync::Arc;

use datafusion::arrow::record_batch::RecordBatch;
use datafusion::arrow::util::pretty::pretty_format_batches;
use datafusion::common::TableReference;
use datafusion::execution::SessionStateBuilder;
use datafusion::prelude::SessionContext;
use ursa_engine::database::{self, Database, OpenOptions};
use ursa_engine::graph::{index_builds, index_loads, registry_of, EdgeTable, GraphDef};
use ursa_engine::new_session;

async fn collect(ctx: &SessionContext, sql: &str) -> Vec<RecordBatch> {
    ctx.sql(sql).await.unwrap().collect().await.unwrap()
}

async fn plan(ctx: &SessionContext, sql: &str) -> String {
    let batches = collect(ctx, &format!("EXPLAIN {sql}")).await;
    pretty_format_batches(&batches).unwrap().to_string()
}

/// The same session without the rewrite: its state, with the rule left out.
fn without_rewrite(ctx: &SessionContext) -> SessionContext {
    let state = ctx.state();
    let rules = state
        .physical_optimizers()
        .iter()
        .filter(|rule| rule.name() != "late_ids")
        .cloned()
        .collect();
    let state = SessionStateBuilder::new_from_existing(state)
        .with_physical_optimizer_rules(rules)
        .build();
    SessionContext::new_with_state(state)
}

/// Write `n` edges to a Parquet file in `dir`: node ids repeat, so degrees
/// and scores tie, on `nodes` nodes; string ids if `strings`.
async fn edges(dir: &Path, name: &str, n: u64, nodes: u64, strings: bool) -> String {
    let file = dir.join(format!("{name}.parquet")).display().to_string();
    let id = |e: &str| match strings {
        true => format!("'n' || CAST({e} AS VARCHAR)"),
        false => e.to_string(),
    };
    let sql = format!(
        "COPY (SELECT {} AS src, {} AS dst FROM generate_series(0, {}) ORDER BY value) \
         TO '{file}'",
        id(&format!("(value * 7919) % {nodes}")),
        id(&format!("(value * 104729 + 13) % {}", nodes / 2 + 1)),
        n - 1
    );
    collect(&SessionContext::new(), &sql).await;
    file
}

fn define(ctx: &SessionContext, graph: &str, view: &str) {
    registry_of(ctx).put(GraphDef {
        name: graph.into(),
        edges: EdgeTable::new(TableReference::bare(view), "src", "dst"),
        vertices: None,
    });
}

async fn view(ctx: &SessionContext, view: &str, file: &str) {
    collect(
        ctx,
        &format!("CREATE OR REPLACE VIEW {view} AS SELECT * FROM '{file}'"),
    )
    .await;
}

/// Queries the rule rewrites over graph `g`.
fn rewritten(g: &str) -> Vec<String> {
    [
        "SELECT * FROM degree({g}) ORDER BY degree DESC LIMIT 10",
        "SELECT * FROM degree({g}) ORDER BY degree LIMIT 300",
        "SELECT * FROM pagerank({g}) ORDER BY pagerank DESC LIMIT 10",
        "SELECT id, round(pagerank, 3) AS p FROM pagerank({g}) ORDER BY p DESC LIMIT 40",
        "SELECT * FROM connected_components({g}) ORDER BY connected_components LIMIT 50",
        "SELECT id AS a, degree, id AS b FROM degree({g}) ORDER BY degree DESC LIMIT 25",
        "SELECT * FROM degree({g}) WHERE degree > 2 ORDER BY degree LIMIT 20",
        "SELECT * FROM degree({g}) ORDER BY degree DESC LIMIT 5 OFFSET 37",
        "SELECT * FROM degree({g}) LIMIT 7",
        "SELECT * FROM degree({g}) LIMIT 5 OFFSET 1000",
    ]
    .iter()
    .map(|q| q.replace("{g}", g))
    .collect()
}

/// Queries it leaves as they are: the `id` column is read below the limit.
fn kept(g: &str) -> Vec<String> {
    [
        "SELECT * FROM degree({g}) ORDER BY degree DESC, id LIMIT 10",
        "SELECT * FROM degree({g}) ORDER BY id LIMIT 10",
        "SELECT * FROM degree({g}) WHERE CAST(id AS VARCHAR) <> '5' ORDER BY degree LIMIT 10",
        "SELECT degree FROM degree({g}) ORDER BY degree DESC LIMIT 10",
        "SELECT * FROM degree({g}) ORDER BY degree LIMIT 0",
    ]
    .iter()
    .map(|q| q.replace("{g}", g))
    .collect()
}

/// Every query gives what it gives without the rewrite, in several batch
/// sizes and partition counts; the rewritten ones read their ids late.
async fn same_rows(ctx: &SessionContext, g: &str) {
    for (batch_size, partitions) in [(8192, 4), (1000, 3), (97, 1)] {
        for setting in [
            format!("SET datafusion.execution.batch_size = {batch_size}"),
            format!("SET datafusion.execution.target_partitions = {partitions}"),
        ] {
            collect(ctx, &setting).await;
        }
        let plain = without_rewrite(ctx);
        let mut compared = 0;
        for (sql, late) in rewritten(g)
            .into_iter()
            .map(|q| (q, true))
            .chain(kept(g).into_iter().map(|q| (q, false)))
        {
            let (explained, plain_plan) = (plan(ctx, &sql).await, plan(&plain, &sql).await);
            assert!(!plain_plan.contains("GraphIdsExec"));
            // Rows spread over partitions by a round-robin repartition are
            // not in a fixed order, and ties between them are settled
            // differently from run to run, with the rewrite or without: such
            // a plan is left as it is.
            let spread = plain_plan.contains("RoundRobinBatch");
            assert_eq!(
                explained.contains("GraphIdsExec"),
                late && !spread,
                "{sql}\n{explained}"
            );
            if spread {
                eprintln!("spread, not compared: {sql} ({partitions} partitions)");
                continue;
            }
            compared += usize::from(late);
            let (got, want) = (collect(ctx, &sql).await, collect(&plain, &sql).await);
            let schema = ctx.sql(&sql).await.unwrap().schema().as_arrow().clone();
            for batch in &got {
                assert_eq!(batch.schema().as_ref(), &schema, "{sql}");
            }
            let (got, want) = (
                pretty_format_batches(&got).unwrap().to_string(),
                pretty_format_batches(&want).unwrap().to_string(),
            );
            assert_eq!(
                got, want,
                "{sql} ({batch_size} rows a batch, {partitions} partitions)"
            );
        }
        assert!(compared >= 8, "{compared} rewritten queries compared");
    }
}

/// Integer and string ids, on a graph relabelled for locality (65,536
/// edges or more) and on one that is not.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_limit_over_an_algorithm_gives_the_rows_it_gave() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = new_session();
    for (name, n, nodes, strings) in [
        ("big_ints", 120_000, 30_011, false),
        ("big_strings", 120_000, 30_011, true),
        ("small_ints", 3_000, 1_009, false),
        ("small_strings", 3_000, 1_009, true),
    ] {
        let file = edges(dir.path(), name, n, nodes, strings).await;
        view(&ctx, &format!("{name}_edges"), &file).await;
        define(&ctx, name, &format!("{name}_edges"));
    }
    for g in ["big_ints", "big_strings", "small_ints", "small_strings"] {
        same_rows(&ctx, g).await;
    }
}

/// The same over an index read back from a `.ursa` file.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_limit_over_a_stored_index_gives_the_rows_it_gave() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("g.ursa");
    let mut files = Vec::new();
    for (name, strings) in [("ints", false), ("strings", true)] {
        files.push((
            name,
            edges(dir.path(), name, 100_000, 25_013, strings).await,
        ));
    }
    let session = |path: &Path| {
        let ctx = new_session();
        let db = Database::open(path, &OpenOptions::default()).unwrap();
        database::slot(&ctx.state()).set(Arc::new(db)).unwrap();
        ctx
    };
    // Build and store the indexes.
    let first = session(&db_path);
    for (name, file) in &files {
        view(&first, &format!("{name}_edges"), file).await;
        define(&first, name, &format!("{name}_edges"));
        collect(&first, &format!("SELECT count(*) FROM degree({name})")).await;
    }
    assert_eq!(index_builds(&first), 2);
    drop(first);
    let ctx = session(&db_path);
    for (name, file) in &files {
        view(&ctx, &format!("{name}_edges"), file).await;
        define(&ctx, name, &format!("{name}_edges"));
        same_rows(&ctx, name).await;
    }
    assert_eq!(index_builds(&ctx), 0, "read back, not built");
    assert_eq!(index_loads(&ctx), 2);
}
