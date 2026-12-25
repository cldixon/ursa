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
    // Without a vertex table there are no properties to vary.
    let starts = match graph {
        "v" => vec![one.as_str(), many.as_str()],
        _ => vec![many.as_str()],
    };
    let mut columns = vec!["c.id AS c", "a.id AS a, b.id AS b, c.id AS c"];
    if graph == "v" {
        columns = vec![
            "c.name AS c",
            "a.name AS an, b.id AS b, b.name AS bn, c.id AS c, c.grp AS cg",
        ];
    }
    let mut seen = 0;
    for (start, columns) in starts.iter().zip([&columns[..], &columns[1..]]) {
        for (l1, r1) in DIRECTIONS {
            for (l2, r2) in DIRECTIONS {
                for kept in columns {
                    let query = format!(
                        "SELECT * FROM GRAPH_TABLE ({graph}
                           MATCH (a WHERE {start}){l1}e1{r1}(b){l2}e2{r2}(c) COLUMNS ({kept}))"
                    );
                    seen += same(ctx, &query, true).await.len();
                }
            }
        }
    }
    assert!(seen > 300, "{seen}");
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
        if graph == "v" {
            // The vertex table of the last node, and of every node.
            for kept in [
                "d.name AS d",
                "a.name AS a, b.name AS b, c.grp AS c, d.name AS d",
            ] {
                let query = query.replace("a.id AS a, b.id AS b, c.id AS c, d.id AS d", kept);
                assert!(!same(ctx, &query, true).await.is_empty(), "{query}");
            }
        }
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

fn graph_table(graph: &str, matched: &str, columns: &str) -> String {
    format!("SELECT * FROM GRAPH_TABLE ({graph} MATCH {matched} COLUMNS ({columns}))")
}

/// Conditions on the nodes after the first, on their ids and on properties,
/// and a node read only for its row.
#[tokio::test(flavor = "multi_thread")]
async fn conditions_on_later_nodes() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = session(dir.path(), Ids::Str, "parquet").await;
    for (matched, columns) in [
        (
            "(a WHERE a.id IN ('n0', 'n1', 'n3'))-[]->(b)-[]->(c WHERE c.id > 'n3')",
            "b.id AS b, c.id AS c",
        ),
        (
            "(a WHERE a.id IN ('n0', 'n1', 'n3'))-[]->(b WHERE b.grp = 2)-[]->(c)",
            "b.id AS b, c.id AS c",
        ),
        (
            "(a WHERE a.id IN ('n0', 'n1', 'n3'))-[]->(b)-[]->(c WHERE c.grp < 3)",
            "b.id AS b, c.name AS c",
        ),
        (
            "(a WHERE a.id = 'n3' AND a.name = 'name 3')-[]->(b)<-[]-(c)",
            "a.name AS a, c.id AS c",
        ),
    ] {
        let query = graph_table("v", matched, columns);
        assert!(!same(&ctx, &query, true).await.is_empty(), "{query}");
    }
}

/// A vertex table that is not one Parquet file has no rows to read by number: on a join's
/// probe side, it stays in the join.
#[tokio::test(flavor = "multi_thread")]
async fn a_csv_vertex_table() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = session(dir.path(), Ids::Str, "csv").await;
    let query = graph_table(
        "v",
        "(a WHERE a.id IN ('n0', 'n1', 'n3'))-[]->(b)-[]->(c)",
        "b.id AS b, c.id AS c",
    );
    assert!(!same(&ctx, &query, true).await.is_empty());
    let query = graph_table(
        "v",
        "(a WHERE a.id IN ('n0', 'n1', 'n3'))-[]->(b)-[]->(c)",
        "b.name AS b, c.name AS c",
    );
    assert!(!same(&ctx, &query, true).await.is_empty());
    assert!(plan(&ctx, &query).await.contains("HashJoinExec"));
}

