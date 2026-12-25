//! Algorithms round 8 in SQL: `node_similarity` (URSA-181), the pairs of
//! nodes most alike by the neighbours they share, and the scores of given
//! pairs (link prediction).
//!
//! Expected values are literals from NetworkX 3.7 on the same rows:
//! `nx.jaccard_coefficient`, `nx.adamic_adar_index`,
//! `nx.resource_allocation_index`, `nx.preferential_attachment` and
//! `len(nx.common_neighbors)`, the overlap and the cosine from the same
//! counts. For `direction => 'both'` they run on `U = nx.Graph(rows)`.
//! NetworkX has none of them for a directed graph, so for 'out' they run on
//! the two-mode graph it stands for: `nx.Graph([(('a', u), ('n', v)) for u, v
//! in rows])`, scoring the pairs `(('a', x), ('a', y))`; for 'in', the same
//! with every row reversed. The weighted values are numpy's
//! `minimum(x, y).sum() / maximum(x, y).sum()` and so on, over the rows of
//! the weight matrix.

use std::path::Path;

use datafusion::arrow::util::pretty::pretty_format_batches;
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{registry_of, EdgeTable, GraphDef};
use ursa_engine::{new_session, user_message};

fn data(file: &str) -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../datasets")
        .join(file)
        .display()
        .to_string()
}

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
    define(
        &ctx,
        "karate",
        "ties",
        &format!("SELECT * FROM '{}'", data("karate_edges.csv")),
    )
    .await;
    // A weighted directed graph with string ids: A, B and C strongly
    // connected, and D pointing into A only.
    define(
        &ctx,
        "flows",
        "flows",
        "SELECT * FROM (VALUES ('A', 'B', 3.0), ('B', 'C', 1.0), ('C', 'A', 2.0), \
         ('A', 'C', 1.0), ('C', 'B', 4.0), ('B', 'A', 1.0), ('D', 'A', 2.0)) AS t(src, dst, w)",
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

const METRICS: [&str; 7] = [
    "jaccard",
    "overlap",
    "cosine",
    "common_neighbors",
    "adamic_adar",
    "resource_allocation",
    "preferential_attachment",
];

fn assert_close(got: f64, want: f64, what: &str) {
    assert!(
        (got - want).abs() <= 1e-9 * want.abs().max(1.0),
        "{what}: {got} vs {want}"
    );
}

/// `pairs => (SELECT * FROM (VALUES ...))` of these pairs, in this order.
fn pairs(of: &[(u32, u32)]) -> String {
    let rows: Vec<String> = of.iter().map(|(a, b)| format!("({a}, {b})")).collect();
    format!(
        "pairs => (SELECT * FROM (VALUES {}) AS t(a, b))",
        rows.join(", ")
    )
}

/// Every metric over `of`, against `want` (a row per metric), and the
/// metric's total over every pair of members, `totals`.
async fn check(direction: &str, of: &[(u32, u32)], want: [&[f64]; 7], totals: [f64; 7]) {
    let ctx = session().await;
    for ((metric, want), total) in METRICS.iter().zip(want).zip(totals) {
        let got = rows(
            &ctx,
            &format!(
                "SELECT id, other, similarity FROM node_similarity(karate, {}, metric => \
                 '{metric}', direction => '{direction}')",
                pairs(of)
            ),
        )
        .await;
        assert_eq!(got.len(), of.len());
        for ((row, pair), want) in got.iter().zip(of).zip(want) {
            assert_eq!(
                (&row[0], &row[1]),
                (&pair.0.to_string(), &pair.1.to_string())
            );
            assert_close(
                row[2].parse().unwrap(),
                *want,
                &format!("{metric} {direction} {pair:?}"),
            );
        }
        let all = rows(
            &ctx,
            &format!(
                "SELECT count(*), sum(similarity) FROM node_similarity(karate, metric => \
                 '{metric}', direction => '{direction}', pairs => (SELECT a.value, b.value FROM \
                 generate_series(0, 33) a, generate_series(0, 33) b WHERE a.value < b.value))"
            ),
        )
        .await;
        assert_eq!(all[0][0], "561");
        assert_close(
            all[0][1].parse().unwrap(),
            total,
            &format!("{metric} {direction}, every pair"),
        );
    }
}

#[tokio::test]
async fn undirected_scores_match_networkx() {
    check(
        "both",
        &[(0, 33), (0, 1), (32, 33), (14, 15), (16, 26), (4, 10)],
        [
            &[
                0.13793103448275862,
                0.3888888888888889,
                0.5263157894736842,
                1.0,
                0.0,
                0.2,
            ],
            &[
                0.25,
                0.7777777777777778,
                0.8333333333333334,
                1.0,
                0.0,
                0.3333333333333333,
            ],
            &[
                0.24253562503633297,
                0.5833333333333334,
                0.7001400420140048,
                1.0,
                0.0,
                0.3333333333333333,
            ],
            &[4.0, 7.0, 10.0, 2.0, 0.0, 1.0],
            &[
                2.7110197222973085,
                6.130716871863356,
                10.45695074100425,
                0.7553857282466059,
                0.0,
                0.36067376022224085,
            ],
            &[
                0.9,
                2.05,
                3.566666666666667,
                0.14215686274509803,
                0.0,
                0.0625,
            ],
            &[272.0, 144.0, 204.0, 4.0, 4.0, 9.0],
        ],
        [
            84.38865147914183,
            192.9111111111111,
            134.1749570585696,
            528.0,
            247.37662482479635,
            61.0,
            11562.0,
        ],
    )
    .await;
}

#[tokio::test]
async fn directed_scores_match_networkx() {
    check(
        "out",
        &[(0, 1), (0, 2), (1, 2), (8, 30), (14, 15), (32, 33)],
        [
            &[
                0.4117647058823529,
                0.2,
                0.23076923076923078,
                0.6666666666666666,
                1.0,
                0.0,
            ],
            &[0.875, 0.5, 0.375, 1.0, 1.0, 0.0],
            &[
                0.6187184335382291,
                0.35355339059327373,
                0.375,
                0.8164965809277261,
                1.0,
                0.0,
            ],
            &[7.0, 4.0, 3.0, 2.0, 2.0, 0.0],
            &[
                8.123714431071654,
                3.795629308404764,
                2.352934267515801,
                0.7699885152890075,
                0.7699885152890075,
                0.0,
            ],
            &[
                2.8333333333333335,
                1.3333333333333333,
                0.8333333333333333,
                0.1497326203208556,
                0.1497326203208556,
                0.0,
            ],
            &[128.0, 128.0, 64.0, 6.0, 4.0, 0.0],
        ],
        [
            86.94804492892729,
            143.81666666666666,
            111.19302701183699,
            231.0,
            109.27289087035342,
            26.5,
            2794.0,
        ],
    )
    .await;
    check(
        "in",
        &[(32, 33), (1, 2), (3, 7), (13, 30), (0, 1)],
        [
            &[0.5555555555555556, 0.5, 0.75, 0.2, 0.0],
            &[0.9090909090909091, 1.0, 1.0, 0.5, 0.0],
            &[
                0.7312724241271307,
                0.7071067811865475,
                0.8660254037844387,
                0.35355339059327373,
                0.0,
            ],
            &[10.0, 1.0, 3.0, 1.0, 0.0],
            &[
                13.073134488298157,
                0.36067376022224085,
                1.3224704541482164,
                0.48089834696298783,
                0.0,
            ],
            &[4.533333333333333, 0.0625, 0.3125, 0.125, 0.0],
            &[187.0, 2.0, 12.0, 8.0, 0.0],
        ],
        [
            64.14092465841692,
            127.32575757575758,
            91.61402582753614,
            209.0,
            103.21702417149298,
            26.0,
            2772.0,
        ],
    )
    .await;
}

/// The best of each node: highest first, ties in node order, `shared` beside
/// the score.
#[tokio::test]
async fn the_most_similar_nodes() {
    let ctx = session().await;
    // 0 is not among the most like 5 by Jaccard, having many neighbours of its
    // own; Adamic-Adar, which does not count those, has it third.
    assert_eq!(
        table(
            &ctx,
            "SELECT id, other, round(similarity, 6) AS similarity, shared FROM \
             node_similarity(karate, seeds => [33, 0, 5, 0], top_k => 4, direction => 'both')"
        )
        .await,
        "\
+----+-------+------------+--------+
| id | other | similarity | shared |
+----+-------+------------+--------+
| 0  | 1     | 0.388889   | 7      |
| 0  | 3     | 0.294118   | 5      |
| 0  | 2     | 0.238095   | 5      |
| 0  | 7     | 0.176471   | 3      |
| 5  | 4     | 0.75       | 3      |
| 5  | 6     | 0.333333   | 2      |
| 5  | 11    | 0.25       | 1      |
| 5  | 12    | 0.2        | 1      |
| 33 | 32    | 0.526316   | 10     |
| 33 | 2     | 0.285714   | 6      |
| 33 | 29    | 0.166667   | 3      |
| 33 | 23    | 0.157895   | 3      |
+----+-------+------------+--------+"
    );
    assert_eq!(
        table(
            &ctx,
            "SELECT other, round(similarity, 6) AS similarity, shared FROM \
             node_similarity(karate, seeds => 5, metric => 'adamic_adar', top_k => 4, \
             direction => 'both')"
        )
        .await,
        "\
+-------+------------+--------+
| other | similarity | shared |
+-------+------------+--------+
| 4     | 1.992261   | 3      |
| 6     | 1.803369   | 2      |
| 0     | 1.631587   | 2      |
| 16    | 0.721348   | 1      |
+-------+------------+--------+"
    );
    // 14, 15, 18, 20 and 22 know the same two members: every other is tied
    // at 1, and top_k keeps the first in node order.
    assert_eq!(
        rows(
            &ctx,
            "SELECT id, other FROM node_similarity(karate, seeds => [14, 22], top_k => 2, \
             direction => 'both')"
        )
        .await,
        [["14", "15"], ["14", "18"], ["22", "14"], ["22", "15"]]
    );
    // Every pair at 0.5 or more, from both ends (NetworkX: 36 pairs), and
    // every pair that shares a member (332).
    for (least, want) in [("0.5", 36), ("0.0001", 332)] {
        assert_eq!(
            rows(
                &ctx,
                &format!(
                    "SELECT count(*), count(*) FILTER (WHERE id < other) FROM \
                     node_similarity(karate, min_similarity => {least}, direction => 'both')"
                )
            )
            .await,
            [[(2 * want).to_string(), want.to_string()]]
        );
    }
}

/// The two shapes agree, bit for bit, for every metric and direction.
#[tokio::test]
async fn the_two_shapes_agree() {
    let ctx = session().await;
    for metric in METRICS {
        for direction in ["out", "in", "both"] {
            let args = format!("metric => '{metric}', direction => '{direction}'");
            let differ = rows(
                &ctx,
                &format!(
                    "SELECT count(*), count(p.id), count(*) FILTER (WHERE s.similarity = \
                     p.similarity AND s.shared = p.shared) FROM node_similarity(karate, top_k => \
                     1000, {args}) s FULL JOIN (SELECT * FROM node_similarity(karate, {args}, \
                     pairs => (SELECT a.id, b.id FROM degree(karate) a, degree(karate) b WHERE \
                     a.id <> b.id)) WHERE shared > 0) p ON s.id = p.id AND s.other = p.other"
                ),
            )
            .await;
            let want = if direction == "both" { "664" } else { "330" };
            assert_eq!(differ, [[want, want, want]], "{metric} {direction}");
        }
    }
}

#[tokio::test]
async fn a_degree_cutoff_leaves_out_pairs_that_share_only_hubs() {
    let ctx = session().await;
    // NetworkX: the pairs with a common neighbour of degree at most k.
    for (cutoff, want) in [(4, "43"), (10, "132"), (17, "332")] {
        let kept = rows(
            &ctx,
            &format!(
                "SELECT count(*), count(*) FILTER (WHERE c.similarity = s.similarity AND \
                 c.shared = s.shared) FROM node_similarity(karate, top_k => 1000, degree_cutoff \
                 => {cutoff}, direction => 'both') c JOIN node_similarity(karate, top_k => 1000, \
                 direction => 'both') s ON c.id = s.id AND c.other = s.other WHERE c.id < c.other"
            ),
        )
        .await;
        assert_eq!(kept, [[want, want]], "{cutoff}");
    }
}

#[tokio::test]
async fn weighted_scores() {
    let ctx = session().await;
    for (metric, want) in [
        (
            "jaccard",
            [
                0.2,
                0.42857142857142855,
                0.0,
                0.14285714285714285,
                1.0 / 3.0,
                1.0 / 3.0,
            ],
        ),
        ("overlap", [0.5, 0.75, 0.0, 0.5, 0.5, 1.0]),
        (
            "cosine",
            [
                0.22360679774997896,
                0.8485281374238569,
                0.0,
                0.3162277660168379,
                0.7071067811865475,
                0.4472135954999579,
            ],
        ),
    ] {
        let got = rows(
            &ctx,
            &format!(
                "SELECT similarity FROM node_similarity(flows, metric => '{metric}', weight => w, \
                 pairs => (SELECT * FROM (VALUES ('A', 'B'), ('A', 'C'), ('A', 'D'), ('B', 'C'), \
                 ('B', 'D'), ('C', 'D')) AS t(a, b)))"
            ),
        )
        .await;
        for (g, w) in got.iter().zip(want) {
            assert_close(g[0].parse().unwrap(), w, metric);
        }
        assert_eq!(got.len(), want.len());
    }
}

/// What NetworkX leaves open: no neighbours at all, a node with itself, ids
/// that are not nodes, repeats, exclusions.
#[tokio::test]
async fn edges_of_the_definition() {
    let ctx = session().await;
    // X and Y point nowhere: an empty union scores 0. A node with itself
    // shares every neighbour; P's only one, X, has degree 1, where
    // Adamic-Adar would divide by ln 1 = 0: it adds 0.
    define(
        &ctx,
        "leaves",
        "leaves",
        "SELECT * FROM (VALUES ('P', 'X'), ('P', 'P'), ('P', 'X'), ('Q', 'Y'), ('R', 'Y')) AS \
         t(src, dst)",
    )
    .await;
    assert_eq!(
        table(
            &ctx,
            "SELECT * FROM node_similarity(leaves, metric => 'adamic_adar', pairs => (SELECT * \
             FROM (VALUES ('X', 'Y'), ('P', 'P'), ('Q', 'P'), ('P', 'P')) AS t(a, b)))"
        )
        .await,
        "\
+----+-------+------------+--------+
| id | other | similarity | shared |
+----+-------+------------+--------+
| X  | Y     | 0.0        | 0      |
| P  | P     | 0.0        | 1      |
| Q  | P     | 0.0        | 0      |
| P  | P     | 0.0        | 1      |
+----+-------+------------+--------+"
    );
    // The self-loop and the repeated row change nothing: P's one neighbour.
    assert_eq!(
        rows(
            &ctx,
            "SELECT similarity FROM node_similarity(leaves, metric => \
             'preferential_attachment', pairs => (SELECT 'P', 'Q'))"
        )
        .await,
        [["1.0"]]
    );
    // A pair with an id that is not a node, or a NULL, has no row.
    assert_eq!(
        rows(
            &ctx,
            "SELECT id, other FROM node_similarity(karate, pairs => (SELECT * FROM (VALUES (0, \
             99), (0, 1), (NULL, 2)) AS t(a, b)))"
        )
        .await,
        [["0", "1"]]
    );
    // No seeds given is every node; an empty set of seeds is none.
    assert!(rows(
        &ctx,
        "SELECT * FROM node_similarity(karate, seeds => (SELECT id FROM degree(karate) WHERE id \
         < 0))"
    )
    .await
    .is_empty());
    assert_eq!(
        rows(
            &ctx,
            "SELECT count(*) FROM node_similarity(karate, seeds => NULL, pairs => NULL, top_k => \
             1, direction => 'both')"
        )
        .await,
        [["34"]]
    );
    // An excluded node shares nothing and is in no pair: of 14's two
    // neighbours only 32 is left, 14 and 15 still alike.
    assert_eq!(
        rows(
            &ctx,
            "SELECT id, other, similarity, shared FROM node_similarity(karate, exclude => [33], \
             direction => 'both', pairs => (SELECT * FROM (VALUES (14, 15), (14, 33)) AS t(a, \
             b)))"
        )
        .await,
        [["14", "15", "1.0", "1"]]
    );
}

#[tokio::test]
async fn it_checks_its_arguments() {
    let ctx = session().await;
    let options = "use one of 'jaccard', 'overlap', 'cosine', 'common_neighbors', 'adamic_adar', \
                   'resource_allocation', 'preferential_attachment'";
    let unbounded = "node_similarity() can return a row for every pair of nodes, so it needs a \
                     limit: top_k => 10 for each node's ten most similar, min_similarity => \
                     above 0, seeds => the nodes to compare, or pairs => (SELECT a, b FROM ...)";
    let not_pairs = |got: &str| {
        format!(
            "node_similarity(pairs =>) must be a query of two columns of node ids, as pairs => \
             (SELECT a, b FROM ...); {got}"
        )
    };
    for (args, want) in [
        ("", unbounded.to_string()),
        (", min_similarity => 0", unbounded.to_string()),
        (", degree_cutoff => 5", unbounded.to_string()),
        (
            ", top_k => 0",
            "node_similarity(top_k =>) must be at least 1; got 0".to_string(),
        ),
        (
            ", min_similarity => -1",
            "node_similarity(min_similarity =>) must be at least 0; got -1".to_string(),
        ),
        (
            ", metric => 'dice', top_k => 3",
            format!("node_similarity(metric => 'dice') is not supported; {options}"),
        ),
        (
            ", metric => 'adamic_adar', weight => src, top_k => 3",
            "node_similarity(weight =>) needs metric => 'jaccard', 'overlap' or 'cosine'; \
             'adamic_adar' has no weighted form"
                .to_string(),
        ),
        (
            ", pairs => (SELECT 0, 1), top_k => 3",
            "node_similarity(pairs =>) returns a row for every pair given, so it takes no \
             'top_k'; filter its rows with WHERE instead"
                .to_string(),
        ),
        (
            ", pairs => (SELECT 0, 1), seeds => 0",
            "node_similarity(pairs =>) returns a row for every pair given, so it takes no \
             'seeds'; filter its rows with WHERE instead"
                .to_string(),
        ),
        (", pairs => (SELECT 0)", not_pairs("it returns 1 columns")),
        (", pairs => [0, 1]", not_pairs("got [0, 1]")),
        (
            ", pairs => (SELECT 0, 1.5)",
            "node_similarity(pairs =>) must be node ids of graph 'karate', which are integers; \
             got a column of type Float64"
                .to_string(),
        ),
        (
            ", seeds => 99",
            "node_similarity(seeds =>): 99 is not a node of graph 'karate'".to_string(),
        ),
        (
            ", topk => 3",
            "node_similarity() has no parameter 'topk'; did you mean 'top_k'? Its parameters \
             are: seeds, pairs, metric, top_k, min_similarity, degree_cutoff, weight, direction, \
             exclude, exclude_edges"
                .to_string(),
        ),
    ] {
        let sql = format!("SELECT * FROM node_similarity(karate{args})");
        assert_eq!(error(&ctx, &sql).await, want, "{sql}");
    }
    assert!(error(
        &ctx,
        "SELECT * FROM node_similarity(flows, top_k => 1, weight => w / 0)"
    )
    .await
    .contains("weights must be finite"));
}

#[tokio::test]
async fn explain_and_columns() {
    let ctx = session().await;
    let plan = table(
        &ctx,
        "EXPLAIN SELECT id FROM node_similarity(karate, top_k => 3, direction => 'both')",
    )
    .await;
    assert!(
        plan.contains(
            "call=node_similarity(seeds => NULL, pairs => NULL, metric => 'jaccard', top_k => 3, \
             min_similarity => NULL, degree_cutoff => NULL, direction => 'both')"
        ),
        "{plan}"
    );
    // Only some of the columns, in another order.
    assert_eq!(
        rows(
            &ctx,
            "SELECT shared, other FROM node_similarity(karate, seeds => 33, top_k => 1, \
             direction => 'both')"
        )
        .await,
        [["10", "32"]]
    );
}
