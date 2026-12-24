//! A chain of edges from a known node as one operator, `PatternExpandExec`
//! (URSA-79), against the same chain as a search per edge joined on ids
//! (`SET ursa.pattern_expand = false`): the same rows, and at one partition,
//! where the joins' rows have an order, in the same order.

use std::fmt::Write as _;
use std::path::Path;

use datafusion::arrow::array::RecordBatch;
use datafusion::arrow::util::display::{ArrayFormatter, FormatOptions};
use datafusion::prelude::SessionContext;

async fn run(ctx: &SessionContext, sql: &str) -> datafusion::error::Result<Vec<RecordBatch>> {
    let mut batches = Vec::new();
    for statement in ursa_sql::parse_sql_for(ctx, sql)? {
        batches = ursa_sql::execute(ctx, statement).await?.collect().await?;
    }
    Ok(batches)
}

/// The rows of `sql`, in order, each with its columns' types.
async fn rows(ctx: &SessionContext, sql: &str) -> Vec<String> {
    let batches = run(ctx, sql)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {}", ursa_engine::user_message(&e)));
    let options = FormatOptions::default().with_null("NULL");
    let mut out = Vec::new();
    for batch in &batches {
        let columns: Vec<ArrayFormatter> = batch
            .columns()
            .iter()
            .map(|c| ArrayFormatter::try_new(c.as_ref(), &options).unwrap())
            .collect();
        for row in 0..batch.num_rows() {
            let values: Vec<String> = columns.iter().map(|c| c.value(row).to_string()).collect();
            out.push(values.join("|"));
        }
    }
    out
}

async fn err(ctx: &SessionContext, sql: &str) -> String {
    match run(ctx, sql).await {
        Ok(_) => panic!("{sql} should fail"),
        Err(e) => ursa_engine::user_message(&e),
    }
}

async fn plan(ctx: &SessionContext, query: &str) -> String {
    let lines = rows(ctx, &format!("EXPLAIN {query}")).await.join("\n");
    lines[lines.find("physical_plan").expect("a physical plan")..].to_string()
}

async fn set(ctx: &SessionContext, name: &str, value: impl std::fmt::Display) {
    run(ctx, &format!("SET {name} = {value}")).await.unwrap();
}

/// `query`'s rows through the operator, which its plan must have when
/// `fused` says so, checked against the joins' at one partition and at four.
async fn same(ctx: &SessionContext, query: &str, fused: bool) -> Vec<String> {
    let mut given = Vec::new();
    for partitions in [4, 1] {
        set(ctx, "datafusion.execution.target_partitions", partitions).await;
        set(ctx, "ursa.pattern_expand", false).await;
        let lowered = plan(ctx, query).await;
        assert!(!lowered.contains("PatternExpandExec"), "{query}\n{lowered}");
        assert!(!lowered.contains(", shared"), "{query}\n{lowered}");
        let mut joined = rows(ctx, query).await;
        set(ctx, "ursa.pattern_expand", true).await;
        let planned = plan(ctx, query).await;
        assert_eq!(
            planned.contains("PatternExpandExec"),
            fused,
            "{query} at {partitions} partitions\n{planned}\nlowered as\n{lowered}"
        );
        given = rows(ctx, query).await;
        let mut found = given.clone();
        if partitions > 1 {
            joined.sort();
            found.sort();
        }
        assert!(
            found == joined,
            "{query} at {partitions} partitions\nfound {found:#?}\njoined {joined:#?}\n{planned}\nlowered as\n{lowered}"
        );
    }
    given
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Ids {
    Int,
    Str,
}

impl Ids {
    fn of(self, n: u64) -> String {
        match self {
            Ids::Int => n.to_string(),
            Ids::Str => format!("'n{n}'"),
        }
    }
}

const NODES: u64 = 60;

/// Two graphs over the same 240 edges among nodes 0 to 49 of 60, some of them
/// loops and some parallel: `e` of the edges alone, and `v` with a vertex
/// table whose rows are in no order of their keys, as a `format` file.
async fn session(dir: &Path, ids: Ids, format: &str) -> SessionContext {
    let ctx = ursa_engine::new_session();
    let mut seed = 7u64;
    let mut random = move |n: u64| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) % n
    };
    let mut edges = String::new();
    for i in 0..240 {
        // Skewed, so some nodes have many edges and most few.
        let s = random(50) * random(50) / 50;
        let d = match i % 24 {
            0 => s,
            _ => random(50),
        };
        write!(edges, "({}, {}),", ids.of(s), ids.of(d)).unwrap();
        if i % 20 == 0 {
            write!(edges, "({}, {}),", ids.of(s), ids.of(d)).unwrap();
        }
    }
    let nodes: Vec<String> = (0..NODES)
        .map(|i| {
            let n = (i * 37 + 11) % NODES;
            let name = match n % 9 {
                0 => "NULL".to_string(),
                _ => format!("'name {n}'"),
            };
            format!("({}, {name}, {})", ids.of(n), n % 5)
        })
        .collect();
    let (e, v) = (
        dir.join("edges.parquet").display().to_string(),
        dir.join(format!("nodes.{format}")).display().to_string(),
    );
    run(
        &ctx,
        &format!(
            "COPY (SELECT * FROM (VALUES {}) t(src, dst)) TO '{e}';
             COPY (SELECT * FROM (VALUES {}) t(id, name, grp)) TO '{v}';
             CREATE VIEW ties AS SELECT * FROM '{e}';
             CREATE VIEW people AS SELECT * FROM '{v}';
             CREATE PROPERTY GRAPH e EDGE TABLES (ties SOURCE KEY (src) DESTINATION KEY (dst));
             CREATE PROPERTY GRAPH v VERTEX TABLES (people KEY (id))
               EDGE TABLES (ties SOURCE KEY (src) REFERENCES people (id)
                                 DESTINATION KEY (dst) REFERENCES people (id));",
            edges.trim_end_matches(','),
            nodes.join(",")
        ),
    )
    .await
    .unwrap_or_else(|e| panic!("{}", ursa_engine::user_message(&e)));
    ctx
}

