//! A top-k over a graph function's result gives the same rows, in the same
//! order, on every run, whatever the partition count and batch size, when
//! rows tie on the sort key (URSA-108): ties are settled by the function's
//! own row order, as on one partition.

use std::path::Path;

use datafusion::arrow::util::display::array_value_to_string;
use datafusion::arrow::util::pretty::pretty_format_batches;
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{registry_of, EdgeTable, GraphDef};
use ursa_engine::new_session;

async fn run(ctx: &SessionContext, sql: &str) -> String {
    let batches = ctx.sql(sql).await.unwrap().collect().await.unwrap();
    pretty_format_batches(&batches).unwrap().to_string()
}

/// Write `n` edges to a Parquet file in `dir` on `nodes` nodes, with many
/// nodes of the same degree; string ids if `strings`.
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
    run(&SessionContext::new(), &sql).await;
    file
}

/// Queries whose k-th row ties with rows they leave out: a top-k sort under
/// a filter, on a computed sort column, of the result's own columns, and a
/// `LIMIT` under a filter.
fn tied(g: &str) -> Vec<String> {
    [
        "SELECT * FROM degree({g}) WHERE degree > 2 ORDER BY degree LIMIT 20",
        "SELECT * FROM degree({g}) WHERE degree > 2 ORDER BY degree DESC LIMIT 20",
        "SELECT id, degree FROM degree({g}) WHERE degree < 10 ORDER BY degree DESC LIMIT 7",
        "SELECT id, round(pagerank, 4) AS pagerank FROM pagerank({g}) \
         ORDER BY pagerank DESC LIMIT 5",
        "SELECT id, degree % 3 AS d FROM degree({g}) ORDER BY d LIMIT 10",
        "SELECT * FROM degree({g}) WHERE degree > 2 ORDER BY degree LIMIT 5 OFFSET 30",
        "SELECT * FROM degree({g}) ORDER BY degree DESC LIMIT 30",
        "SELECT degree, id FROM degree({g}) WHERE degree > 2 LIMIT 15",
        "SELECT * FROM degree({g}) WHERE degree > 2 LIMIT 5 OFFSET 40",
    ]
    .iter()
    .map(|q| q.replace("{g}", g))
    .collect()
}

/// Settings of batch size and partition count.
const SETTINGS: [(usize, usize); 12] = [
    (8192, 1),
    (1000, 1),
    (97, 1),
    (8192, 3),
    (1000, 3),
    (97, 3),
    (8192, 4),
    (1000, 4),
    (97, 4),
    (8192, 8),
    (1000, 8),
    (97, 8),
];

async fn set(ctx: &SessionContext, batch_size: usize, partitions: usize) {
    run(
        ctx,
        &format!("SET datafusion.execution.batch_size = {batch_size}"),
    )
    .await;
    run(
        ctx,
        &format!("SET datafusion.execution.target_partitions = {partitions}"),
    )
    .await;
}

/// A session with graphs of integer and string ids, on a graph relabelled
/// for locality (65,536 edges or more) and on one that is not.
async fn session(dir: &Path) -> SessionContext {
    let ctx = new_session();
    for (name, n, nodes, strings) in [
        ("ints", 120_000, 30_011, false),
        ("strings", 120_000, 30_011, true),
        ("small", 3_000, 1_009, false),
    ] {
        let file = edges(dir, name, n, nodes, strings).await;
        run(
            &ctx,
            &format!("CREATE VIEW {name}_edges AS SELECT * FROM '{file}'"),
        )
        .await;
        registry_of(&ctx).put(GraphDef {
            name: name.into(),
            edges: EdgeTable::new(TableReference::bare(format!("{name}_edges")), "src", "dst"),
            vertices: None,
        });
    }
    ctx
}

/// Each query, run five times in each setting, gives what it gives on one
/// partition.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tied_rows_under_a_limit_do_not_change_with_the_run_or_the_settings() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = session(dir.path()).await;
    let queries: Vec<String> = ["ints", "strings", "small"]
        .iter()
        .flat_map(|g| tied(g))
        .collect();
    set(&ctx, 8192, 1).await;
    let mut first = Vec::new();
    for sql in &queries {
        first.push(run(&ctx, sql).await);
    }
    let mut differ = Vec::new();
    for (batch_size, partitions) in SETTINGS {
        set(&ctx, batch_size, partitions).await;
        for _ in 0..5 {
            for (sql, want) in queries.iter().zip(&first) {
                if &run(&ctx, sql).await != want {
                    differ.push(format!(
                        "{sql} ({partitions} partitions, {batch_size} rows a batch)"
                    ));
                }
            }
        }
    }
    assert!(
        differ.is_empty(),
        "{} of {} runs differ from the first:\n{}",
        differ.len(),
        queries.len() * SETTINGS.len() * 5,
        differ.join("\n")
    );
}

/// `(id, degree)` of the rows of `sql`, as text.
async fn rows(ctx: &SessionContext, sql: &str) -> Vec<(String, String)> {
    let batches = ctx.sql(sql).await.unwrap().collect().await.unwrap();
    let mut rows = Vec::new();
    for batch in &batches {
        let (id, degree) = (
            batch.column_by_name("id").unwrap(),
            batch.column_by_name("degree").unwrap(),
        );
        for i in 0..batch.num_rows() {
            rows.push((
                array_value_to_string(id, i).unwrap(),
                array_value_to_string(degree, i).unwrap(),
            ));
        }
    }
    rows
}

/// Rows that tie come in the function's own row order, the rows that do
/// not as the sort puts them: what a stable sort of the function's rows
/// gives.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tied_rows_come_in_the_functions_row_order() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = session(dir.path()).await;
    for g in ["ints", "strings"] {
        // The function's rows in its own order: one partition, no sort.
        set(&ctx, 8192, 1).await;
        let all = rows(&ctx, &format!("SELECT id, degree FROM degree({g})")).await;
        let degree = |row: &(String, String)| row.1.parse::<u64>().unwrap();
        for (batch_size, partitions) in SETTINGS {
            set(&ctx, batch_size, partitions).await;
            for descending in [false, true] {
                let mut want: Vec<_> = all.iter().filter(|r| degree(r) > 2).cloned().collect();
                // Stable: ties keep the function's order.
                want.sort_by_key(|r| match descending {
                    false => degree(r) as i64,
                    true => -(degree(r) as i64),
                });
                let want: Vec<_> = want.into_iter().skip(30).take(25).collect();
                let order = if descending { "DESC" } else { "ASC" };
                let sql = format!(
                    "SELECT * FROM degree({g}) WHERE degree > 2 \
                     ORDER BY degree {order} LIMIT 25 OFFSET 30"
                );
                assert_eq!(
                    rows(&ctx, &sql).await,
                    want,
                    "{sql} ({partitions} partitions, {batch_size} rows a batch)"
                );
            }
        }
    }
}
