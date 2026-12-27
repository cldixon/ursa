//! `closeness_top_k` and `harmonic_top_k` in SQL (URSA-218).
//!
//! They are held to the functions they are the top of: the rows of `closeness`
//! and `harmonic` ordered by score, compared as text that gives every bit of a
//! float, on random, skewed, disconnected and directed graphs. (On 1 thread as
//! on 4: `ursa-core`'s `algo::top_closeness` tests, as the engine's kernels run
//! on rayon's one global pool.) And to literals from NetworkX 3.7's
//! `closeness_centrality` and `harmonic_centrality`, over the `nx.Graph` or
//! `nx.DiGraph` of the rows, ties in the node table's order.

use std::path::Path;

use datafusion::arrow::util::display::{ArrayFormatter, FormatOptions};
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{create_graph, EdgeTable, GraphDef, VertexTable};
use ursa_engine::{new_session, user_message};

async fn define(ctx: &SessionContext, graph: &str, rows: &str, nodes: Option<&str>) {
    let edges = format!("{graph}_rows");
    ctx.sql(&format!("CREATE VIEW {edges} AS {rows}"))
        .await
        .unwrap();
    let vertices = format!("{graph}_nodes");
    if let Some(sql) = nodes {
        ctx.sql(&format!("CREATE VIEW {vertices} AS {sql}"))
            .await
            .unwrap();
    }
    let def = GraphDef {
        name: graph.into(),
        edges: EdgeTable::new(TableReference::bare(edges), "src", "dst"),
        vertices: nodes.map(|_| VertexTable::new(TableReference::bare(vertices), "id")),
    };
    create_graph(ctx, def, false, false).await.unwrap();
}

/// - `karate`: 34 nodes, each friendship one row. `lesmis`: co-appearances.
/// - `pieces`: a cycle a, b, c with a tail to d and e; f and g pointing at each
///   other and f at h; i with a self-loop; j alone.
/// - `random`: uniform, 600 nodes, some of them with no edge out.
/// - `skewed`: R-MAT, 512 slots, parallel edges and self-loops in it.
/// - `grown`: preferential attachment, 800 nodes, an edge from each to older
///   ones.
/// - `apart`: 60 cycles of 3 to 7 nodes, and 20 nodes with no edge.
async fn session() -> SessionContext {
    let ctx = new_session();
    let file = |name: &str| {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../datasets")
            .join(name);
        path.display().to_string()
    };
    let nodes = |n: usize| {
        format!(
            "SELECT value AS id FROM generate_series(0, {}) ORDER BY id",
            n - 1
        )
    };
    define(
        &ctx,
        "karate",
        &format!("SELECT src, dst FROM '{}'", file("karate_edges.csv")),
        Some(&format!("SELECT id FROM '{}'", file("karate_nodes.csv"))),
    )
    .await;
    define(
        &ctx,
        "lesmis",
        &format!(
            "SELECT src, dst, weight FROM '{}'",
            file("lesmis_edges.csv")
        ),
        None,
    )
    .await;
    define(
        &ctx,
        "pieces",
        "SELECT * FROM (VALUES ('a', 'b'), ('b', 'c'), ('c', 'a'), ('c', 'd'), ('d', 'e'), \
         ('f', 'g'), ('g', 'f'), ('f', 'h'), ('i', 'i')) AS t(src, dst)",
        Some(
            "SELECT * FROM (VALUES ('a'), ('b'), ('c'), ('d'), ('e'), ('f'), ('g'), ('h'), \
             ('i'), ('j')) AS t(id)",
        ),
    )
    .await;
    define(
        &ctx,
        "random",
        "SELECT src, dst FROM erdos_renyi(n => 600, m => 1300, directed => true, seed => 5)",
        Some(&nodes(600)),
    )
    .await;
    define(
        &ctx,
        "skewed",
        "SELECT src, dst FROM rmat(scale => 9, edge_factor => 5, seed => 3)",
        None,
    )
    .await;
    define(
        &ctx,
        "grown",
        "SELECT src, dst FROM barabasi_albert(n => 800, m => 3, seed => 2)",
        None,
    )
    .await;
    // Cycle c holds the nodes 10 c to 10 c + 2 + c % 5.
    define(
        &ctx,
        "apart",
        "SELECT value AS src, value - value % 10 + (value % 10 + 1) % (3 + value / 10 % 5) AS dst \
         FROM generate_series(0, 599) WHERE value % 10 < 3 + value / 10 % 5",
        Some(
            "SELECT value AS id FROM generate_series(0, 619) \
             WHERE value >= 600 OR value % 10 < 3 + value / 10 % 5 ORDER BY id",
        ),
    )
    .await;
    ctx
}

