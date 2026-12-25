//! A condition in the edge of a searched path, `-[e WHERE e.w > 3]->{1,3}`
//! (URSA-34): every edge of the path must satisfy it.
//!
//! The oracle is the same query, without the condition, over a second graph
//! whose edge table is a view of the edges that satisfy it. The graphs are
//! random, with parallel edges, self-loops, edges to no node and NULLs in the
//! columns the conditions read; the edges come from a file (whose index is
//! cached, compressed or stored) or from memory.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use datafusion::arrow::array::RecordBatch;
use datafusion::arrow::util::pretty::pretty_format_batches;
use datafusion::prelude::SessionContext;
use ursa_engine::database::OpenOptions;
use ursa_engine::graph::{index_builds, index_loads};
use ursa_sql::{execute_with_text, open_session, parse_sql_with_text_for};

async fn run(ctx: &SessionContext, sql: &str) -> datafusion::error::Result<Vec<RecordBatch>> {
    let mut batches = Vec::new();
    for (statement, text) in parse_sql_with_text_for(ctx, sql)? {
        batches = execute_with_text(ctx, statement, &text)
            .await?
            .collect()
            .await?;
    }
    Ok(batches)
}

/// The rows of `sql`, each as its cells joined by `|`.
async fn rows(ctx: &SessionContext, sql: &str) -> Vec<String> {
    let batches = run(ctx, sql)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {}", ursa_engine::user_message(&e)));
    let table = pretty_format_batches(&batches).unwrap().to_string();
    let lines = table.lines().skip(3).filter(|l| !l.starts_with('+'));
    lines
        .map(|l| {
            let cells = l.trim_matches('|').split('|').map(str::trim);
            cells.collect::<Vec<_>>().join("|")
        })
        .collect()
}

async fn err(ctx: &SessionContext, sql: &str) -> String {
    match run(ctx, sql).await {
        Ok(_) => panic!("{sql} should fail"),
        Err(e) => ursa_engine::user_message(&e),
    }
}

/// A generator of numbers below `n`.
fn random(seed: u64) -> impl FnMut(u64) -> u64 {
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    move |n| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 11) % n
    }
}

const NODES: u64 = 12;

/// `nodes.csv` (id) and `edges.csv` (eid, src, dst, w, kind), a random graph;
/// `text` gives its nodes strings as keys.
fn write_graph(dir: &Path, seed: u64, text: bool) {
    let mut next = random(seed);
    let id = |v: u64| match text {
        true => format!("n{v}"),
        false => v.to_string(),
    };
    let mut nodes = String::from("id\n");
    for v in 0..NODES {
        nodes.push_str(&format!("{}\n", id(v)));
    }
    std::fs::write(dir.join("nodes.csv"), nodes).unwrap();
    let mut edges = String::from("eid,src,dst,w,kind\n");
    for eid in 0..34 {
        // Now and then an end that is no node, or NULL.
        let mut end = || match next(40) {
            0 => id(NODES + 5),
            1 => String::new(),
            _ => id(next(NODES)),
        };
        let (src, dst) = (end(), end());
        let w = match next(6) {
            0 => String::new(),
            _ => next(8).to_string(),
        };
        let kind = ["x", "y", "", "xy"][next(4) as usize];
        edges.push_str(&format!("{eid},{src},{dst},{w},{kind}\n"));
    }
    std::fs::write(dir.join("edges.csv"), edges).unwrap();
}

/// The conditions, each true, false and NULL of some edges.
const CONDITIONS: &[&str] = &[
    "e.w > 3",
    "NOT (e.w > 3)",
    "e.kind LIKE '%x%' OR e.w IS NULL",
    "e.w IN (1, 2, 5, 7) AND e.kind <> 'y'",
    "e.w > 100",
];

