//! `random_walk`'s weights, direction, node2vec bias and restart (URSA-195)
//! in SQL.
//!
//! NetworkX has no random walk, so there is no reference to take literals
//! from. The walks are counted instead, tens of thousands of them for a fixed
//! `random_seed`, and the shares held to the probabilities worked out by hand
//! beside each graph. A share of 20,000 walks has a standard error of at most
//! 0.0036; the tolerance is 0.015. The definitions are those of GDS's
//! `gds.randomWalk` (`returnFactor`, `inOutFactor`), igraph's
//! `random_walk(weights=, mode=)` and node2vec (its p and q).

use std::path::Path;

use datafusion::arrow::array::{Array, AsArray};
use datafusion::arrow::compute::cast;
use datafusion::arrow::datatypes::DataType;
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{registry_of, EdgeTable, GraphDef};
use ursa_engine::{new_session, user_message};

const TOLERANCE: f64 = 0.015;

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
    // S leads to A (two rows, 1 + 2), B (5), C (2) and Z (0); Z leads on, and
    // D's only edge weighs 0.
    define(
        &ctx,
        "roads",
        "road",
        "SELECT * FROM (VALUES ('S', 'A', 1.0), ('S', 'B', 5.0), ('S', 'A', 2.0), \
         ('S', 'C', 2.0), ('S', 'Z', 0.0), ('Z', 'S', 1.0), ('A', 'S', 1.0), ('B', 'S', 1.0), \
         ('D', 'S', 0.0)) AS t(src, dst, weight)",
    )
    .await;
    // T leads to V and N, V back to T, to N and to F; F leads to T. And the
    // same with every edge turned round.
    let edges = "SELECT * FROM (VALUES ('T', 'V', 1.0), ('V', 'F', 4.0), ('V', 'T', 1.0), \
                 ('T', 'N', 1.0), ('V', 'N', 2.0), ('F', 'T', 1.0)) AS t(src, dst, weight)";
    define(&ctx, "bias", "biased", edges).await;
    define(
        &ctx,
        "turned",
        "turned_edges",
        &format!("SELECT dst AS src, src AS dst, weight FROM ({edges})"),
    )
    .await;
    ctx
}

/// Every row of a query, its values as strings joined by spaces.
async fn rows(ctx: &SessionContext, sql: &str) -> Vec<String> {
    let frame = ctx.sql(sql).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
    let batches = frame
        .collect()
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    let mut out = Vec::new();
    for b in batches {
        let columns: Vec<_> = b
            .columns()
            .iter()
            .map(|c| cast(c, &DataType::Utf8).unwrap())
            .collect();
        for i in 0..b.num_rows() {
            let row: Vec<&str> = columns
                .iter()
                .map(|c| {
                    let c = c.as_string::<i32>();
                    if c.is_valid(i) {
                        c.value(i)
                    } else {
                        "NULL"
                    }
                })
                .collect();
            out.push(row.join(" "));
        }
    }
    out
}

