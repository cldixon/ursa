//! Algorithms round 9 in SQL, several paths between two nodes (URSA-184):
//! `k_shortest_paths` and `all_shortest_paths`.
//!
//! Expected values are literals from NetworkX 3.7 on the same rows, the
//! lightest of parallel rows kept: `itertools.islice(
//! nx.shortest_simple_paths(G, s, t, weight=...), k)` for the costs of the k
//! paths, and the paths of `nx.all_shortest_paths(G, s, t, weight=...)`,
//! sorted; `G.reverse()` for `direction => 'in'`, `nx.Graph` for `'both'`.
//! NetworkX leaves the order of equal paths open, so which come first is
//! checked against the documented rule.

use std::path::Path;
use std::sync::{Arc, Mutex};

use datafusion::arrow::util::pretty::pretty_format_batches;
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{registry_of, EdgeTable, GraphDef};
use ursa_engine::{new_session, user_message};

async fn define(ctx: &SessionContext, graph: &str, table: &str, sql: &str) {
    ctx.sql(&format!("CREATE VIEW {table} AS {sql}"))
        .await
        .unwrap();
    registry_of(ctx).put(GraphDef {
        name: graph.into(),
        edges: EdgeTable::new(TableReference::bare(table), "src", "dst"),
        vertices: None,
    });
}

async fn session() -> SessionContext {
    let ctx = new_session();
    let karate = Path::new(env!("CARGO_MANIFEST_DIR")).join("../datasets/karate_edges.csv");
    define(
        &ctx,
        "karate",
        "ties",
        &format!("SELECT * FROM '{}'", karate.display()),
    )
    .await;
    // Hours by route: DEN to ORD twice, the slower row last.
    define(
        &ctx,
        "flights",
        "routes",
        "SELECT * FROM (VALUES ('DEN', 'ORD', 2.5), ('DEN', 'JFK', 3.5), ('DEN', 'LHR', 9.0), \
         ('ORD', 'LIS', 8.0), ('ORD', 'JFK', 2.0), ('JFK', 'LIS', 7.0), ('LHR', 'LIS', 2.5), \
         ('JFK', 'LHR', 7.0), ('ORD', 'LHR', 8.0), ('JFK', 'ORD', 2.5), ('DEN', 'ORD', 3.0), \
         ('LIS', 'OPO', 1.0)) AS t(src, dst, hours)",
    )
    .await;
    // 118 rows over 40 nodes, with cycles, two pairs joined twice, and
    // weights that are quarters, so their sums are exact.
    define(
        &ctx,
        "web",
        "links",
        "SELECT i AS src, (i * k + c) % 40 AS dst, ((i * 5 + k * 3) % 7 + 1) / 4.0 AS w \
         FROM (SELECT value AS i FROM generate_series(0, 39)) \
         CROSS JOIN (VALUES (3, 1), (7, 2), (1, 5)) AS s(k, c) \
         WHERE (i * k + c) % 40 <> i",
    )
    .await;
    ctx
}

async fn table(ctx: &SessionContext, sql: &str) -> String {
    let frame = ctx.sql(sql).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
    let batches = frame
        .collect()
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    pretty_format_batches(&batches).unwrap().to_string()
}

async fn error(ctx: &SessionContext, sql: &str) -> String {
    match ctx.sql(sql).await {
        Ok(frame) => match frame.collect().await {
            Ok(_) => panic!("{sql} should have failed"),
            Err(e) => user_message(&e),
        },
        Err(e) => user_message(&e),
    }
}

/// Every row of a query as strings, numbers in full.
async fn rows(ctx: &SessionContext, sql: &str) -> Vec<Vec<String>> {
    use datafusion::arrow::array::AsArray;
    use datafusion::arrow::datatypes::DataType;
    let batches = ctx.sql(sql).await.unwrap().collect().await.unwrap();
    let mut out = Vec::new();
    for b in batches {
        let columns: Vec<_> = b
            .columns()
            .iter()
            .map(|c| datafusion::arrow::compute::cast(c, &DataType::Utf8).unwrap())
            .collect();
        for i in 0..b.num_rows() {
            out.push(
                columns
                    .iter()
                    .map(|c| c.as_string::<i32>().value(i).to_string())
                    .collect(),
            );
        }
    }
    out
}

