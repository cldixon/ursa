//! Triangles matched, and walks counted, on the graph index (URSA-80). Every
//! result here is checked against the same query with `ursa.match_kernels`
//! off, which plans joins and lists the walks: on random graphs with
//! self-loops, parallel edges, null and dangling ends, integer and string
//! ids, with and without a vertex table, and with no matches.

use datafusion::arrow::array::RecordBatch;
use datafusion::arrow::datatypes::SchemaRef;
use datafusion::arrow::util::pretty::pretty_format_batches;
use datafusion::prelude::SessionContext;

async fn run(ctx: &SessionContext, sql: &str) -> Result<Vec<RecordBatch>, String> {
    let error = |e| ursa_engine::user_message(&e);
    let mut batches = Vec::new();
    for statement in ursa_sql::parse_sql_for(ctx, sql).map_err(error)? {
        let result = ursa_sql::execute(ctx, statement).await.map_err(error)?;
        batches = result.collect().await.map_err(error)?;
    }
    Ok(batches)
}

/// The rows `sql` returns, as a table, its rows sorted, and their schema.
async fn rows(ctx: &SessionContext, sql: &str) -> (Vec<String>, Option<SchemaRef>) {
    let batches = run(ctx, sql).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
    let schema = batches.first().map(|b| b.schema());
    let filled: Vec<_> = batches.into_iter().filter(|b| b.num_rows() > 0).collect();
    let table = pretty_format_batches(&filled).unwrap().to_string();
    let mut lines: Vec<String> = table.lines().map(str::to_string).collect();
    lines.sort();
    (lines, schema)
}

async fn explain(ctx: &SessionContext, sql: &str) -> String {
    let batches = run(ctx, &format!("EXPLAIN {sql}")).await.unwrap();
    pretty_format_batches(&batches).unwrap().to_string()
}

async fn kernels(ctx: &SessionContext, on: bool) {
    run(ctx, &format!("SET ursa.match_kernels = {on}"))
        .await
        .unwrap();
}

/// `sql` gives the same rows with the kernels and without, and is planned
/// with `operator` (`None`: with neither). Returns the rows.
async fn same(ctx: &SessionContext, sql: &str, operator: Option<&str>) -> Vec<String> {
    kernels(ctx, false).await;
    let plan = explain(ctx, sql).await;
    assert!(
        !plan.contains("TriangleExec") && !plan.contains("WalkCountExec"),
        "{sql}\n{plan}"
    );
    let (without, without_schema) = rows(ctx, sql).await;
    kernels(ctx, true).await;
    let plan = explain(ctx, sql).await;
    for name in ["TriangleExec", "WalkCountExec"] {
        assert_eq!(plan.contains(name), operator == Some(name), "{sql}\n{plan}");
    }
    let (with, with_schema) = rows(ctx, sql).await;
    assert_eq!(with, without, "{sql}");
    // The names, types and metadata; a key read from the index is known not
    // to be null.
    let fields = |schema: Option<SchemaRef>| {
        schema.map(|s| {
            let fields = s.fields().iter();
            let fields: Vec<_> = fields
                .map(|f| {
                    (
                        f.name().clone(),
                        f.data_type().clone(),
                        f.metadata().clone(),
                    )
                })
                .collect();
            (fields, s.metadata().clone())
        })
    };
    if with_schema.is_some() && without_schema.is_some() {
        assert_eq!(fields(with_schema), fields(without_schema), "{sql}");
    }
    with
}

