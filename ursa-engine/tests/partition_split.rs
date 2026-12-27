//! The edges of a `partition =>` call read once for all its runs (URSA-231):
//! each run returns, row for row and in the same order, what the call returns
//! over a graph of that value's rows, whatever the edge table is.

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use datafusion::arrow::datatypes::DataType;
use datafusion::arrow::util::display::{ArrayFormatter, FormatOptions};
use datafusion::common::TableReference;
use datafusion::logical_expr::{create_udf, ColumnarValue, Volatility};
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{index_builds, registry_of, EdgeTable, GraphDef};
use ursa_engine::{new_session, user_message};

async fn run(ctx: &SessionContext, sql: &str) -> Vec<String> {
    let batches = match ctx.sql(sql).await {
        Ok(df) => df.collect().await,
        Err(e) => Err(e),
    };
    let batches = batches.unwrap_or_else(|e| panic!("{sql}:\n{}", user_message(&e)));
    let options = FormatOptions::default().with_null("NULL");
    let mut rows = Vec::new();
    for batch in &batches {
        let columns: Vec<ArrayFormatter> = batch
            .columns()
            .iter()
            .map(|c| ArrayFormatter::try_new(c.as_ref(), &options).unwrap())
            .collect();
        for row in 0..batch.num_rows() {
            let row: Vec<String> = columns.iter().map(|c| c.value(row).to_string()).collect();
            rows.push(row.join("|"));
        }
    }
    rows
}

async fn error(ctx: &SessionContext, sql: &str) -> String {
    let e = match ctx.sql(sql).await {
        Ok(df) => df.collect().await.err(),
        Err(e) => Some(e),
    };
    user_message(&e.unwrap_or_else(|| panic!("{sql}: no error")))
}

async fn graph(ctx: &SessionContext, name: &str, table: &str, sql: &str) {
    ctx.sql(&format!("CREATE VIEW {table} AS {sql}"))
        .await
        .unwrap();
    registry_of(ctx).put(GraphDef {
        name: name.into(),
        edges: EdgeTable::new(TableReference::bare(table), "src", "dst"),
        vertices: None,
    });
}

/// Rows `src,dst,m,w,at` in no order, some with a NULL month or end.
fn csv(seed: u64, n: usize, months: u64) -> String {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut next = move |below: u64| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        (x >> 20) % below
    };
    let mut text = String::from("src,dst,m,w,at\n");
    for i in 0..n {
        let (s, d, m, w) = (next(25), next(25), next(months), next(40));
        let src = if i % 41 == 7 {
            String::new()
        } else {
            s.to_string()
        };
        let month = if i % 29 == 3 {
            String::new()
        } else {
            m.to_string()
        };
        text += &format!(
            "{src},{d},{month},{}.25,2024-0{}-1{}T10:00:00\n",
            w,
            m + 1,
            i % 9
        );
    }
    text
}