/// Paths of one searched edge: `[E]` is the edge.
const PATHS: &[&str] = &[
    "p = (a)-[E]->(b)",
    "p = (a)-[E]->{1,3}(b)",
    "p = (a)<-[E]-{2,3}(b)",
    "p = (a)-[E]-{1,2}(b)",
    "p = (a)-[E]->{0,2}(b)",
    "p = (a)-[E]->?(b)",
    "p = ANY SHORTEST (a)-[E]->+(b)",
    "p = ANY SHORTEST (a)-[E]-*(b)",
    "p = ANY SHORTEST (a)-[E]->{3,}(b)",
    "p = ALL SHORTEST (a)-[E]->*(b)",
    "p = SHORTEST 2 (a)<-[E]-+(b)",
    "p = TRAIL (a)-[E]->{1,4}(b)",
    "p = ACYCLIC (a)-[E]-{1,3}(b)",
    "p = SIMPLE (a)-[E]->{2,5}(b)",
];

/// `path` on `graph` with `edge` in its edge, as (its rows sorted, their
/// paths' edges as rows of the edge table, by `eids`).
async fn paths(
    ctx: &SessionContext,
    graph: &str,
    path: &str,
    edge: &str,
    ends: &str,
    eids: Option<&[String]>,
) -> Vec<String> {
    let path = path.replace("[E]", edge);
    let sql = format!(
        "SELECT * FROM GRAPH_TABLE ({graph} MATCH {path} {ends} COLUMNS (a.id AS a, b.id AS b, \
         path_length(p) AS n, vertices(p) AS nodes, edges(p) AS edges))"
    );
    let mut rows = rows(ctx, &sql).await;
    if let Some(eids) = eids {
        for row in &mut rows {
            let at = row.rfind('|').unwrap() + 1;
            let edges = row[at..].trim_matches(['[', ']']);
            let edges: Vec<&str> = edges
                .split(", ")
                .filter(|e| !e.is_empty())
                .map(|e| eids[e.parse::<usize>().unwrap()].as_str())
                .collect();
            *row = format!("{}[{}]", &row[..at], edges.join(", "));
        }
    }
    rows.sort();
    rows
}