/// Each path of a call as its cost and its nodes: `10.5 DEN ORD LIS`. Checks
/// that the rows come ordered by path then step, numbered from 0, that a
/// path's steps join up, and that it repeats no node.
async fn paths(ctx: &SessionContext, call: &str) -> Vec<String> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for row in rows(
        ctx,
        &format!("SELECT path, step, src, dst, cost FROM {call}"),
    )
    .await
    {
        let [path, step, src, dst, cost] = <[String; 5]>::try_from(row).unwrap();
        if step == "0" {
            assert_eq!(path, out.len().to_string(), "{call}");
            out.push((String::new(), vec![src.clone()]));
        }
        let (total, nodes) = out.last_mut().unwrap();
        assert_eq!(step, (nodes.len() - 1).to_string(), "{call}");
        assert_eq!(nodes.last(), Some(&src), "{call}");
        assert!(!nodes.contains(&dst), "{call}: {dst} twice");
        nodes.push(dst);
        *total = cost;
    }
    out.into_iter()
        .map(|(cost, nodes)| format!("{cost} {}", nodes.join(" ")))
        .collect()
}

fn costs(paths: &[String]) -> Vec<f64> {
    let cost = |p: &String| p.split(' ').next().unwrap().parse().unwrap();
    paths.iter().map(cost).collect()
}

fn notices(ctx: &SessionContext) -> Arc<Mutex<Vec<String>>> {
    let said = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&said);
    ursa_engine::notices::set_sink(
        &ctx.state(),
        Some(Arc::new(move |line: &str| {
            sink.lock().unwrap().push(line.to_string())
        })),
    );
    said
}

#[tokio::test]
async fn the_best_ways_from_denver_to_lisbon() {
    let ctx = session().await;
    assert_eq!(
        table(
            &ctx,
            "SELECT * FROM k_shortest_paths(flights, source => 'DEN', target => 'LIS', \
             weight => hours)"
        )
        .await,
        "\
+------+------+-----+-----+------+
| path | step | src | dst | cost |
+------+------+-----+-----+------+
| 0    | 0    | DEN | ORD | 2.5  |
| 0    | 1    | ORD | LIS | 10.5 |
| 1    | 0    | DEN | JFK | 3.5  |
| 1    | 1    | JFK | LIS | 10.5 |
| 2    | 0    | DEN | LHR | 9.0  |
| 2    | 1    | LHR | LIS | 11.5 |
+------+------+-----+-----+------+"
    );
    // Fewer than k: every simple path there is, nx's costs. At 11.5 and
    // 14.0 the fewest edges come first; at 10.5 and 13.0 the order the ids
    // first appear (DEN, ORD, JFK, LHR, LIS).
    let args = "flights, source => 'DEN', target => 'LIS'";
    assert_eq!(
        paths(
            &ctx,
            &format!("k_shortest_paths({args}, weight => hours, k => 50)")
        )
        .await,
        [
            "10.5 DEN ORD LIS",
            "10.5 DEN JFK LIS",
            "11.5 DEN LHR LIS",
            "11.5 DEN ORD JFK LIS",
            "13.0 DEN ORD LHR LIS",
            "13.0 DEN JFK LHR LIS",
            "14.0 DEN JFK ORD LIS",
            "14.0 DEN ORD JFK LHR LIS",
            "16.5 DEN JFK ORD LHR LIS",
        ]
    );
    // The routes as short as the shortest, and what is on all of them.
    assert_eq!(
        paths(
            &ctx,
            &format!("all_shortest_paths({args}, weight => hours)")
        )
        .await,
        ["10.5 DEN ORD LIS", "10.5 DEN JFK LIS"]
    );
    assert_eq!(
        paths(&ctx, &format!("all_shortest_paths({args})")).await,
        ["2.0 DEN ORD LIS", "2.0 DEN JFK LIS", "2.0 DEN LHR LIS"]
    );
    assert_eq!(
        rows(
            &ctx,
            "WITH p AS (SELECT * FROM all_shortest_paths(flights, source => 'DEN', \
             target => 'OPO')) \
             SELECT dst FROM p WHERE dst <> 'OPO' GROUP BY dst \
             HAVING count(*) = (SELECT count(DISTINCT path) FROM p)"
        )
        .await,
        [["LIS"]]
    );
}