async fn number(ctx: &SessionContext, sql: &str) -> f64 {
    rows(ctx, sql).await[0].parse().unwrap()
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

/// `query` returns `node share` rows: the shares expected, no other node.
async fn assert_shares(ctx: &SessionContext, query: &str, expected: &[(&str, f64)]) {
    let got = rows(ctx, query).await;
    assert_eq!(got.len(), expected.len(), "{query}: {got:?}");
    for (row, (node, share)) in got.iter().zip(expected) {
        let (id, x) = row.split_once(' ').unwrap();
        assert_eq!(id, *node, "{query}: {got:?}");
        let x: f64 = x.parse().unwrap();
        assert!((x - share).abs() < TOLERANCE, "{query}: {got:?}");
    }
}

/// The share of walks at each node after one step.
fn first_steps(args: &str) -> String {
    format!(
        "SELECT id, CAST(count(*) AS DOUBLE) / sum(count(*)) OVER () FROM (SELECT id FROM random_walk({args}, \
         steps => 1, walks_per_node => 20000, random_seed => 1) WHERE step = 1) \
         GROUP BY id ORDER BY id"
    )
}

/// Of the walks from T that went to V, the share at each node one step later.
fn after_t_v(graph: &str, args: &str) -> String {
    format!(
        "WITH w AS (SELECT * FROM random_walk({graph}, seeds => ['T'], steps => 2, \
         walks_per_node => 60000, random_seed => 3{args})) \
         SELECT b.id, CAST(count(*) AS DOUBLE) / sum(count(*)) OVER () FROM w AS a \
         JOIN w AS b ON b.walk_id = a.walk_id AND b.step = 2 \
         WHERE a.step = 1 AND a.id = 'V' GROUP BY b.id ORDER BY b.id"
    )
}

#[tokio::test]
async fn steps_are_in_proportion_to_the_weights() {
    let ctx = session().await;
    let roads = |args: &str| first_steps(&format!("roads, seeds => ['S']{args}"));
    // Five rows, two of them to A.
    assert_shares(
        &ctx,
        &roads(""),
        &[("A", 0.4), ("B", 0.2), ("C", 0.2), ("Z", 0.2)],
    )
    .await;
    // 3, 5, 2 and 0 of 10.
    let weighted = [("A", 0.3), ("B", 0.5), ("C", 0.2)];
    assert_shares(&ctx, &roads(", weight => weight"), &weighted).await;
    // An expression, as elsewhere: 1 + 4, 25 and 4 of 34.
    assert_shares(
        &ctx,
        &roads(", weight => weight * weight"),
        &[("A", 5.0 / 34.0), ("B", 25.0 / 34.0), ("C", 4.0 / 34.0)],
    )
    .await;
    // A node whose edges all weigh 0 is a dead end.
    assert_eq!(
        rows(
            &ctx,
            "SELECT * FROM random_walk(roads, seeds => ['D'], steps => 3, weight => weight)"
        )
        .await,
        ["0 0 D D"]
    );
    // Left out by exclude and exclude_edges: every row between the pair.
    assert_shares(
        &ctx,
        &roads(", weight => weight, exclude => ['B']"),
        &[("A", 0.6), ("C", 0.4)],
    )
    .await;
    assert_shares(
        &ctx,
        &roads(", weight => weight, exclude_edges => (SELECT 'S', 'A')"),
        &[("B", 5.0 / 7.0), ("C", 2.0 / 7.0)],
    )
    .await;
}

#[tokio::test]
async fn direction_says_which_edges_a_walk_follows() {
    let ctx = session().await;
    let steps = |direction: &str| {
        format!(
            "WITH w AS (SELECT * FROM random_walk(karate, seeds => (SELECT * FROM \
             generate_series(0, 33)), steps => 12, walks_per_node => 400, random_seed => 2, \
             direction => '{direction}')), \
             steps AS (SELECT a.id AS f, b.id AS t FROM w AS a JOIN w AS b \
             ON b.walk_id = a.walk_id AND b.step = a.step + 1)"
        )
    };
    // How many different edges are walked, and how many of them run with an
    // edge of the table and how many against one. Karate's 78 rows are 78
    // pairs, each stored once.
    let query = |direction: &str| {
        format!(
            "{}, walked AS (SELECT DISTINCT f, t FROM steps) \
             SELECT (SELECT count(*) FROM walked) AS n, \
             (SELECT count(*) FROM walked JOIN ties ON f = src AND t = dst) AS along, \
             (SELECT count(*) FROM walked JOIN ties ON t = src AND f = dst) AS against",
            steps(direction)
        )
    };
    assert_eq!(rows(&ctx, &query("out")).await, ["78 78 0"]);
    assert_eq!(rows(&ctx, &query("in")).await, ["78 0 78"]);
    assert_eq!(rows(&ctx, &query("both")).await, ["156 78 78"]);
    // Both ways every node has an edge, so no walk stops early.
    let all = "SELECT count(*) FROM random_walk(karate, seeds => (SELECT * FROM \
               generate_series(0, 33)), steps => 12, direction => 'both')";
    assert_eq!(number(&ctx, all).await, 34.0 * 13.0);
    // Along in-edges, S is reached from A, B, Z and D, one row each; D's
    // weighs 0. Along both, the rows out of S (10) and into it (3) add up.
    let roads = |args: &str| first_steps(&format!("roads, seeds => ['S']{args}"));
    let third = 1.0 / 3.0;
    assert_shares(
        &ctx,
        &roads(", direction => 'in', weight => weight"),
        &[("A", third), ("B", third), ("Z", third)],
    )
    .await;
    assert_shares(
        &ctx,
        &roads(", direction => 'both', weight => weight"),
        &[
            ("A", 4.0 / 13.0),
            ("B", 6.0 / 13.0),
            ("C", 2.0 / 13.0),
            ("Z", 1.0 / 13.0),
        ],
    )
    .await;
}

#[tokio::test]
async fn the_second_order_bias_is_node2vecs() {
    let ctx = session().await;
    // From V, having come from T: back to T weighs 1/p, N (T -> N) 1 and F
    // (no T -> F) 1/q, times the weights 1, 2 and 4.
    for (p, q) in [(1.0, 1.0), (1.0, 4.0), (1.0, 0.25), (4.0, 1.0), (0.25, 2.0)] {
        for (weight, [t, n, f]) in [
            ("", [1.0, 1.0, 1.0]),
            (", weight => weight", [1.0, 2.0, 4.0]),
        ] {
            let [t, n, f] = [t / p, n, f / q];
            let total = t + n + f;
            let expected = [("F", f / total), ("N", n / total), ("T", t / total)];
            let args = format!("{weight}, return_factor => {p}, in_out_factor => {q}");
            assert_shares(&ctx, &after_t_v("bias", &args), &expected).await;
            // Read against the edges, the graph turned round is the same.
            let args = format!("{args}, direction => 'in'");
            assert_shares(&ctx, &after_t_v("turned", &args), &expected).await;
        }
    }
    // Read both ways, F -> T makes F a neighbour of T, so nothing is far:
    // in_out_factor does nothing. V has the rows T -> V and V -> T to T.
    assert_shares(
        &ctx,
        &after_t_v("bias", ", direction => 'both', in_out_factor => 100"),
        &[("F", 0.25), ("N", 0.25), ("T", 0.5)],
    )
    .await;
    // Without T -> N, N is no neighbour of T, as F is not.
    assert_shares(
        &ctx,
        &after_t_v(
            "bias",
            ", in_out_factor => 4, exclude_edges => (SELECT 'T', 'N')",
        ),
        &[("F", 1.0 / 6.0), ("N", 1.0 / 6.0), ("T", 4.0 / 6.0)],
    )
    .await;
}

#[tokio::test]
async fn return_factor_decides_how_often_a_walk_turns_back() {
    let ctx = session().await;
    // The share of steps that go back to the node before last, from nodes
    // with somewhere else to go (member 11, whose only tie is with 0, is left
    // out).
    let back = |factor: &str| {
        format!(
            "WITH w AS (SELECT * FROM random_walk(karate, seeds => (SELECT * FROM \
             generate_series(0, 33)), exclude => [11], steps => 20, walks_per_node => 20, \
             random_seed => 4, direction => 'both', return_factor => {factor})) \
             SELECT avg(CASE WHEN a.id = c.id THEN 1.0 ELSE 0.0 END) FROM w AS a JOIN w AS c \
             ON c.walk_id = a.walk_id AND c.step = a.step + 2"
        )
    };
    let rare = number(&ctx, &back("1e6")).await;
    let plain = number(&ctx, &back("1")).await;
    let common = number(&ctx, &back("1e-6")).await;
    assert!(rare < 0.001, "{rare}");
    assert!((0.1..0.4).contains(&plain), "{plain}");
    assert!(common > 0.999, "{common}");
}

#[tokio::test]
async fn a_restart_is_a_step_to_the_seed() {
    let ctx = session().await;
    // Around a ring of 1,000 nodes a walk of 50 steps comes back to its seed
    // only by a restart.
    define(
        &ctx,
        "ring",
        "ring_edges",
        "SELECT i AS src, (i + 1) % 1000 AS dst FROM generate_series(0, 999) AS t(i)",
    )
    .await;
    let walk = "random_walk(ring, seeds => [7, 500], steps => 50, walks_per_node => 400, \
                random_seed => 9, restart => 0.15)";
    // Restarts count as steps: no walk is shorter or longer for them.
    assert_eq!(
        rows(
            &ctx,
            &format!("SELECT count(*), count(DISTINCT walk_id), max(step) FROM {walk}")
        )
        .await,
        ["40800 800 50"]
    );
    let share = number(
        &ctx,
        &format!(
            "SELECT avg(CASE WHEN id = CASE WHEN walk_id < 400 THEN 7 ELSE 500 END \
             THEN 1.0 ELSE 0.0 END) FROM {walk} WHERE step > 0"
        ),
    )
    .await;
    assert!((share - 0.15).abs() < TOLERANCE, "{share}");
    // Every other step is along an edge.
    assert_eq!(
        rows(
            &ctx,
            &format!(
                "WITH w AS (SELECT * FROM {walk}) SELECT count(*) FROM w AS a JOIN w AS b \
                 ON b.walk_id = a.walk_id AND b.step = a.step + 1 \
                 WHERE b.id <> (a.id + 1) % 1000 AND b.id NOT IN (7, 500)"
            )
        )
        .await,
        ["0"]
    );
    // C has no way out: the walk stops there, unless the step restarts.
    let stay = "SELECT avg(CASE WHEN n > 1 THEN 1.0 ELSE 0.0 END) FROM (SELECT count(*) AS n \
                FROM random_walk(roads, seeds => ['C'], steps => 1, walks_per_node => 20000, \
                restart => 0.3) GROUP BY walk_id)";
    let share = number(&ctx, stay).await;
    assert!((share - 0.3).abs() < TOLERANCE, "{share}");
    // No memory across a restart: the step after one is a first step, so a
    // walk at T goes to V or N alike, whatever it did before.
    assert_shares(
        &ctx,
        "WITH w AS (SELECT * FROM random_walk(bias, seeds => ['T'], steps => 2, \
         walks_per_node => 60000, random_seed => 3, restart => 0.5, in_out_factor => 1e6, \
         return_factor => 1e6)) \
         SELECT b.id, CAST(count(*) AS DOUBLE) / sum(count(*)) OVER () FROM w AS a \
         JOIN w AS b ON b.walk_id = a.walk_id AND b.step = 2 \
         WHERE a.step = 1 AND a.id = 'T' GROUP BY b.id ORDER BY b.id",
        &[("N", 0.25), ("T", 0.5), ("V", 0.25)],
    )
    .await;
}

#[tokio::test]
async fn defaults_are_the_walks_there_were() {
    let ctx = session().await;
    let walk = |args: &str| {
        format!(
            "SELECT * FROM random_walk(karate, seeds => [0, 1], steps => 4, \
             walks_per_node => 2, random_seed => 7{args})"
        )
    };
    // The literals of tests/traversals.rs, from before the options, with the start that came after.
    let before = [
        "0 0 0 0", "0 1 13 0", "0 2 33 0", "1 0 0 0", "1 1 1 0", "1 2 17 0", "2 0 1 1", "2 1 7 1",
        "3 0 1 1", "3 1 3 1",
    ];
    let given = walk(
        ", weight => NULL, direction => 'out', return_factor => 1, in_out_factor => 1.0, \
         restart => 0",
    );
    for sql in [walk(""), given] {
        assert_eq!(rows(&ctx, &sql).await[..10], before);
    }
}

#[tokio::test]
async fn walks_repeat_for_a_seed() {
    let ctx = session().await;
    let walk = |seed: u32| {
        format!(
            "SELECT * FROM random_walk(roads, seeds => ['S', 'A'], steps => 30, \
             walks_per_node => 300, weight => weight + 1, direction => 'both', \
             return_factor => 0.5, in_out_factor => 2, restart => 0.1, random_seed => {seed})"
        )
    };
    let first = rows(&ctx, &walk(1)).await;
    assert_eq!(first.len(), 600 * 31);
    assert_ne!(rows(&ctx, &walk(2)).await, first);
    ctx.sql("SET datafusion.execution.target_partitions = 1")
        .await
        .unwrap();
    assert_eq!(rows(&ctx, &walk(1)).await, first);
}

#[tokio::test]
async fn bad_options_are_explained() {
    let ctx = session().await;
    for (args, message) in [
        (
            "restart => 1",
            "random_walk(restart =>) must be at least 0 and below 1; got 1",
        ),
        (
            "restart => -0.1",
            "random_walk(restart =>) must be at least 0 and below 1; got -0.1",
        ),
        (
            "return_factor => 0",
            "random_walk(return_factor =>) must be above 0; got 0",
        ),
        (
            "in_out_factor => -2",
            "random_walk(in_out_factor =>) must be above 0; got -2",
        ),
        (
            "direction => 'undirected'",
            "random_walk(direction => 'undirected') is not supported; use 'both', which reads \
             every edge both ways (the undirected view)",
        ),
        (
            "weight => -weight",
            "weight expression produced a negative value (-1); weights must be non-negative",
        ),
        (
            "weight => weight / 0.0",
            "random_walk(): weight expression produced NaN or an infinity; weights must be \
             finite numbers",
        ),
    ] {
        let sql = format!("SELECT * FROM random_walk(roads, seeds => ['S'], steps => 2, {args})");
        assert_eq!(error(&ctx, &sql).await, message, "{args}");
    }
    // node2vec's and GDS's names point to Ursa's.
    for (theirs, ours) in [
        ("p", "return_factor"),
        ("q", "in_out_factor"),
        ("returnFactor", "return_factor"),
        ("inOutFactor", "in_out_factor"),
        ("restart_probability", "restart"),
    ] {
        let sql = format!(
            "SELECT * FROM random_walk(roads, seeds => ['S'], steps => 2, {theirs} => 0.5)"
        );
        let got = error(&ctx, &sql).await;
        assert!(got.contains(&format!("did you mean '{ours}'?")), "{got}");
    }
}