/// Compares every path under every condition with the graph of the edges
/// that satisfy it. `nodes` and `edges` are the tables' names.
async fn check(ctx: &SessionContext, nodes: &str, edges: &str, label: &str) {
    let key = "SOURCE KEY (src) REFERENCES n (id) DESTINATION KEY (dst) REFERENCES n (id)";
    run(
        ctx,
        &format!(
            "CREATE OR REPLACE VIEW n AS SELECT * FROM {nodes};
             CREATE OR REPLACE VIEW t AS SELECT * FROM {edges};
             CREATE OR REPLACE PROPERTY GRAPH g VERTEX TABLES (n KEY (id)) EDGE TABLES (t {key});
             CREATE OR REPLACE PROPERTY GRAPH bare
               EDGE TABLES (t SOURCE KEY (src) DESTINATION KEY (dst));"
        ),
    )
    .await
    .unwrap();
    let mut found = 0;
    for (c, condition) in CONDITIONS.iter().enumerate() {
        let kept = condition.replace("e.", "");
        run(
            ctx,
            &format!(
                "CREATE OR REPLACE VIEW k AS SELECT * FROM {edges} WHERE {kept};
                 CREATE OR REPLACE PROPERTY GRAPH h VERTEX TABLES (n KEY (id))
                   EDGE TABLES (k {key});
                 CREATE OR REPLACE PROPERTY GRAPH two VERTEX TABLES (n KEY (id))
                   EDGE TABLES (t {key}, k {key});
                 CREATE OR REPLACE PROPERTY GRAPH bare_h
                   EDGE TABLES (k SOURCE KEY (src) DESTINATION KEY (dst));"
            ),
        )
        .await
        .unwrap();
        let eids = rows(
            ctx,
            &format!("SELECT eid FROM {edges} WHERE {kept} ORDER BY eid"),
        )
        .await;
        let edge = format!("[e WHERE {condition}]");
        let some = rows(ctx, "SELECT id FROM n LIMIT 3").await;
        let literal = |id: &str| match id.starts_with('n') {
            true => format!("'{id}'"),
            false => id.to_string(),
        };
        let bound = format!(
            "WHERE a.id IN ({}, {}) AND b.id = {}",
            literal(&some[0]),
            literal(&some[1]),
            literal(&some[2])
        );
        for (i, path) in PATHS.iter().enumerate() {
            // Every path under every condition, half of them with their
            // ends bound.
            let ends = if (i + c) % 2 == 0 { "" } else { &bound };
            let got = paths(ctx, "g", path, &edge, ends, None).await;
            let want = paths(ctx, "h", path, "[e]", ends, Some(&eids)).await;
            assert_eq!(got, want, "{label}: {path} {ends} WHERE {condition}");
            found += got.len();
            // Without a vertex table, the nodes are the ends of every
            // edge, not of those kept: the same paths of an edge or more.
            let at_least_one = |rows: Vec<String>| -> Vec<String> {
                let edges = |r: &String| !r.ends_with("[]");
                rows.into_iter().filter(edges).collect()
            };
            let got = at_least_one(paths(ctx, "bare", path, &edge, ends, None).await);
            let want = paths(ctx, "bare_h", path, "[e]", ends, Some(&eids)).await;
            assert_eq!(
                got,
                at_least_one(want),
                "{label}, no vertex table: {path} {ends} WHERE {condition}"
            );
        }
        // Among other edges, from a bound node, where the edges before and
        // after are followed on the index too.
        for pattern in [
            "(a)-[:t]->(b)-[E]->{1,2}(c)-[:t]->(d)",
            "(a)-[E]->{1,2}(b)-[:t]->(c)-[E2]-{2}(d)",
            "(a)-[:t]->(b)-[:t]->(c), p = (c)-[E]->(d)",
            "(a)-[:t]->(b), ANY SHORTEST (b)-[E]->+(c), (c)-[:t]->(d)",
        ] {
            let query = |e: &str, f: &str| {
                let pattern = pattern.replace("[E]", e).replace("[E2]", f);
                format!(
                    "SELECT * FROM GRAPH_TABLE (two MATCH {pattern} WHERE a.id IN ({}, {}) \
                     COLUMNS (a.id AS a, b.id AS b, c.id AS c, d.id AS d)) ORDER BY a, b, c, d",
                    literal(&some[0]),
                    literal(&some[1])
                )
            };
            let f = condition.replace("e.", "f.");
            let got = query(
                &format!("[e:t WHERE {condition}]"),
                &format!("[f:t WHERE {f}]"),
            );
            assert_eq!(
                rows(ctx, &got).await,
                rows(ctx, &query("[:k]", "[:k]")).await,
                "{label}: {pattern} WHERE {condition}"
            );
        }
        // Walks that are only counted.
        for (path, by) in [
            ("-[E]->{1,5}", ""),
            ("-[E]-{0,3}", "path_length(p)"),
            ("<-[E]-{2,4}", "a.id"),
            ("-[E]->{1,4}", "b.id"),
        ] {
            let count = |graph: &str, edge: &str| {
                let path = path.replace("[E]", edge);
                let (columns, group) = match by {
                    "" => ("count(*)", String::new()),
                    _ => ("x, count(*)", "GROUP BY x ORDER BY x".to_string()),
                };
                let by = if by.is_empty() { "1" } else { by };
                format!(
                    "SELECT {columns} FROM GRAPH_TABLE ({graph} MATCH p = (a){path}(b) \
                     COLUMNS ({by} AS x)) {group}"
                )
            };
            assert_eq!(
                rows(ctx, &count("g", &edge)).await,
                rows(ctx, &count("h", "[e]")).await,
                "{label}: counting {path} by {by:?} WHERE {condition}"
            );
        }
    }
    assert!(found > 500, "{label}: only {found} paths compared");
}