/// The rows `sql` returns, each its values as text with a space between.
async fn rows(ctx: &SessionContext, sql: &str) -> Vec<String> {
    let batches = match ctx.sql(sql).await {
        Ok(frame) => frame.collect().await,
        Err(e) => Err(e),
    }
    .unwrap_or_else(|e| panic!("{sql}: {}", user_message(&e)));
    let mut out = Vec::new();
    for b in batches {
        let options = FormatOptions::default().with_null("NULL");
        let columns: Vec<_> = b
            .columns()
            .iter()
            .map(|c| ArrayFormatter::try_new(c, &options).unwrap())
            .collect();
        for i in 0..b.num_rows() {
            let row: Vec<String> = columns.iter().map(|c| c.value(i).to_string()).collect();
            out.push(row.join(" "));
        }
    }
    out
}

async fn error(ctx: &SessionContext, sql: &str) -> String {
    let e = match ctx.sql(sql).await {
        Ok(frame) => frame.collect().await.expect_err(sql),
        Err(e) => e,
    };
    user_message(&e)
}

/// The rows of the exact function, ordered, against the `k` best.
async fn agree(ctx: &SessionContext, function: &str, graph: &str, k: usize, options: &str) {
    let exact = format!(
        "SELECT id, {function} FROM {function}({graph}{options}) ORDER BY {function} DESC LIMIT {k}"
    );
    let top = format!(
        "SELECT id, {function}, rank FROM {function}_top_k({graph}, k => {k}{options}) \
         ORDER BY rank"
    );
    let mut want = rows(ctx, &exact).await;
    for (i, row) in want.iter_mut().enumerate() {
        row.push_str(&format!(" {}", i + 1));
    }
    assert_eq!(rows(ctx, &top).await, want, "{top}");
}

const GRAPHS: [&str; 7] = [
    "karate", "lesmis", "pieces", "random", "skewed", "grown", "apart",
];

#[tokio::test]
async fn the_top_of_the_exact_function() {
    let ctx = session().await;
    for graph in GRAPHS {
        for direction in ["out", "in", "both"] {
            let direction = format!(", direction => '{direction}'");
            // 1000: more than any has nodes, so a row for every node.
            for k in [1, 2, 10, 70, 1000] {
                agree(&ctx, "closeness", graph, k, &direction).await;
                agree(&ctx, "harmonic", graph, k, &direction).await;
                let unscaled = format!("{direction}, wf_improved => false");
                agree(&ctx, "closeness", graph, k, &unscaled).await;
            }
        }
    }
}

#[tokio::test]
async fn by_weight() {
    let ctx = session().await;
    for (graph, weight) in [
        ("lesmis", "1.0 / weight"),
        ("random", "(src * 7 + dst) % 5 * 0.1"),
        ("skewed", "1 + (src + dst * 3) % 4 * 0.1"),
        ("apart", "0.3"),
    ] {
        for direction in ["out", "in", "both"] {
            let options = format!(", direction => '{direction}', weight => {weight}");
            for k in [1, 10, 1000] {
                agree(&ctx, "closeness", graph, k, &options).await;
                agree(&ctx, "harmonic", graph, k, &options).await;
            }
            let options = format!("{options}, wf_improved => false");
            agree(&ctx, "closeness", graph, 10, &options).await;
        }
    }
}

#[tokio::test]
async fn without_some_nodes_and_edges() {
    let ctx = session().await;
    for options in [
        ", exclude => [0, 33]",
        ", exclude_edges => (SELECT src, dst FROM karate_rows WHERE src = 0)",
        ", exclude => 2, exclude_edges => (SELECT 0, 1)",
        ", exclude => 2, weight => 0.1 * (1 + src % 3)",
    ] {
        for k in [3, 40] {
            let options = format!("{options}, direction => 'both'");
            agree(&ctx, "closeness", "karate", k, &options).await;
            agree(&ctx, "harmonic", "karate", k, &options).await;
        }
    }
    // An excluded node is not in the graph: 32 rows of 34.
    let sql =
        "SELECT count(*), max(rank) FROM closeness_top_k(karate, k => 99, exclude => [0, 33])";
    assert_eq!(rows(&ctx, sql).await, ["32 32"]);
}

/// A filtered view, answered from its parent's index or its own.
#[tokio::test]
async fn over_a_filtered_view() {
    let ctx = session().await;
    rows(&ctx, "SELECT count(*) FROM degree(lesmis)").await;
    define(
        &ctx,
        "strong",
        "SELECT src, dst, weight FROM lesmis_rows WHERE weight >= 3",
        None,
    )
    .await;
    for options in [
        ", direction => 'both'",
        ", direction => 'both', wf_improved => false",
        ", direction => 'both', weight => 1.0 / weight",
    ] {
        agree(&ctx, "closeness", "strong", 12, options).await;
    }
}