/// The edge tables tried: a name, and its query.
fn tables(dir: &Path) -> Vec<(&'static str, String)> {
    for (file, seed, n) in [("a", 1, 400), ("b", 2, 300), ("c", 3, 5)] {
        std::fs::write(dir.join(format!("{file}.csv")), csv(seed, n, 6)).unwrap();
    }
    let file = |name: &str| format!("'{}'", dir.join(format!("{name}.csv")).display());
    let (a, b, c) = (file("a"), file("b"), file("c"));
    let columns = "src, dst, w, at";
    let one_row: Vec<String> = (0..30)
        .map(|i| {
            format!(
                "SELECT {} AS src, {} AS dst, {} AS m, 1.5 AS w",
                i % 7,
                i % 5 + 3,
                i / 2
            )
        })
        .collect();
    let of_values: Vec<String> = (0..6)
        .map(|i| {
            format!(
                "SELECT column1 AS src, column2 AS dst, column3 AS m, 2.5 AS w \
                 FROM (VALUES (9, {i}, {i}), (4, 8, {i}), (7, 1, {i}), (1, 9, {i}))"
            )
        })
        .collect();
    vec![
        ("file", format!("SELECT * FROM {a}")),
        ("filter", format!("SELECT * FROM {a} WHERE w > 5")),
        ("files", format!("SELECT * FROM {a} UNION ALL SELECT * FROM {b}")),
        // Each month a branch, as files of one month each are put together:
        // its rows keep the file's order.
        (
            "constants",
            format!(
                "SELECT {columns}, 0 AS m FROM {a} UNION ALL SELECT {columns}, 1 AS m FROM {b} \
                 UNION ALL SELECT {columns}, 2 AS m FROM {c}"
            ),
        ),
        // Two branches of one month, one of which has no rows.
        (
            "constant_twice",
            format!(
                "SELECT {columns}, 0 AS m FROM {a} UNION ALL SELECT {columns}, 1 AS m FROM {b} \
                 UNION ALL SELECT {columns}, 0 AS m FROM {b} WHERE w > 1000"
            ),
        ),
        (
            "constant_and_column",
            format!("SELECT {columns}, 9 AS m FROM {a} UNION ALL SELECT {columns}, m FROM {b}"),
        ),
        (
            "contradicted",
            format!(
                "SELECT {columns}, m FROM {a} WHERE m = 1 \
                 UNION ALL SELECT {columns}, m FROM {b} WHERE m = 2"
            ),
        ),
        ("one_row", one_row.join(" UNION ALL ")),
        ("of_values", of_values.join(" UNION ALL ")),
        (
            "distinct",
            format!("SELECT * FROM {a} UNION SELECT * FROM {b}"),
        ),
        (
            "grouped",
            format!("SELECT src, dst, m, count(*) AS w FROM {a} GROUP BY src, dst, m"),
        ),
        (
            "floats",
            format!("SELECT src, dst, m, sum(w) AS w FROM {a} GROUP BY src, dst, m"),
        ),
        (
            "joined",
            format!(
                "SELECT x.src, y.dst, x.m, x.w FROM {a} x JOIN {b} y \
                 ON x.dst = y.src AND x.m = y.m"
            ),
        ),
        (
            "outer",
            format!("SELECT x.src, x.dst, x.m, y.w + 1 AS w FROM {b} x LEFT JOIN {c} y ON x.m = y.m WHERE y.w IS NOT NULL"),
        ),
        ("limited", format!("SELECT * FROM {a} LIMIT 200")),
    ]
}

/// Without an `ORDER BY`: the order of a run's rows is the graph's own.
#[tokio::test]
async fn a_run_is_the_call_over_a_graph_of_its_rows() {
    let dir = tempfile::tempdir().unwrap();
    for (table, sql) in tables(dir.path()) {
        let ctx = new_session();
        graph(&ctx, "g", "ties", &sql).await;
        for value in ["m", "m % 4", "CASE WHEN m < 2 THEN 'early' ELSE 'late' END"] {
            let values = run(
                &ctx,
                &format!(
                    "SELECT DISTINCT {value} AS v FROM ties WHERE {value} IS NOT NULL ORDER BY v"
                ),
            )
            .await;
            assert!(!values.is_empty(), "{table}");
            for (i, v) in values.iter().enumerate() {
                let v = match v.parse::<i64>() {
                    Ok(_) => v.clone(),
                    Err(_) => format!("'{v}'"),
                };
                let name = format!("v{i}_{}", value.len());
                let sql = format!("SELECT * FROM ties WHERE {value} = {v}");
                graph(&ctx, &name, &format!("ties_{name}"), &sql).await;
            }
            for call in [
                "pagerank({g}, weight => w)",
                "louvain({g}, seed => 3)",
                "connected_components({g})",
                "strength({g}, weight => w, direction => 'both')",
                "bridges({g})",
                "describe({g})",
                "algorithms({g}, degree(), betweenness(), s => strength(weight => w + 1))",
            ] {
                let mut want = Vec::new();
                for (i, v) in values.iter().enumerate() {
                    let of = call.replace("{g}", &format!("v{i}_{}", value.len()));
                    let rows = run(&ctx, &format!("SELECT * FROM {of}")).await;
                    want.extend(rows.into_iter().map(|row| format!("{v}|{row}")));
                }
                let of = call.replace("{g}", "g");
                let of = format!("{}, partition => {value})", &of[..of.len() - 1]);
                // Its cache holds other results' bytes by then.
                let columns = match call.starts_with("describe") {
                    true => "* EXCLUDE (result_cache_bytes)",
                    false => "*",
                };
                if call.starts_with("describe") {
                    for row in &mut want {
                        row.truncate(row.rfind('|').unwrap());
                    }
                }
                let got = run(&ctx, &format!("SELECT {columns} FROM {of}")).await;
                assert_eq!(got, want, "{table}: {of}");
            }
        }
    }
}