/// `edges` random edges among the nodes 0 to `nodes - 1`, half their ends
/// among the first few; every node from 0 to `nodes + 1` is a person.
/// `gv` has the vertex table, `ge` the edges alone; `gvs` and `ges` are the
/// same with string ids.
async fn session(nodes: u32, edges: u32, seed: u64) -> SessionContext {
    let ctx = ursa_engine::new_session();
    let mut x = seed;
    let mut next = move || {
        x = x
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (x >> 33) as u32
    };
    let mut end = move || match next() % 2 {
        0 => next() % nodes.min(4),
        _ => next() % nodes,
    };
    let mut values = vec![
        // No edge of the vertex table's graph: a null end, and no person.
        "(1, NULL)".to_string(),
        "(NULL, 0)".to_string(),
        "(0, 99)".to_string(),
        "(99, 0)".to_string(),
    ];
    values.extend((0..edges).map(|_| format!("({}, {})", end(), end())));
    run(
        &ctx,
        &format!(
            "CREATE TABLE knows AS SELECT CAST(s AS BIGINT) AS src, CAST(d AS BIGINT) AS dst
               FROM (VALUES {}) t(s, d);
             CREATE TABLE person AS SELECT value AS id, value % 3 AS team
               FROM generate_series(0, {});
             CREATE TABLE knows_s AS
               SELECT 'n' || CAST(src AS VARCHAR) AS src, 'n' || CAST(dst AS VARCHAR) AS dst
               FROM knows;
             CREATE TABLE person_s AS
               SELECT 'n' || CAST(id AS VARCHAR) AS id, team FROM person;
             CREATE PROPERTY GRAPH gv VERTEX TABLES (person KEY (id))
               EDGE TABLES (knows SOURCE KEY (src) REFERENCES person (id)
                                  DESTINATION KEY (dst) REFERENCES person (id));
             CREATE PROPERTY GRAPH ge
               EDGE TABLES (knows SOURCE KEY (src) DESTINATION KEY (dst));
             CREATE PROPERTY GRAPH gvs VERTEX TABLES (person_s KEY (id))
               EDGE TABLES (knows_s SOURCE KEY (src) REFERENCES person_s (id)
                                    DESTINATION KEY (dst) REFERENCES person_s (id));
             CREATE PROPERTY GRAPH ges
               EDGE TABLES (knows_s SOURCE KEY (src) DESTINATION KEY (dst));",
            values.join(", "),
            nodes + 1
        ),
    )
    .await
    .unwrap();
    ctx
}

/// Whether to check case `i` of a grid of them: one in `every`, or each with
/// `URSA_ALL_CASES` set (a quarter of an hour in a debug build).
fn picked(i: &mut usize, every: usize) -> bool {
    *i += 1;
    (*i).is_multiple_of(every) || std::env::var_os("URSA_ALL_CASES").is_some()
}

const GRAPHS: [&str; 4] = ["gv", "ge", "gvs", "ges"];
const TRIANGLE: Option<&str> = Some("TriangleExec");
const WALKS: Option<&str> = Some("WalkCountExec");

#[tokio::test]
async fn triangles_are_the_joins() {
    let mut case = 0;
    for (nodes, edges, seed) in [(1, 0, 1), (2, 5, 1), (7, 25, 2), (25, 60, 3), (12, 70, 4)] {
        let ctx = session(nodes, edges, seed).await;
        for graph in GRAPHS {
            for pattern in [
                "(a)-[]->(b)-[]->(c)-[]->(a)",
                "(a)-[]-(b)-[]-(c)-[]-(a)",
                "(a)<-[]-(b)<-[]-(c)<-[]-(a)",
                "(a)-[]->(b)-[]->(c)<-[]-(a)",
                "(a)-[]->(b)-[]->(c), (a)-[]->(c)",
                "(c)<-[e]-(b), (a)-[f]->(c), (b)-[g]-(a)",
                "(a)-[]->(b), (b)-[]->(c), (c)-[]-(a)",
            ] {
                let m = |rest: &str| format!("GRAPH_TABLE ({graph} MATCH {pattern} {rest})");
                let ids = "COLUMNS (a.id AS a, b.id AS b, c.id AS c)";
                for sql in [
                    format!("SELECT count(*) AS n FROM {}", m(ids)),
                    format!("SELECT * FROM {}", m(ids)),
                    format!("SELECT b, count(*) AS n FROM {} GROUP BY b", m(ids)),
                    format!(
                        "SELECT count(*) AS n, count(*) + 1 AS m FROM {}",
                        m("COLUMNS (1 AS one)")
                    ),
                    format!(
                        "SELECT count(*) AS n FROM {}",
                        m(&format!("WHERE a.id < b.id AND b.id < c.id {ids}"))
                    ),
                    format!("SELECT * FROM {} WHERE a = b", m(ids)),
                ] {
                    if picked(&mut case, 5) {
                        same(&ctx, &sql, TRIANGLE).await;
                    }
                }
            }
        }
        // Another property of a node, joined by its key.
        for graph in ["gv", "gvs"] {
            let m = format!("GRAPH_TABLE ({graph} MATCH (a)-[]->(b)-[]->(c)-[]->(a)");
            for sql in [
                format!("SELECT * FROM {m} COLUMNS (a.team AS t, b.id AS b))"),
                format!("SELECT t, count(*) AS n FROM {m} COLUMNS (a.team AS t)) GROUP BY t"),
                format!("SELECT count(*) AS n FROM {m} WHERE a.team <> b.team COLUMNS (c.id))"),
            ] {
                same(&ctx, &sql, TRIANGLE).await;
            }
        }
    }
}