#[tokio::test]
async fn karate_matches_networkx() {
    let ctx = session().await;
    let call = |f: &str, s: u32, t: u32, more: &str| {
        format!("{f}(karate, source => {s}, target => {t}, direction => 'both'{more})")
    };
    // 40 paths, of 5 edges then 6; and of 2, 3 and 4.
    let expected = |runs: &[(f64, usize)]| -> Vec<f64> {
        let run = |&(c, n): &(f64, usize)| std::iter::repeat_n(c, n);
        runs.iter().flat_map(run).collect()
    };
    let far = paths(&ctx, &call("k_shortest_paths", 16, 26, ", k => 40")).await;
    assert_eq!(costs(&far), expected(&[(5.0, 8), (6.0, 32)]));
    let near = paths(&ctx, &call("k_shortest_paths", 0, 33, ", k => 40")).await;
    assert_eq!(costs(&near), expected(&[(2.0, 4), (3.0, 14), (4.0, 22)]));

    let all = paths(&ctx, &call("all_shortest_paths", 16, 26, "")).await;
    assert_eq!(
        all,
        [
            "5.0 16 5 0 8 33 26",
            "5.0 16 5 0 13 33 26",
            "5.0 16 5 0 19 33 26",
            "5.0 16 5 0 31 33 26",
            "5.0 16 6 0 8 33 26",
            "5.0 16 6 0 13 33 26",
            "5.0 16 6 0 19 33 26",
            "5.0 16 6 0 31 33 26",
        ]
    );
    // The two agree on the paths they share.
    assert_eq!(all, far[..8]);
    // The same paths from the other end.
    let mut back: Vec<String> = paths(&ctx, &call("all_shortest_paths", 26, 16, ""))
        .await
        .iter()
        .map(|p| {
            let mut nodes: Vec<&str> = p.split(' ').skip(1).collect();
            nodes.reverse();
            format!("5.0 {}", nodes.join(" "))
        })
        .collect();
    let mut all = all;
    back.sort();
    all.sort();
    assert_eq!(back, all);
}

#[tokio::test]
async fn a_weighted_directed_graph_matches_networkx() {
    let ctx = session().await;
    // Per pair and direction: the costs of nx's first 20 simple paths, and
    // nx.all_shortest_paths.
    type Case<'a> = (u32, u32, &'a str, [f64; 20], &'a [&'a str]);
    let cases: [Case; 6] = [
        (
            0,
            39,
            "out",
            [
                3.75, 3.75, 4.0, 4.5, 4.75, 5.25, 5.25, 5.25, 5.25, 5.5, 5.5, 5.75, 5.75, 5.75,
                6.0, 6.0, 6.0, 6.0, 6.0, 6.0,
            ],
            &["3.75 0 2 7 11 39", "3.75 0 2 16 34 39"],
        ),
        (
            0,
            39,
            "in",
            [
                2.5, 2.5, 2.75, 3.25, 3.5, 4.5, 4.5, 4.75, 4.75, 5.25, 5.25, 5.25, 5.25, 5.25,
                5.25, 5.25, 5.5, 5.5, 5.5, 5.5,
            ],
            &["2.5 0 13 4 39", "2.5 0 35 38 39"],
        ),
        (
            3,
            30,
            "out",
            [
                2.0, 2.25, 4.5, 4.5, 4.75, 4.75, 5.0, 5.0, 5.0, 5.25, 5.25, 5.5, 5.5, 5.5, 5.5,
                5.5, 5.5, 5.75, 5.75, 5.75,
            ],
            &["2.0 3 23 30"],
        ),
        (
            5,
            17,
            "in",
            [
                3.5, 3.75, 4.25, 4.5, 4.5, 4.75, 4.75, 4.75, 5.0, 5.25, 5.25, 5.25, 5.25, 5.5, 5.5,
                5.5, 5.75, 5.75, 5.75, 6.0,
            ],
            &["3.5 5 0 13 4 1 17"],
        ),
        (
            2,
            38,
            "out",
            [
                4.0, 4.0, 4.25, 4.25, 4.75, 5.25, 5.25, 5.25, 5.5, 5.5, 5.5, 5.75, 6.0, 6.0, 6.0,
                6.25, 6.25, 6.25, 6.25, 6.5,
            ],
            &["4.0 2 7 11 39 38", "4.0 2 16 34 39 38"],
        ),
        (
            2,
            38,
            "in",
            [
                2.25, 3.0, 3.5, 4.25, 4.25, 4.5, 4.5, 5.0, 5.0, 5.0, 5.25, 5.25, 5.25, 5.25, 5.25,
                5.25, 5.25, 5.5, 5.5, 5.5,
            ],
            &["2.25 2 0 35 38"],
        ),
    ];
    for (s, t, direction, expected, shortest) in cases {
        let args =
            format!("web, source => {s}, target => {t}, weight => w, direction => '{direction}'");
        let best = paths(&ctx, &format!("k_shortest_paths({args}, k => 20)")).await;
        assert_eq!(costs(&best), expected, "{args}");
        let mut distinct = best.clone();
        distinct.sort();
        distinct.dedup();
        assert_eq!(distinct.len(), 20, "{args}: a path twice");
        let mut all = paths(&ctx, &format!("all_shortest_paths({args})")).await;
        assert_eq!(all, best[..shortest.len()], "{args}");
        all.sort();
        let mut shortest = shortest.to_vec();
        shortest.sort();
        assert_eq!(all, shortest, "{args}");
        let one = format!("SELECT max(cost) FROM shortest_path({args})");
        assert_eq!(rows(&ctx, &one).await, [[format!("{:?}", expected[0])]]);
    }
    // Every step is an edge of the graph, at the lightest of its rows.
    assert_eq!(
        rows(
            &ctx,
            "WITH p AS (SELECT *, cost - lag(cost, 1, 0.0) OVER (PARTITION BY path ORDER BY step) \
                          AS w \
                        FROM k_shortest_paths(web, source => 0, target => 39, weight => w, \
                                              k => 200)), \
             e AS (SELECT src, dst, min(w) AS w FROM links GROUP BY src, dst) \
             SELECT count(DISTINCT path), count(*) FILTER (WHERE e.w IS NULL OR e.w <> p.w) \
             FROM p LEFT JOIN e ON e.src = p.src AND e.dst = p.dst"
        )
        .await,
        [["200", "0"]]
    );
}

