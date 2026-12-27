//! `constraint`, `effective_size`, `local_efficiency` and `local_bridges` in
//! SQL (URSA-191), against NetworkX.
//!
//! Expected values are literals from NetworkX 3.7 (with SciPy 1.18.1), rounded
//! to 12 places, over the graph of the edge rows without self-loops. For
//! Burt's two it is the `nx.Graph` of karate and the `nx.DiGraph` of `team`,
//! parallel rows one edge whose weight is their total: `nx.constraint(G,
//! weight=w)` and `nx.effective_size(G, nodes=G, weight=w)`. The `nodes=G`
//! matters: without it NetworkX takes a SciPy path that divides each tie by the
//! strongest of the wrong end, against its own documented formula, and
//! differs wherever ties do. For the other two it is `U`, the `nx.Graph` of
//! either: `nx.global_efficiency(U.subgraph(U[v]))` and
//! `nx.local_bridges(U, with_span=True)`.

use std::path::Path;

use datafusion::arrow::util::display::{ArrayFormatter, FormatOptions};
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{create_graph, EdgeTable, GraphDef, VertexTable};
use ursa_engine::{new_session, user_message};

/// - `karate`: 34 nodes, each friendship one row, with a weight made up from
///   its ends.
/// - `team`: a -> b twice and b -> a; a self-loop on c; i with no edge.
async fn session() -> SessionContext {
    let ctx = new_session();
    let file = |name: &str| {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../datasets")
            .join(name);
        path.display().to_string()
    };
    for (view, sql) in [
        (
            "ties",
            format!(
                "SELECT src, dst, 1 + (7 * src + 3 * dst) % 5 AS w FROM '{}'",
                file("karate_edges.csv")
            ),
        ),
        (
            "members",
            format!("SELECT id FROM '{}'", file("karate_nodes.csv")),
        ),
        (
            "calls",
            "SELECT * FROM (VALUES ('a', 'b', 2.0, 1), ('b', 'a', 1.0, 1), ('a', 'b', 0.5, 1), \
             ('b', 'c', 3.0, 1), ('c', 'a', 1.5, 1), ('c', 'c', 4.0, 1), ('d', 'c', 1.0, 1), \
             ('d', 'e', 2.5, 2), ('e', 'f', 1.0, 2), ('f', 'g', 2.0, 2), ('g', 'd', 0.5, 2), \
             ('h', 'a', 2.0, 2), ('b', 'h', 0.5, 2), ('d', 'b', 1.0, 2)) AS t(src, dst, w, month)"
                .to_string(),
        ),
        (
            "people",
            "SELECT * FROM (VALUES ('a'), ('b'), ('c'), ('d'), ('e'), ('f'), ('g'), ('h'), \
             ('i')) AS t(id)"
                .to_string(),
        ),
    ] {
        ctx.sql(&format!("CREATE VIEW {view} AS {sql}"))
            .await
            .unwrap();
    }
    for (graph, edges, vertices) in [("karate", "ties", "members"), ("team", "calls", "people")] {
        let def = GraphDef {
            name: graph.into(),
            edges: EdgeTable::new(TableReference::bare(edges), "src", "dst"),
            vertices: Some(VertexTable::new(TableReference::bare(vertices), "id")),
        };
        create_graph(&ctx, def, false, false).await.unwrap();
    }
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

/// Checks the one column `sql` returns against the numbers in `want`
/// to 1e-9.
async fn close(ctx: &SessionContext, sql: &str, want: &str) {
    let got = rows(ctx, sql).await;
    let want: Vec<&str> = want.split_whitespace().collect();
    assert_eq!(got.len(), want.len(), "{sql}");
    for (i, (got, want)) in got.iter().zip(want).enumerate() {
        let near = match (got.parse::<f64>(), want.parse::<f64>()) {
            (Ok(x), Ok(y)) => (x - y).abs() < 1e-9,
            _ => got == want,
        };
        assert!(near, "{sql}: row {i}: {got} is not {want}");
    }
}

/// Checks each of the per-node functions' columns over `args`, the graph and
/// any more, by id.
async fn per_node(ctx: &SessionContext, args: &str, cases: &[(&str, &str, &str)]) {
    for (function, column, want) in cases {
        let sql = format!("SELECT {column} FROM {function}({args}) ORDER BY id");
        close(ctx, &sql, want).await;
    }
}

#[tokio::test]
async fn karate_is_networkxs() {
    let ctx = session().await;
    per_node(
        &ctx,
        "karate",
        &[
            (
                "constraint",
                "constraint",
                "0.155423297647 0.279535108025 0.18517663966 0.396659647205 0.529417438272 \
0.477484809028 0.477484809028 0.442711588542 0.303600713668 0.5 \
0.529417438272 1 0.622504340278 0.323335416667 0.573679594387 0.573679594387 \
0.78125 0.590868537809 0.573679594387 0.373719350137 0.573679594387 \
0.590868537809 0.573679594387 0.305823721646 0.45987654321 0.45987654321 \
0.670901816609 0.285069204152 0.386913153061 0.449409001346 0.34600646386 \
0.244575403691 0.249223362275 0.156418685121",
            ),
            (
                "effective_size",
                "effective_size",
                "13.75 6.333333333333 7.8 2.666666666667 1.666666666667 2.5 2.5 1 3 2 \
1.666666666667 1 1 2.6 1 1 1 1 1 2.333333333333 1 1 1 3.4 2.333333333333 \
2.333333333333 1 3.5 2.333333333333 2 2.5 5 9.833333333333 15.235294117647",
            ),
            (
                "effective_size",
                "efficiency",
                "0.859375 0.703703703704 0.78 0.444444444444 0.555555555556 0.625 0.625 0.25 \
0.6 1 0.555555555556 1 0.5 0.52 0.5 0.5 0.5 0.5 0.5 0.777777777778 0.5 0.5 \
0.5 0.68 0.777777777778 0.777777777778 0.5 0.875 0.777777777778 0.5 0.625 \
0.833333333333 0.819444444444 0.896193771626",
            ),
            (
                "local_efficiency",
                "local_efficiency",
                "0.277777777778 0.555555555556 0.340740740741 0.833333333333 0.833333333333 \
0.722222222222 0.722222222222 1 0.716666666667 0 0.833333333333 0 1 0.6 1 1 \
1 1 1 0.333333333333 1 1 1 0.5 0.333333333333 0.333333333333 1 \
0.166666666667 0.333333333333 0.833333333333 0.5 0.233333333333 \
0.578282828283 0.354166666667",
            ),
        ],
    )
    .await;
    per_node(
        &ctx,
        "karate, weight => w",
        &[
            (
                "constraint",
                "constraint",
                "0.158851758183 0.279727321438 0.236748208247 0.410633257729 0.503423353493 \
0.507507681089 0.506006145125 0.518602621485 0.30669576298 0.52 \
0.650965547439 1 0.729707804691 0.424691510064 0.629962531888 0.677106876764 \
1.032052892562 0.660855665491 0.70688810941 0.413403799914 0.677106876764 \
0.753933916389 0.748204988662 0.358901120111 0.472336725324 0.455398512022 \
0.705583336276 0.31601392147 0.435975410998 0.390013231515 0.353208107462 \
0.233177585498 0.254781880049 0.163570546869",
            ),
            (
                "effective_size",
                "effective_size",
                "14.436274509804 7.272413793103 8.385185185185 3.739814814815 2.316666666667 \
3.335 3 1.74 4.076666666667 2 2.4 1 1 2.976923076923 1.2 1.2 1 1.2 1.2 \
2.418181818182 1.2 1.2 1.2 3.738461538462 2.527272727273 2.68 1.4 \
3.876923076923 2.76 2.982352941176 3.216666666667 5.457142857143 \
10.430476190476 15.741666666667",
            ),
            (
                "effective_size",
                "efficiency",
                "0.902267156863 0.808045977011 0.838518518519 0.623302469136 0.772222222222 \
0.83375 0.75 0.435 0.815333333333 1 0.8 1 0.5 0.595384615385 0.6 0.6 0.5 0.6 \
0.6 0.806060606061 0.6 0.6 0.6 0.747692307692 0.842424242424 0.893333333333 \
0.7 0.969230769231 0.92 0.745588235294 0.804166666667 0.909523809524 \
0.869206349206 0.925980392157",
            ),
        ],
    )
    .await;
    // nx.local_efficiency(U).
    close(
        &ctx,
        "SELECT avg(local_efficiency) FROM local_efficiency(karate)",
        "0.6451265102000396",
    )
    .await;
    // The two in one call, with their columns together.
    assert_eq!(
        rows(
            &ctx,
            "SELECT count(*) FROM algorithms(karate, constraint(), effective_size(), \
             local_efficiency()) a JOIN effective_size(karate) e USING (id) \
             WHERE a.efficiency = e.efficiency"
        )
        .await,
        ["34"]
    );
    assert_eq!(
        rows(&ctx, "SELECT * FROM local_bridges(karate)").await,
        [
            "0 11 9 NULL",
            "0 31 15 3",
            "1 30 23 3",
            "2 9 27 3",
            "2 27 29 3",
            "2 28 30 3",
            "9 33 44 3",
            "13 33 45 3",
            "19 33 52 3",
            "23 25 57 3",
            "24 27 63 3",
        ]
    );
    // The edges of support 0.
    assert_eq!(
        rows(
            &ctx,
            "SELECT count(*) FROM local_bridges(karate) b JOIN edge_support(karate) s \
             USING (edge) WHERE s.support = 0 AND b.src = s.src AND b.dst = s.dst"
        )
        .await,
        ["11"]
    );
}

/// Rows both ways and more than once, a self-loop and a node with no edge.
#[tokio::test]
async fn a_directed_graph_with_repeated_rows_is_networkxs() {
    let ctx = session().await;
    per_node(
        &ctx,
        "team",
        &[
            (
                "constraint",
                "constraint",
                "0.746736111111 0.604722222222 0.718055555556 0.326111111111 0.5 0.5 0.5 \
1.0525 NULL",
            ),
            (
                "effective_size",
                "effective_size",
                "1.75 2.6 1.833333333333 3.625 2 2 2 1 NULL",
            ),
            (
                "effective_size",
                "efficiency",
                "0.583333333333 0.65 0.611111111111 0.90625 1 1 1 0.5 NULL",
            ),
            (
                "local_efficiency",
                "local_efficiency",
                "0.833333333333 0.722222222222 0.833333333333 0.166666666667 0 0 0 1 0",
            ),
        ],
    )
    .await;
    per_node(
        &ctx,
        "team, weight => w",
        &[
            (
                "constraint",
                "constraint",
                "0.716209132284 0.664096397211 0.839777892562 0.431162190083 0.591836734694 \
0.555555555556 0.68 1.14765625 NULL",
            ),
            (
                "effective_size",
                "effective_size",
                "2.150510204082 2.955654761905 1.911688311688 3.628571428571 2 2 2 1 NULL",
            ),
            (
                "effective_size",
                "efficiency",
                "0.716836734694 0.738913690476 0.637229437229 0.907142857143 1 1 1 0.5 NULL",
            ),
        ],
    )
    .await;
    assert_eq!(
        rows(&ctx, "SELECT * FROM local_bridges(team)").await,
        ["d e 7 3", "e f 8 3", "f g 9 3", "g d 10 3"]
    );
}

/// A tie of weight 0 is none, as if its rows were left out.
#[tokio::test]
async fn a_weight_of_zero_is_no_tie() {
    let ctx = session().await;
    let zero = "weight => CASE WHEN dst = 'h' OR src = 'h' THEN 0.0 ELSE w END";
    for (function, column) in [
        ("constraint", "constraint"),
        ("effective_size", "effective_size"),
        ("effective_size", "efficiency"),
    ] {
        let select = format!("SELECT {column} FROM {function}(team, ");
        let with = rows(
            &ctx,
            &format!("{select}{zero}) WHERE id <> 'h' ORDER BY id"),
        )
        .await;
        let without = format!("{select}weight => w, exclude => 'h') WHERE id <> 'h' ORDER BY id");
        assert_eq!(with, rows(&ctx, &without).await, "{function}");
        let h = format!("{select}{zero}) WHERE id = 'h'");
        assert_eq!(rows(&ctx, &h).await, ["NULL"], "{function}");
    }
}

/// NetworkX over the graph without b.
#[tokio::test]
async fn excluded_nodes_and_edges_are_not_there() {
    let ctx = session().await;
    per_node(
        &ctx,
        "team, exclude => 'b'",
        &[
            (
                "constraint",
                "constraint",
                "0.5 0.5 0.333333333333 0.5 0.5 0.5 1 NULL",
            ),
            ("effective_size", "effective_size", "2 2 3 2 2 2 1 NULL"),
            ("effective_size", "efficiency", "1 1 1 1 1 1 1 NULL"),
            ("local_efficiency", "local_efficiency", "0 0 0 0 0 0 0 0"),
        ],
    )
    .await;
    per_node(
        &ctx,
        "team, weight => w, exclude => 'b'",
        &[
            (
                "constraint",
                "constraint",
                "0.510204081633 0.52 0.46875 0.591836734694 0.555555555556 0.68 1 NULL",
            ),
            ("effective_size", "effective_size", "2 2 3 2 2 2 1 NULL"),
            ("effective_size", "efficiency", "1 1 1 1 1 1 1 NULL"),
        ],
    )
    .await;
    assert_eq!(
        rows(&ctx, "SELECT * FROM local_bridges(team, exclude => 'b')").await,
        [
            "c a 4 NULL",
            "d c 6 NULL",
            "d e 7 3",
            "e f 8 3",
            "f g 9 3",
            "g d 10 3",
            "h a 11 NULL"
        ]
    );
    // The three rows between a and b are one edge, and the only way.
    assert_eq!(
        rows(
            &ctx,
            "SELECT * FROM local_bridges(team, exclude => ['c', 'd', 'h'])"
        )
        .await,
        ["a b 0 NULL", "e f 8 NULL", "f g 9 NULL"]
    );
    // Without f -> g the ring is a path. The rows a -> b go, and b -> a names
    // the edge.
    assert_eq!(
        rows(
            &ctx,
            "SELECT * FROM local_bridges(team, exclude => ['c', 'h'], exclude_edges => \
             (SELECT * FROM (VALUES ('f', 'g'), ('a', 'b')) AS t(src, dst)))"
        )
        .await,
        [
            "b a 1 NULL",
            "d e 7 NULL",
            "e f 8 NULL",
            "g d 10 NULL",
            "d b 13 NULL"
        ]
    );
}

/// NetworkX over each month's rows. A month has the nodes its rows name: a to
/// d, then all but c and i. Its `edge` numbers its own rows.
#[tokio::test]
async fn one_run_per_month() {
    let ctx = session().await;
    for (month, cases) in [
        (
            1,
            &[
                (
                    "constraint",
                    "constraint",
                    "",
                    "0.913580246914 0.913580246914 0.728395061728 1",
                ),
                (
                    "constraint",
                    "constraint",
                    ", weight => w",
                    "1.134092620666 0.829566726979 0.896136241381 1",
                ),
                (
                    "effective_size",
                    "effective_size",
                    "",
                    "1.166666666667 1.166666666667 2.333333333333 1",
                ),
                (
                    "effective_size",
                    "efficiency",
                    ", weight => w",
                    "0.521428571429 0.766483516484 0.727272727273 1",
                ),
                (
                    "local_efficiency",
                    "local_efficiency",
                    "",
                    "1 1 0.333333333333 0",
                ),
            ][..],
        ),
        (
            2,
            &[
                (
                    "constraint",
                    "constraint",
                    "",
                    "1 0.5 0.333333333333 0.5 0.5 0.5 0.5",
                ),
                (
                    "constraint",
                    "constraint",
                    ", weight => w",
                    "1 0.555555555556 0.46875 0.591836734694 0.555555555556 0.68 0.68",
                ),
                ("effective_size", "effective_size", "", "1 2 3 2 2 2 2"),
                (
                    "effective_size",
                    "efficiency",
                    ", weight => w",
                    "1 1 1 1 1 1 1",
                ),
                ("local_efficiency", "local_efficiency", "", "0 0 0 0 0 0 0"),
            ],
        ),
    ] {
        for (function, column, args, want) in cases {
            let sql = format!(
                "SELECT {column} FROM {function}(team, partition => month{args}) \
                 WHERE month = {month} ORDER BY id"
            );
            close(&ctx, &sql, want).await;
        }
    }
    assert_eq!(
        rows(
            &ctx,
            "SELECT month, src, dst, edge, span FROM local_bridges(team, partition => month) \
             ORDER BY month, edge"
        )
        .await,
        [
            "1 d c 6 NULL",
            "2 d e 0 3",
            "2 e f 1 3",
            "2 f g 2 3",
            "2 g d 3 3",
            "2 h a 4 NULL",
            "2 b h 5 NULL",
            "2 d b 6 NULL",
        ]
    );
}

#[tokio::test]
async fn errors() {
    let ctx = session().await;
    for (call, want) in [
        (
            "constraint(team, direction => 'both')",
            "constraint() has no parameter 'direction'",
        ),
        (
            "local_efficiency(team, weight => w)",
            "local_efficiency() has no parameter 'weight'. Its parameters are: exclude,",
        ),
        (
            "local_bridges(team, weight => w)",
            "local_bridges() has no parameter 'weight'. Its parameters are: exclude,",
        ),
        ("effective_size(team, weight => -w)", "negative"),
    ] {
        let e = error(&ctx, &format!("SELECT * FROM {call}")).await;
        assert!(e.contains(want), "{call}: {e}");
    }
}

#[tokio::test]
async fn are_listed_with_their_networkx_equivalents() {
    let ctx = session().await;
    assert_eq!(
        rows(
            &ctx,
            "SELECT name, family, networkx FROM ursa_functions() WHERE name IN \
             ('constraint', 'effective_size', 'local_efficiency', 'local_bridges') ORDER BY name"
        )
        .await,
        [
            "constraint algorithm nx.constraint(G, weight=w) without self-loops, each edge weighing its rows' total; its nan is NULL",
            "effective_size algorithm nx.effective_size(G, nodes=G, weight=w) without self-loops, each edge weighing its rows' total; its nan is NULL",
            "local_bridges algorithm nx.local_bridges(U, with_span=True), its inf NULL",
            "local_efficiency algorithm nx.global_efficiency(U.subgraph(U[v])) at each node v; avg() is nx.local_efficiency(U)",
        ]
    );
}