fn tables(dir: &Path) -> (String, String) {
    let file = |name: &str| format!("'{}'", dir.join(name).display());
    (file("nodes.csv"), file("edges.csv"))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_condition_is_the_graph_of_the_edges_it_keeps() {
    for (seed, text, layout, memory) in [
        (1, false, "plain", false),
        (2, true, "compressed", false),
        // In memory: no index is cached.
        (3, true, "plain", true),
        (4, false, "compressed", true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        write_graph(dir.path(), seed, text);
        let ctx = ursa_engine::new_session();
        run(&ctx, &format!("SET ursa.index_layout = '{layout}'"))
            .await
            .unwrap();
        let (nodes, edges) = tables(dir.path());
        if !memory {
            check(&ctx, &nodes, &edges, &format!("files, {layout}")).await;
            continue;
        }
        run(
            &ctx,
            &format!(
                "CREATE TABLE mn AS SELECT * FROM {nodes}; CREATE TABLE me AS SELECT * FROM {edges}"
            ),
        )
        .await
        .unwrap();
        check(&ctx, "mn", "me", &format!("memory, {layout}")).await;
    }
}

/// The counts the plan makes without listing the walks are those of the list.
#[tokio::test]
async fn counted_walks_are_the_listed_ones() {
    let dir = tempfile::tempdir().unwrap();
    write_graph(dir.path(), 5, false);
    let (nodes, edges) = tables(dir.path());
    let ctx = ursa_engine::new_session();
    define(&ctx, &nodes, &edges).await;
    let count = "SELECT count(*) FROM GRAPH_TABLE (g MATCH (a)-[e WHERE e.w > 2]->{1,6}(b) \
                 COLUMNS (a.id))";
    let plan = rows(&ctx, &format!("EXPLAIN {count}")).await.join("\n");
    assert!(plan.contains("WalkCountExec"), "{plan}");
    assert!(plan.contains("where=e.w > 2"), "{plan}");
    let counted = rows(&ctx, count).await;
    run(&ctx, "SET ursa.match_kernels = false").await.unwrap();
    assert_eq!(rows(&ctx, count).await, counted);
}

async fn define(ctx: &SessionContext, nodes: &str, edges: &str) {
    let sql = format!(
        "CREATE VIEW n AS SELECT * FROM {nodes};
         CREATE VIEW t AS SELECT * FROM {edges};
         CREATE PROPERTY GRAPH g VERTEX TABLES (n KEY (id)) EDGE TABLES (
           t SOURCE KEY (src) REFERENCES n (id) DESTINATION KEY (dst) REFERENCES n (id));"
    );
    run(ctx, &sql).await.unwrap();
}

/// Queries with and without conditions share one index, and none takes
/// another's edges for its own, whichever comes first; a changed file is read
/// again.
#[tokio::test]
async fn conditions_and_the_whole_graph_share_one_index() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("nodes.csv"), "id\n0\n1\n2\n3\n").unwrap();
    let edges_file = dir.path().join("edges.csv");
    std::fs::write(
        &edges_file,
        "src,dst,w\n0,1,1\n1,2,5\n0,2,9\n2,3,1\n2,3,7\n",
    )
    .unwrap();
    let (nodes, edges) = tables(dir.path());
    let ctx = ursa_engine::new_session();
    define(&ctx, &nodes, &edges).await;
    let query = |edge: &str| {
        format!(
            "SELECT * FROM GRAPH_TABLE (g MATCH p = (a WHERE a.id = 0)-[{edge}]->{{1,3}}(b) \
             COLUMNS (vertices(p) AS nodes, edges(p) AS edges)) ORDER BY edges"
        )
    };
    let all = [
        "[0, 1]|[0]",
        "[0, 1, 2]|[0, 1]",
        "[0, 1, 2, 3]|[0, 1, 3]",
        "[0, 1, 2, 3]|[0, 1, 4]",
        "[0, 2]|[2]",
        "[0, 2, 3]|[2, 3]",
        "[0, 2, 3]|[2, 4]",
    ];
    let cases: [(&str, &[&str]); 5] = [
        ("e WHERE e.w > 5", &["[0, 2]|[2]", "[0, 2, 3]|[2, 4]"]),
        ("e", &all),
        (
            "e WHERE e.w < 6",
            &["[0, 1]|[0]", "[0, 1, 2]|[0, 1]", "[0, 1, 2, 3]|[0, 1, 3]"],
        ),
        ("e WHERE e.w > 5", &["[0, 2]|[2]", "[0, 2, 3]|[2, 4]"]),
        // A list that differs only at its end.
        (
            "e WHERE e.w IN (20, 21, 22, 23, 24, 25, 9)",
            &["[0, 2]|[2]"],
        ),
    ];
    for (edge, want) in cases {
        assert_eq!(rows(&ctx, &query(edge)).await, want, "{edge}");
    }
    let last = "e WHERE e.w IN (20, 21, 22, 23, 24, 25, 1)";
    assert_eq!(rows(&ctx, &query(last)).await, ["[0, 1]|[0]"]);
    assert_eq!(index_builds(&ctx), 1);
    // An algorithm and a weight over it are of every edge.
    assert_eq!(rows(&ctx, "SELECT sum(degree) FROM degree(g)").await, ["5"]);
    assert_eq!(
        rows(
            &ctx,
            "SELECT max(cost) FROM shortest_path(g, source => 0, target => 3, weight => w)"
        )
        .await,
        ["7.0"]
    );
    assert_eq!(index_builds(&ctx), 1);

    std::fs::write(&edges_file, "src,dst,w\n0,1,10\n1,2,50\n0,2,1\n2,3,1\n").unwrap();
    assert_eq!(
        rows(&ctx, &query("e WHERE e.w > 5")).await,
        ["[0, 1]|[0]", "[0, 1, 2]|[0, 1]"]
    );
}