/// The rows against NetworkX's `(id, score)`, in order.
async fn is_networkx(ctx: &SessionContext, call: &str, want: &[(&str, f64)]) {
    let got = rows(ctx, &format!("SELECT * FROM {call} ORDER BY rank")).await;
    assert_eq!(got.len(), want.len(), "{call}: {got:?}");
    for (i, (row, (id, score))) in got.iter().zip(want).enumerate() {
        let row: Vec<&str> = row.split(' ').collect();
        assert_eq!(row[..2], [&(i + 1).to_string(), *id], "{call}: {got:?}");
        let found: f64 = row[2].parse().unwrap();
        assert!((found - score).abs() < 1e-12, "{call}: {row:?}, {score}");
    }
}

#[tokio::test]
async fn networkx_values() {
    let ctx = session().await;
    let want: [(&str, &[(&str, f64)]); 7] = [
        (
            "closeness_top_k(karate, k => 5, direction => 'both')",
            &[
                ("0", 0.5689655172413793),
                ("2", 0.559322033898305),
                ("33", 0.55),
                ("31", 0.5409836065573771),
                ("8", 0.515625),
            ],
        ),
        (
            "closeness_top_k(karate, k => 5)",
            &[
                ("0", 0.5343434343434345),
                ("1", 0.3103030303030303),
                ("2", 0.2727272727272727),
                ("23", 0.15584415584415584),
                ("24", 0.10822510822510822),
            ],
        ),
        (
            "harmonic_top_k(karate, k => 5, direction => 'both')",
            &[
                ("33", 23.25),
                ("0", 23.16666666666666),
                ("2", 21.0),
                ("32", 20.916666666666668),
                ("31", 19.333333333333336),
            ],
        ),
        (
            "closeness_top_k(lesmis, k => 5, direction => 'both', weight => 1.0 / weight)",
            &[
                ("Valjean", 1.6897872071161604),
                ("Marius", 1.648158769123027),
                ("Cosette", 1.6405966542316),
                ("Javert", 1.564038274661989),
                ("Thenardier", 1.5313574180818197),
            ],
        ),
        // b and f tie, as do e, h, i and j, which reach nothing.
        (
            "closeness_top_k(pieces)",
            &[
                ("c", 0.2962962962962963),
                ("b", 0.2222222222222222),
                ("f", 0.2222222222222222),
                ("a", 0.17777777777777778),
                ("g", 0.14814814814814814),
                ("d", 0.1111111111111111),
                ("e", 0.0),
                ("h", 0.0),
                ("i", 0.0),
                ("j", 0.0),
            ],
        ),
        (
            "closeness_top_k(pieces, k => 4, wf_improved => false)",
            &[
                ("d", 1.0),
                ("f", 1.0),
                ("c", 0.6666666666666666),
                ("g", 0.6666666666666666),
            ],
        ),
        (
            "harmonic_top_k(pieces, k => 4)",
            &[
                ("c", 3.0),
                ("b", 2.333333333333333),
                ("a", 2.083333333333333),
                ("f", 2.0),
            ],
        ),
    ];
    for (call, rows) in want {
        is_networkx(&ctx, call, rows).await;
    }
}

#[tokio::test]
async fn arguments_are_checked() {
    let ctx = session().await;
    for (call, message) in [
        (
            "closeness_top_k(karate, k => 0)",
            "closeness_top_k(k =>) must be at least 1; got 0",
        ),
        (
            "harmonic_top_k(karate, k => 0)",
            "harmonic_top_k(k =>) must be at least 1; got 0",
        ),
        (
            "closeness_top_k(lesmis, weight => 0 - weight)",
            "weight expression produced a negative value (-1); weights must be non-negative",
        ),
    ] {
        assert_eq!(error(&ctx, &format!("SELECT * FROM {call}")).await, message);
    }
    // `wf_improved` scales closeness; harmonic centrality has no scale.
    let message = error(
        &ctx,
        "SELECT * FROM harmonic_top_k(karate, wf_improved => false)",
    );
    assert!(message.await.contains("no parameter 'wf_improved'"));
    // The call as EXPLAIN shows it.
    let plan = rows(
        &ctx,
        "EXPLAIN SELECT * FROM closeness_top_k(karate, k => 3, wf_improved => false)",
    )
    .await
    .join("\n");
    assert!(
        plan.contains("k => 3") && plan.contains("wf_improved => false"),
        "{plan}"
    );
}