#[tokio::test]
async fn triangles_with_known_counts() {
    let ctx = ursa_engine::new_session();
    run(
        &ctx,
        "CREATE TABLE t AS SELECT * FROM (VALUES (1, 2), (2, 3), (3, 1), (3, 1), (4, 4), (4, 1),
           (1, 4)) t(s, d);
         CREATE PROPERTY GRAPH g EDGE TABLES (t SOURCE KEY (s) DESTINATION KEY (d))",
    )
    .await
    .unwrap();
    // 1 -> 2 -> 3 => 1 is two cycles, each from three nodes; the self-loop is
    // one, and with 4 -> 1 -> 4 three more.
    let sql = "SELECT count(*) AS n FROM GRAPH_TABLE (g MATCH (a)-[]->(b)-[]->(c)-[]->(a)
               COLUMNS (a.id))";
    let n = same(&ctx, sql, TRIANGLE).await;
    assert!(n.contains(&"| 10 |".to_string()), "{n:?}");
}

#[tokio::test]
async fn other_patterns_are_still_joined() {
    let ctx = session(8, 30, 5).await;
    for (pattern, rest) in [
        ("(a)-[]->(b)-[]->(c)-[]->(d)-[]->(a)", ""),
        ("(a)-[]->(b)-[]->(c)-[]->(a), (a)-[]->(d)", ""),
        ("(a)-[]->(b)-[]->(c)", ""),
        ("(a)-[]->(b)-[]->(a), (a)-[]->(b)", ""),
        ("(a)-[]->(a), (a)-[]->(b), (b)-[]->(c)", ""),
        ("(a)-[e]->(b)-[]->(c)-[]->(a)", "WHERE e.src < 3"),
        ("(a)-[]->(b)-[]->(c)-[]->(a)", "WHERE a.id = 1"),
        ("(a)-[]->(b)-[]->(c)-[]->(a)", "WHERE b.id > 2"),
        ("(a WHERE a.team = 1)-[]->(b)-[]->(c)-[]->(a)", ""),
    ] {
        let sql = format!(
            "SELECT count(*) AS n FROM GRAPH_TABLE (gv MATCH {pattern} {rest} COLUMNS (a.id))"
        );
        same(&ctx, &sql, None).await;
    }
}