/// Patterns that are no one chain of single edges are searches as before,
/// each run once however often it is in the plan. Of a cycle, the chain that
/// leads to its last edge is one operator.
#[tokio::test(flavor = "multi_thread")]
async fn other_patterns_keep_their_searches() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = session(dir.path(), Ids::Str, "parquet").await;
    for (rest, fused, shared) in [
        (
            "-[]->(b)-[]->(c WHERE c.id IN ('n5', 'n6', 'n7', 'n8'))",
            false,
            true,
        ),
        ("-[]->(b)-[]->(c)-[]->(a)", true, false),
        ("-[]->(b), (a)-[]->(c)", false, false),
        ("-[]->(b)-[]->{1,2}(c)", false, true),
        // The two edges are a chain; the condition is on its join with `c`.
        ("-[]->(b)-[]->(c WHERE c.name <> b.name)", true, false),
    ] {
        let matched = format!("(a WHERE a.id IN ('n0', 'n1', 'n3')){rest}");
        let query = graph_table("v", &matched, "b.id AS b, c.id AS c");
        assert!(!same(&ctx, &query, fused).await.is_empty(), "{query}");
        let planned = plan(&ctx, &query).await;
        assert_eq!(planned.contains(", shared"), shared, "{query}\n{planned}");
    }
}

/// A limit keeps the rows the joins' order puts first, and the aggregates,
/// joins and sorts above a chain read the same rows.
#[tokio::test(flavor = "multi_thread")]
async fn what_is_above_a_chain() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = session(dir.path(), Ids::Int, "parquet").await;
    let chain = graph_table(
        "v",
        "(a WHERE a.id = 3)-[]->(b)-[]->(c)",
        "b.id AS b, c.id AS c, c.name AS n",
    );
    for query in [
        format!("SELECT c, count(*), min(b) FROM ({chain}) GROUP BY c ORDER BY c"),
        format!("SELECT * FROM ({chain}) ORDER BY n, c, b LIMIT 9"),
        format!("SELECT x.b, y.c FROM ({chain}) x JOIN ({chain}) y ON x.c = y.b"),
        format!("SELECT DISTINCT n FROM ({chain}) UNION ALL SELECT n FROM ({chain}) WHERE c > 10 ORDER BY n"),
        format!("SELECT people.name FROM people WHERE id IN (SELECT c FROM ({chain}))"),
        // A table joined to the last node, with several rows for some.
        format!(
            "SELECT b, c, t.x FROM ({chain}) p JOIN (VALUES (1, 'x'), (30, 'u'), (1, 'y'), \
             (20, 'v'), (NULL, 'z'), (1, 'w'), (35, 'q')) t(id, x) ON t.id = p.c"
        ),
    ] {
        assert!(!same(&ctx, &query, true).await.is_empty(), "{query}");
    }
    set(&ctx, "datafusion.execution.target_partitions", 1).await;
    let all = rows(&ctx, &chain).await;
    for n in [0, 1, 7, 100_000] {
        let query = format!("{chain} LIMIT {n}");
        assert_eq!(rows(&ctx, &query).await, all[..n.min(all.len())], "{n}");
    }
}

/// `ursa.max_paths` refuses what it refused, with the same message: a chain
/// as one operator, and a search that shares its result.
#[tokio::test(flavor = "multi_thread")]
async fn max_paths_is_kept_to() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = session(dir.path(), Ids::Int, "parquet").await;
    for rest in ["-[]->(b)-[]-(c)", "-[]->(b)-[]->{1,2}(c)"] {
        let query = graph_table(
            "e",
            &format!("(a WHERE a.id IN (1, 2, 3)){rest}"),
            "b.id AS b, c.id AS c",
        );
        let mut refused = 0;
        for limit in [1, 10, 20, 40, 80, 160, 320, 640, 100_000] {
            set(&ctx, "ursa.max_paths", limit).await;
            let mut outcomes = Vec::new();
            for expand in [false, true] {
                set(&ctx, "ursa.pattern_expand", expand).await;
                outcomes.push(match run(&ctx, &query).await {
                    Ok(_) => "rows".to_string(),
                    Err(e) => ursa_engine::user_message(&e),
                });
            }
            assert_eq!(outcomes[0], outcomes[1], "ursa.max_paths = {limit}");
            refused += usize::from(outcomes[0] != "rows");
        }
        assert!((1..9).contains(&refused), "{refused}: {query}");
    }
}