/// A view is evaluated once for all the runs, not once for each.
#[tokio::test]
async fn the_edge_table_is_read_once() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.csv"), csv(1, 400, 6)).unwrap();
    let ctx = new_session();
    let rows = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&rows);
    ctx.register_udf(create_udf(
        "seen",
        vec![DataType::Int64],
        DataType::Int64,
        Volatility::Immutable,
        Arc::new(move |args: &[ColumnarValue]| {
            if let ColumnarValue::Array(a) = &args[0] {
                count.fetch_add(a.len(), Ordering::Relaxed);
            }
            Ok(args[0].clone())
        }),
    ));
    let file = dir.path().join("a.csv");
    let sql = format!(
        "SELECT seen(src) AS src, dst, m, w FROM '{}'",
        file.display()
    );
    graph(&ctx, "g", "ties", &sql).await;
    let call = "SELECT * FROM pagerank(g, weight => w, partition => m)";
    let first = run(&ctx, call).await;
    assert!((380..=400).contains(&rows.load(Ordering::Relaxed)));
    // Each value has its own index, kept as any graph's is: again, nothing is
    // read, and nothing is built.
    assert_eq!(index_builds(&ctx), 6);
    assert_eq!(run(&ctx, call).await, first);
    assert_eq!(index_builds(&ctx), 6);
    assert!(rows.load(Ordering::Relaxed) <= 400);
    // The file changed: so do the indexes.
    std::fs::write(&file, csv(5, 500, 6)).unwrap();
    assert_ne!(run(&ctx, call).await, first);
    assert_eq!(index_builds(&ctx), 12);
}

/// An error in a run is the one the call gives.
#[tokio::test]
async fn an_error_in_a_run_is_the_calls_own() {
    let ctx = new_session();
    let sql = "SELECT 1 AS src, 2 AS dst, 1 AS m, 1.0 AS w \
               UNION ALL SELECT 2, 3, 2, -1.0";
    graph(&ctx, "g", "ties", sql).await;
    let got = error(
        &ctx,
        "SELECT * FROM pagerank(g, weight => w, partition => m)",
    )
    .await;
    graph(&ctx, "h", "minus", "SELECT * FROM ties WHERE m = 2").await;
    let want = error(&ctx, "SELECT * FROM pagerank(h, weight => w)").await;
    assert_eq!(got, want);
}

/// A notice is said once for a call, however many runs have it to say; one
/// with a number of each run gives the least and the greatest.
#[tokio::test]
async fn a_notice_is_said_once_for_all_the_runs() {
    let ctx = new_session();
    let said: Arc<Mutex<Vec<String>>> = Arc::default();
    let into = Arc::clone(&said);
    ursa_engine::notices::set_sink(
        &ctx.state(),
        Some(Arc::new(move |text: &str| {
            into.lock().unwrap().push(text.to_string())
        })),
    );
    let sql = "SELECT column1 AS src, column2 AS dst, column3 AS day FROM (VALUES \
               (1, 2, 1), (2, 3, 1), (1, 2, 2), (5, 6, 3), (6, 7, 3), (7, 8, 3))";
    graph(&ctx, "g", "ties", sql).await;
    let one_way = "degree() followed out-edges, the default direction, and no edge of g is \
                   stored both ways; if its edges are undirected, pass direction => 'both'";
    run(&ctx, "SELECT * FROM degree(g, partition => day)").await;
    assert_eq!(std::mem::take(&mut *said.lock().unwrap()), [one_way]);
    run(
        &ctx,
        "SELECT * FROM degree(g, direction => 'both', partition => day, \
         exclude => (SELECT * FROM (VALUES (1), (2), (3), (5))))",
    )
    .await;
    assert_eq!(
        std::mem::take(&mut *said.lock().unwrap()),
        [
            "degree(exclude =>): skipped 1 of the ids from the query, which is not a node of \
             graph 'g'",
            "degree(exclude =>): skipped 2 to 3 of the ids from the query, which are not nodes \
             of graph 'g' (in 2 runs of the call)",
        ]
    );
}
