//! `COPY GRAPH g TO` and `COPY GRAPH g FROM`: a graph's index written to a
//! graph file, and a later session that loads it instead of building one.
//! The loaded index must answer every query as a built one does, and a file
//! written from other versions of the graph's source files is refused.

use std::path::Path;

use datafusion::arrow::util::display::{ArrayFormatter, FormatOptions};
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{index_builds, index_loads};
use ursa_sql::{execute_with_text, parse_sql_with_text_for};

async fn run(ctx: &SessionContext, sql: &str) -> datafusion::error::Result<Vec<String>> {
    let mut lines = Vec::new();
    for (statement, text) in parse_sql_with_text_for(ctx, sql)? {
        let batches = execute_with_text(ctx, statement, &text)
            .await?
            .collect()
            .await?;
        lines.clear();
        let options = FormatOptions::default();
        for batch in &batches {
            let formatters: Vec<_> = batch
                .columns()
                .iter()
                .map(|c| ArrayFormatter::try_new(c.as_ref(), &options).unwrap())
                .collect();
            for row in 0..batch.num_rows() {
                let cells: Vec<_> = formatters
                    .iter()
                    .map(|f| f.value(row).to_string())
                    .collect();
                lines.push(cells.join(","));
            }
        }
    }
    lines.sort();
    Ok(lines)
}

async fn ok(ctx: &SessionContext, sql: &str) -> Vec<String> {
    run(ctx, sql)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {}", ursa_engine::user_message(&e)))
}

async fn write_data(dir: &Path) {
    let ctx = ursa_engine::new_session();
    let d = dir.display();
    ok(
        &ctx,
        &format!(
            "COPY (SELECT (i*7919 % 1500) AS src, ((i*i+3) % 1600) AS dst,
                              (i % 9) + 0.5 AS w, i % 4 AS kind FROM range(12000) t(i))
                   TO '{d}/edges.parquet';
                 COPY (SELECT i AS id, 'n' || i AS name, i % 5 AS grp FROM range(1550) t(i))
                   TO '{d}/nodes.parquet';"
        ),
    )
    .await;
}

/// A session over the files in `dir` with graph `g` defined. The vertex
/// table has fewer ids than the edges name, so rows are dropped.
async fn session(dir: &Path) -> SessionContext {
    let ctx = ursa_engine::new_session();
    let d = dir.display();
    ok(
        &ctx,
        &format!(
            "CREATE VIEW e AS SELECT * FROM '{d}/edges.parquet';
             CREATE VIEW v AS SELECT * FROM '{d}/nodes.parquet';
             CREATE PROPERTY GRAPH g VERTEX TABLES (v KEY (id))
               EDGE TABLES (e SOURCE KEY (src) REFERENCES v (id)
                              DESTINATION KEY (dst) REFERENCES v (id));"
        ),
    )
    .await;
    ctx
}

const QUERIES: &[&str] = &[
    "SELECT * FROM degree(g, direction => 'both')",
    "SELECT * FROM pagerank(g)",
    "SELECT * FROM pagerank(g, weight => w)",
    "SELECT * FROM connected_components(g)",
    "SELECT * FROM distances(g, source => 3, weight => w)",
    "SELECT * FROM triangle_count(g)",
    "SELECT * FROM GRAPH_TABLE (g MATCH (a:v)-[x:e]->(b:v)
       WHERE a.grp = 1 AND x.kind = 2
       COLUMNS (a.id AS a, b.name AS b, x.w AS w))",
];

#[tokio::test(flavor = "multi_thread")]
async fn a_graph_file_loads_an_index_that_answers_as_a_built_one() {
    let dir = tempfile::tempdir().unwrap();
    write_data(dir.path()).await;
    let file = dir.path().join("g.ugi");
    let file = file.display();

    let built = session(dir.path()).await;
    let mut expected = Vec::new();
    for q in QUERIES {
        expected.push(ok(&built, q).await);
    }
    let wrote = ok(&built, &format!("COPY GRAPH g TO '{file}'")).await;
    assert_eq!(wrote.len(), 1);
    assert!(wrote[0].starts_with(&format!("g,{file},")), "{wrote:?}");

    let loaded = session(dir.path()).await;
    let read = ok(&loaded, &format!("COPY GRAPH g FROM '{file}'")).await;
    assert_eq!(read, wrote);
    assert_eq!(index_loads(&loaded), 1);
    for (q, want) in QUERIES.iter().zip(&expected) {
        assert_eq!(&ok(&loaded, q).await, want, "{q}");
    }
    assert_eq!(index_builds(&loaded), 0, "the file's index is used");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_from_other_versions_of_the_source_files_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    write_data(dir.path()).await;
    let file = dir.path().join("g.ugi");
    let file = file.display();
    ok(
        &session(dir.path()).await,
        &format!("COPY GRAPH g TO '{file}'"),
    )
    .await;

    // Rewrite the edges with fewer rows: the file no longer describes them.
    let d = dir.path().display();
    let ctx = ursa_engine::new_session();
    ok(
        &ctx,
        &format!("COPY (SELECT * FROM '{d}/edges.parquet' LIMIT 100) TO '{d}/fewer.parquet'"),
    )
    .await;
    std::fs::rename(
        dir.path().join("fewer.parquet"),
        dir.path().join("edges.parquet"),
    )
    .unwrap();

    let stale = session(dir.path()).await;
    let err = run(&stale, &format!("COPY GRAPH g FROM '{file}'"))
        .await
        .unwrap_err();
    let message = ursa_engine::user_message(&err);
    assert!(message.contains("other versions"), "{message}");
    assert_eq!(index_loads(&stale), 0);
}