#[tokio::test]
async fn parallel_edges_past_a_batch_are_listed_in_full() {
    let ctx = ursa_engine::new_session();
    run(
        &ctx,
        "CREATE TABLE t AS SELECT value % 3 AS s, (value + 1) % 3 AS d
           FROM generate_series(0, 89);
         CREATE PROPERTY GRAPH g EDGE TABLES (t SOURCE KEY (s) DESTINATION KEY (d))",
    )
    .await
    .unwrap();
    let m = "GRAPH_TABLE (g MATCH (a)-[]->(b)-[]->(c)-[]->(a) COLUMNS (a.id AS a, c.id AS c))";
    let sql = format!("SELECT a, c, count(*) AS n FROM {m} GROUP BY a, c");
    let rows = same(&ctx, &sql, TRIANGLE).await;
    assert!(rows.contains(&"| 0 | 2 | 27000 |".to_string()), "{rows:?}");
    let some = run(&ctx, &format!("SELECT * FROM {m} LIMIT 10000"))
        .await
        .unwrap();
    assert_eq!(some.iter().map(|b| b.num_rows()).sum::<usize>(), 10_000);
}

#[tokio::test]
async fn walks_are_the_ones_listed() {
    let mut case = 0;
    for (nodes, edges, seed) in [(1, 0, 1), (2, 3, 1), (9, 14, 2), (25, 40, 3)] {
        let ctx = session(nodes, edges, seed).await;
        for graph in GRAPHS {
            let id = |n: u32| match graph.ends_with('s') {
                true => format!("'n{n}'"),
                false => n.to_string(),
            };
            for edge in ["-[]->", "<-[]-", "-[]-"] {
                for range in ["{1,3}", "{0,2}", "{2}", "{0,0}", "{3,4}"] {
                    for on in [
                        String::new(),
                        format!("WHERE a.id = {}", id(0)),
                        format!("WHERE a.id IN ({}, {}, {})", id(1), id(99), id(1000)),
                        format!("WHERE b.id = {}", id(0)),
                        format!("WHERE a.id > {} AND b.id IN ({}, {})", id(0), id(1), id(26)),
                        format!("WHERE b.id > {} AND path_length(p) <> 2", id(0)),
                    ] {
                        let m = format!(
                            "GRAPH_TABLE ({graph} MATCH p = (a){edge}{range}(b) {on}
                             COLUMNS (a.id AS a, b.id AS b, path_length(p) AS len))"
                        );
                        for by in ["", "len", "b", "a", "len, b", "a, len"] {
                            let sql = match by {
                                "" => format!("SELECT count(*) AS n FROM {m}"),
                                by => format!("SELECT {by}, count(*) AS n FROM {m} GROUP BY {by}"),
                            };
                            // A filter on the last node that is no search
                            // target counts by it too, so not by the first.
                            let both = on.contains("b.id >") && by.contains('a');
                            if picked(&mut case, 23) {
                                same(&ctx, &sql, if both { None } else { WALKS }).await;
                            }
                        }
                    }
                }
            }
        }
    }
}

#[tokio::test]
async fn other_counts_of_paths_are_still_listed() {
    let ctx = session(8, 14, 6).await;
    for (path, by) in [
        ("p = TRAIL (a)-[]->{1,3}(b)", "len"),
        ("p = ACYCLIC (a)-[]->{1,3}(b)", "len"),
        ("p = SIMPLE (a)-[]->{1,3}(b)", "len"),
        ("p = ANY SHORTEST (a)-[]->{1,3}(b)", "len"),
        ("p = ALL SHORTEST (a)-[]->*(b)", "len"),
        ("p = (a)-[]->{1,3}(b)", "a, b"),
        ("p = (a)-[]->{1,3}(b)", "team"),
        ("p = (a)-[]->(b)", "len"),
    ] {
        let sql = format!(
            "SELECT {by}, count(*) AS n FROM GRAPH_TABLE (gv MATCH {path}
             COLUMNS (a.id AS a, b.id AS b, {} AS team, path_length(p) AS len)) GROUP BY {by}",
            if by == "team" { "b.team" } else { "1" }
        );
        same(&ctx, &sql, None).await;
    }
    // More than a count of walks; and keys that are expressions of its rows.
    let m = "GRAPH_TABLE (gv MATCH p = (a)-[]->{1,3}(b)
             COLUMNS (b.id % 2 AS odd, path_length(p) AS len, 7 AS seven))";
    for (sql, operator) in [
        (
            format!("SELECT count(*) AS n, max(len) AS m FROM {m}"),
            None,
        ),
        (format!("SELECT count(DISTINCT len) AS n FROM {m}"), None),
        (
            format!("SELECT odd, count(*) AS n FROM {m} GROUP BY odd"),
            WALKS,
        ),
        (
            format!("SELECT seven, count(*) AS n FROM {m} WHERE len > 5 GROUP BY seven"),
            WALKS,
        ),
        (
            format!("SELECT len, count(*) AS n FROM {m} GROUP BY len HAVING count(*) > 40"),
            WALKS,
        ),
    ] {
        same(&ctx, &sql, operator).await;
    }
}