fn database(dir: &Path) -> PathBuf {
    dir.join("g.ursa")
}

/// In a database a later process loads the stored index, which is of every
/// edge, and the condition is read over it.
#[tokio::test(flavor = "multi_thread")]
async fn a_stored_index_is_of_every_edge() {
    for (seed, layout) in [(6, "plain"), (7, "compressed")] {
        let dir = tempfile::tempdir().unwrap();
        write_graph(dir.path(), seed, false);
        let (nodes, edges) = tables(dir.path());
        let filtered = "SELECT * FROM GRAPH_TABLE (g MATCH p = ANY SHORTEST \
             (a)-[e WHERE e.w > 2]->+(b) COLUMNS (a.id AS a, b.id AS b, edges(p) AS p)) \
             ORDER BY a, b";
        let whole = filtered.replace(" WHERE e.w > 2", "");
        let mut answers = BTreeSet::new();
        // Built by the condition's own query, then by the whole graph's.
        for (process, first) in [filtered, whole.as_str(), filtered].iter().enumerate() {
            let ctx = open_session(&database(dir.path()), &OpenOptions::default())
                .await
                .unwrap();
            run(&ctx, &format!("SET ursa.index_layout = '{layout}'"))
                .await
                .unwrap();
            if process == 0 {
                define(&ctx, &nodes, &edges).await;
            }
            rows(&ctx, first).await;
            answers.insert((rows(&ctx, filtered).await, rows(&ctx, &whole).await));
            let expected = if process == 0 { (1, 0) } else { (0, 1) };
            assert_eq!((index_builds(&ctx), index_loads(&ctx)), expected);
        }
        assert_eq!(answers.len(), 1);
        let (filtered, whole) = answers.pop_first().unwrap();
        assert!(!filtered.is_empty() && filtered.len() < whole.len());
    }
}

/// People, places and two edge tables, with labels and renamed properties:
/// the condition reads the properties by the names the graph gives them.
async fn town() -> SessionContext {
    let ctx = ursa_engine::new_session();
    run(
        &ctx,
        "CREATE TABLE person AS SELECT * FROM (VALUES (1, 'Ann'), (2, 'Bo'), (3, 'Cy'), (4, 'Di'))
           AS t(id, name);
         CREATE TABLE place AS SELECT * FROM (VALUES (1, 'Oslo'), (2, 'Bergen')) AS t(id, name);
         CREATE TABLE knows AS SELECT * FROM (VALUES
           (1, 2, 2001, 'work'), (2, 3, 2010, 'work'), (3, 4, 2003, NULL), (1, 3, 1999, 'school'))
           AS t(src, dst, year, via);
         CREATE TABLE lives AS SELECT * FROM (VALUES (1, 1, 2000), (4, 2, 2020)) AS t(who, town, since);
         CREATE TABLE road AS SELECT * FROM (VALUES (1, 2, 460)) AS t(a, b, km);
         CREATE PROPERTY GRAPH town
           VERTEX TABLES (person KEY (id), place KEY (id))
           EDGE TABLES (
             knows SOURCE KEY (src) REFERENCES person (id) DESTINATION KEY (dst) REFERENCES person (id)
               PROPERTIES (year AS since, via),
             lives SOURCE KEY (who) REFERENCES person (id) DESTINATION KEY (town) REFERENCES place (id),
             road SOURCE KEY (a) REFERENCES place (id) DESTINATION KEY (b) REFERENCES place (id));",
    )
    .await
    .unwrap();
    ctx
}