const DIRECTIONS: [(&str, &str); 3] = [("-[", "]->"), ("<-[", "]-"), ("-[", "]-")];

/// Every pair of directions, from one node and from a list of them (one with
/// no edges); ids and, with a vertex table, properties of each node.
async fn chains(ctx: &SessionContext, ids: Ids, graph: &str) {
    let one = format!("a.id = {}", ids.of(3));
    let many = format!(
        "a.id IN ({}, {}, {}, {})",
        ids.of(41),
        ids.of(3),
        ids.of(17),
        ids.of(55)
    );
    let starts = [one.as_str(), many.as_str()];
    let mut columns = vec!["c.id AS c", "a.id AS a, b.id AS b, c.id AS c"];
    if graph == "v" {
        columns.extend([
            "c.name AS c",
            "a.name AS an, b.id AS b, b.name AS bn, c.id AS c, c.grp AS cg",
        ]);
    }
    let mut seen = 0;
    for start in &starts {
        for (l1, r1) in DIRECTIONS {
            for (l2, r2) in DIRECTIONS {
                for kept in &columns {
                    let query = format!(
                        "SELECT * FROM GRAPH_TABLE ({graph}
                           MATCH (a WHERE {start}){l1}e1{r1}(b){l2}e2{r2}(c) COLUMNS ({kept}))"
                    );
                    seen += same(ctx, &query, true).await.len();
                }
            }
        }
    }
    assert!(seen > 1_000, "{seen}");
    // Three edges, bound at either end.
    for (at, dirs) in [
        ("a", [0, 0, 0]),
        ("a", [0, 1, 2]),
        ("d", [0, 0, 0]),
        ("d", [2, 0, 1]),
    ] {
        let [(l1, r1), (l2, r2), (l3, r3)] = dirs.map(|d| DIRECTIONS[d]);
        let bound = |n: &str| match n == at {
            true => format!("{n} WHERE {n}.id = {}", ids.of(3)),
            false => n.to_string(),
        };
        let query = format!(
            "SELECT * FROM GRAPH_TABLE ({graph}
               MATCH ({}){l1}e1{r1}(b){l2}e2{r2}(c){l3}e3{r3}({})
               COLUMNS (a.id AS a, b.id AS b, c.id AS c, d.id AS d))",
            bound("a"),
            bound("d")
        );
        assert!(!same(ctx, &query, true).await.is_empty(), "{query}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn chains_are_the_joins_over_int_ids() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = session(dir.path(), Ids::Int, "parquet").await;
    chains(&ctx, Ids::Int, "e").await;
    chains(&ctx, Ids::Int, "v").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn chains_are_the_joins_over_string_ids() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = session(dir.path(), Ids::Str, "parquet").await;
    chains(&ctx, Ids::Str, "e").await;
    chains(&ctx, Ids::Str, "v").await;
}

/// A compressed index gives each node's edges sorted by neighbour; the rows
/// are still in edge-row order.
#[tokio::test(flavor = "multi_thread")]
async fn chains_are_the_joins_over_a_compressed_index() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = session(dir.path(), Ids::Str, "parquet").await;
    set(&ctx, "ursa.index_layout", "'compressed'").await;
    chains(&ctx, Ids::Str, "v").await;
}