#[tokio::test]
async fn counts_past_max_paths_are_exact_and_past_a_bigint_refused() {
    let ctx = ursa_engine::new_session();
    // Two self-loops on 0: 2^k walks of k edges. 1 -> 2 is out of reach.
    run(
        &ctx,
        "CREATE TABLE t AS SELECT * FROM (VALUES (0, 0), (0, 0), (1, 2)) t(s, d);
         CREATE PROPERTY GRAPH g EDGE TABLES (t SOURCE KEY (s) DESTINATION KEY (d));
         SET ursa.max_paths = 100",
    )
    .await
    .unwrap();
    let count = |range: &str, start: u32, by: &str| {
        format!(
            "SELECT count(*) AS n FROM GRAPH_TABLE (g MATCH p = (a)-[]->{range}(b)
             WHERE a.id = {start} COLUMNS (a.id AS a, b.id AS b, path_length(p) AS len)) {by}"
        )
    };
    let n = |i: i64| format!("| {i} |");
    for by in ["", "GROUP BY a", "GROUP BY b", "GROUP BY len"] {
        let (got, _) = rows(&ctx, &count("{62}", 0, by)).await;
        assert!(got.contains(&n(1 << 62)), "{by}: {got:?}");
        for range in ["{63}", "{64}", "{70,200}"] {
            let error = run(&ctx, &count(range, 0, by)).await.unwrap_err();
            assert!(
                error.contains("more walks than a count can hold (9223372036854775807)"),
                "{by}: {error}"
            );
        }
        let (got, _) = rows(&ctx, &count("{1,200}", 1, by)).await;
        assert!(got.contains(&n(1)), "{by}: {got:?}");
    }
    // Each length's count fits, and the sum of them does not.
    let (got, _) = rows(&ctx, &count("{61,62}", 0, "GROUP BY len")).await;
    assert!(got.contains(&n(1 << 61)) && got.contains(&n(1 << 62)));
    let error = run(&ctx, &count("{1,63}", 0, "")).await.unwrap_err();
    assert!(error.contains("lower the upper bound"), "{error}");
    // Listing them is still limited.
    kernels(&ctx, false).await;
    let error = run(&ctx, &count("{62}", 0, "")).await.unwrap_err();
    assert!(error.contains("ursa.max_paths"), "{error}");
}

#[tokio::test]
async fn string_ids_as_views_count_the_same() {
    let ctx = session(9, 14, 2).await;
    run(&ctx, "SET ursa.id_output = 'view'").await.unwrap();
    for on in ["", "WHERE a.id = 'n0'", "WHERE a.id = 'n0' AND b.id = 'n1'"] {
        for by in ["a", "b", "len"] {
            let sql = format!(
                "SELECT {by}, count(*) AS n FROM GRAPH_TABLE (ges MATCH p = (a)-[]->{{0,3}}(b) {on}
                 COLUMNS (a.id AS a, b.id AS b, path_length(p) AS len)) GROUP BY {by}"
            );
            same(&ctx, &sql, WALKS).await;
        }
    }
}