#[tokio::test]
async fn several_tables_and_renamed_properties() {
    let ctx = town().await;
    for (pattern, want) in [
        (
            "(a:person)-[k:knows WHERE k.since > 2000]->{1,3}(b:person)",
            vec!["1|2", "1|3", "1|4", "2|3", "2|4", "3|4"],
        ),
        // NULL is not true.
        (
            "(a:person)-[k:knows WHERE k.via <> 'school']->{1,3}(b:person)",
            vec!["1|2", "1|3", "2|3"],
        ),
        // The condition is the searched edge's alone.
        (
            "(a:person)-[k:knows WHERE k.since > 2000]->{1,3}(b:person)-[l:lives WHERE l.since > 2010]->(c:place)",
            vec!["1|4", "2|4", "3|4"],
        ),
        (
            "(a:person)-[k:knows WHERE k IS LABELED knows AND k.since < 2002]->{1,3}(b:person)",
            vec!["1|2", "1|3"],
        ),
        ("(a:person)-[:knows WHERE since > 2005]->{1,3}(b:person)", vec!["2|3"]),
        ("(a:place)-[r:road WHERE r.km < 500]-{1,2}(b:place)", vec!["1|1", "1|2", "2|1", "2|2"]),
        ("(a:person)-[l:lives WHERE l.since > 2010]->{1}(b:place)", vec!["4|2"]),
        // Two conditions, each its own edge's.
        (
            "(a:person)-[k:knows WHERE k.since > 2005]->{1,2}(b:person), \
             (a)<-[j:knows WHERE j.since < 2002]-{1,2}(c:person)",
            vec!["2|3"],
        ),
    ] {
        let sql = format!(
            "SELECT DISTINCT * FROM GRAPH_TABLE (town MATCH {pattern} COLUMNS (a.id AS x, b.id AS y)) \
             ORDER BY x, y"
        );
        assert_eq!(rows(&ctx, &sql).await, want, "{pattern}");
    }
}

#[tokio::test]
async fn refusals_say_what_to_write() {
    let ctx = town().await;
    for (edge, expected) in [
        (
            "k:knows WHERE k.since > PREV(k).since",
            "PREV() is not supported: the condition in edge 'k'",
        ),
        (
            "k:knows WHERE k.since > PREV(k.since)",
            "PREV() is not supported",
        ),
        (
            "k:knows WHERE k.since > a.id",
            "reads 'a', but it can read only the edge's own columns, as k.weight",
        ),
        (
            "k:knows WHERE a.name = 'Ann'",
            "put a condition on a node in the node",
        ),
        ("k:knows WHERE a IS SOURCE OF k", "edge 'k' is quantified"),
        (
            "k:knows WHERE sum(k.since) > 3",
            "cannot aggregate; for a total over a path",
        ),
        (
            "k:knows WHERE k.since IN (SELECT 2001)",
            "cannot hold a subquery yet; filter the edges in a view",
        ),
        (
            "k:knows WHERE EXISTS (SELECT 1)",
            "cannot hold a subquery yet",
        ),
        (
            "k:knows WHERE k.since + 1",
            "must be true or false, as k.weight > 1; 'k.since + 1' is Int64",
        ),
        (
            "k:knows WHERE k.year = 1",
            "edge 'k' has no property 'year'; its properties are dst, since, src, via",
        ),
        (
            "k:knows WHERE z.year = 1",
            "'z' is not a variable of the pattern",
        ),
    ] {
        let sql = format!(
            "SELECT * FROM GRAPH_TABLE (town MATCH (a:person)-[{edge}]->{{1,2}}(b:person) COLUMNS (a.id))"
        );
        let message = err(&ctx, &sql).await;
        assert!(message.contains(expected), "{edge}: {message}");
    }
    // In the pattern's own WHERE the edge stands for several, as before.
    let message = err(
        &ctx,
        "SELECT * FROM GRAPH_TABLE (town MATCH (a:person)-[k:knows]->{1,2}(b:person) \
         WHERE k.since > 2000 COLUMNS (a.id))",
    )
    .await;
    assert!(message.contains("is quantified"), "{message}");
}