/// Few nodes of a large vertex table are read by their row numbers: over
/// row groups, over a relabelled index, and with keys in no order.
#[tokio::test(flavor = "multi_thread")]
async fn properties_are_read_by_row_number() {
    const N: u64 = 20_000;
    for ids in [Ids::Int, Ids::Str] {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ursa_engine::new_session();
        let id = |n: &str| match ids {
            Ids::Int => format!("({n})"),
            Ids::Str => format!("('n' || ({n}))"),
        };
        let (e, v) = (
            dir.path().join("e.parquet").display().to_string(),
            dir.path().join("v.parquet").display().to_string(),
        );
        run(
            &ctx,
            &format!(
                "SET datafusion.execution.parquet.max_row_group_size = 3000;
                 COPY (SELECT {} AS src, {} AS dst FROM generate_series(0, 59999) t(i)) TO '{e}';
                 COPY (SELECT {} AS id, 'name ' || (i * 7919 % {N}) AS name
                       FROM generate_series(0, {N} - 1) t(i)) TO '{v}';
                 CREATE VIEW ties AS SELECT * FROM '{e}';
                 CREATE VIEW people AS SELECT * FROM '{v}';
                 CREATE PROPERTY GRAPH v VERTEX TABLES (people KEY (id))
                   EDGE TABLES (ties SOURCE KEY (src) REFERENCES people (id)
                                     DESTINATION KEY (dst) REFERENCES people (id));",
                id(&format!("i % {N}")),
                id(&format!("(i * 31 + i / {N} * 7) % {N}")),
                id(&format!("i * 7919 % {N}")),
            ),
        )
        .await
        .unwrap_or_else(|e| panic!("{}", ursa_engine::user_message(&e)));
        for relabel in [true, false] {
            set(&ctx, "ursa.relabel", relabel).await;
            let matched = format!("(a WHERE a.id = {})-[]->(b)-[]->(c)", ids.of(4));
            let query = graph_table(
                "v",
                &matched,
                "a.name AS a, b.name AS b, c.id AS c, c.name AS n",
            );
            let given = same(&ctx, &query, true).await;
            assert!(!given.is_empty());
            for row in &given {
                let c: Vec<&str> = row.split('|').collect();
                assert_eq!(c[3], format!("name {}", c[2].trim_start_matches('n')));
            }
            // The last node's table is joined to the edges that reach it (it
            // was a cross join with the first edge before URSA-215).
            let query3 = graph_table("v", &format!("{matched}-[]->(d)"), "d.id AS d, d.name AS n");
            set(&ctx, "ursa.pattern_expand", false).await;
            let lowered = plan(&ctx, &query3).await;
            assert!(!lowered.contains("CrossJoinExec"), "{lowered}");
            assert!(!same(&ctx, &query3, true).await.is_empty());
            let query3 = query3.replace("->(d)", "->(d WHERE d.name <> 'name 1')");
            assert!(!same(&ctx, &query3, true).await.is_empty());
            let analyzed = rows(&ctx, &format!("EXPLAIN ANALYZE {query}"))
                .await
                .join("\n");
            let (_, read) = analyzed.split_once("vertex_rows=").expect("the metric");
            let read: usize = read
                .split(|c: char| !c.is_ascii_digit())
                .next()
                .and_then(|n| n.parse().ok())
                .expect("a count");
            assert!((1..500).contains(&read), "{read} rows read\n{analyzed}");
        }
    }
}