#[tokio::test]
async fn exclusions_leave_nodes_and_edges_out() {
    let ctx = session().await;
    // nx on G without ORD, and without DEN -> ORD (both rows).
    for (left_out, expected, shortest) in [
        (
            "exclude => 'ORD'",
            &[
                "10.5 DEN JFK LIS",
                "11.5 DEN LHR LIS",
                "13.0 DEN JFK LHR LIS",
            ][..],
            1,
        ),
        (
            "exclude_edges => (SELECT 'DEN', 'ORD')",
            &[
                "10.5 DEN JFK LIS",
                "11.5 DEN LHR LIS",
                "13.0 DEN JFK LHR LIS",
                "14.0 DEN JFK ORD LIS",
                "16.5 DEN JFK ORD LHR LIS",
            ],
            1,
        ),
        ("exclude => 'DEN'", &[], 0),
        ("exclude => ['LIS']", &[], 0),
    ] {
        let args =
            format!("flights, source => 'DEN', target => 'LIS', weight => hours, {left_out}");
        assert_eq!(
            paths(&ctx, &format!("k_shortest_paths({args}, k => 9)")).await,
            expected,
            "{left_out}"
        );
        assert_eq!(
            paths(&ctx, &format!("all_shortest_paths({args})")).await,
            expected[..shortest],
            "{left_out}"
        );
    }
}

#[tokio::test]
async fn no_path_no_rows_and_bad_arguments() {
    let ctx = session().await;
    for f in ["k_shortest_paths", "all_shortest_paths"] {
        for ends in [
            // Nothing leaves OPO.
            "source => 'OPO', target => 'DEN'",
            "source => 'DEN', target => 'DEN'",
            "source => 'DEN', target => (SELECT 'XXX')",
        ] {
            assert!(paths(&ctx, &format!("{f}(flights, {ends})"))
                .await
                .is_empty());
        }
        let bad = |args: &str| format!("SELECT * FROM {f}(flights, source => 'DEN', {args})");
        assert_eq!(
            error(&ctx, &bad("target => 'XXX'")).await,
            format!("{f}(target =>): 'XXX' is not a node of graph 'flights'")
        );
        assert_eq!(
            error(&ctx, &bad("target => 'LIS', weight => hours - 3")).await,
            "weight expression produced a negative value (-0.5); weights must be non-negative"
        );
    }
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM k_shortest_paths(flights, source => 'DEN', target => 'LIS', k => 0)"
        )
        .await,
        "k_shortest_paths(k =>) must be at least 1; got 0"
    );
}

#[tokio::test]
async fn a_result_cut_at_max_paths_says_so() {
    let ctx = session().await;
    let said = notices(&ctx);
    let args = "karate, source => 16, target => 26, direction => 'both'";
    let some = paths(&ctx, &format!("all_shortest_paths({args}, max_paths => 3)")).await;
    assert_eq!(
        some,
        [
            "5.0 16 5 0 8 33 26",
            "5.0 16 5 0 13 33 26",
            "5.0 16 5 0 19 33 26"
        ]
    );
    assert_eq!(
        *said.lock().unwrap(),
        [
            "all_shortest_paths() returned 3 of 8 shortest paths, its limit (max_paths => 3); \
          pass a larger max_paths for more"
        ]
    );
    said.lock().unwrap().clear();
    // All eight, and no notice at a limit that leaves none out.
    let all = paths(&ctx, &format!("all_shortest_paths({args}, max_paths => 8)")).await;
    assert_eq!(all.len(), 8);
    assert!(said.lock().unwrap().is_empty());
}
