//! `trophic_level`, `trophic_incoherence`, `flow_hierarchy`,
//! `reaching_centrality` and `global_reaching_centrality` in SQL (URSA-199),
//! against NetworkX.
//!
//! Expected values are literals from NetworkX 3.7 (NumPy 2.5.3), the per-node
//! ones rounded to 12 places. `M` is the `nx.MultiDiGraph` of the edge rows
//! and `G` the `nx.DiGraph`: `nx.trophic_levels(M, weight=w)`,
//! `nx.flow_hierarchy(M, weight=w)`, `nx.local_reaching_centrality(G, v)` and
//! `nx.global_reaching_centrality(G)`, `direction => 'in'` on `G.reverse()`.
//! `nx.trophic_incoherence_parameter` takes no multigraph. On karate and `org`,
//! where no row repeats, it is that of `G`; on `web` it is its definition over
//! `M`: `np.std` of the levels' differences over `M.edges` without self-loops.

use std::path::Path;
use std::sync::{Arc, Mutex};

use datafusion::arrow::util::display::{ArrayFormatter, FormatOptions};
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{create_graph, EdgeTable, GraphDef, VertexTable};
use ursa_engine::{new_session, user_message};

type Said = Arc<Mutex<Vec<String>>>;

/// - `karate`: 34 nodes, each friendship one row, with a weight made up from
///   its ends.
/// - `web`: a -> b into the cycle b, c, d; a -> c twice; e -> e; the cycle f,
///   g; h, which nothing enters; i with no edge.
/// - `org`: an org chart, with no cycle.
async fn session() -> (SessionContext, Said) {
    let ctx = new_session();
    let said = Said::default();
    let sink = Arc::clone(&said);
    ursa_engine::notices::set_sink(
        &ctx.state(),
        Some(Arc::new(move |line: &str| {
            sink.lock().unwrap().push(line.to_string())
        })),
    );
    let ties = Path::new(env!("CARGO_MANIFEST_DIR")).join("../datasets/karate_edges.csv");
    for (view, sql) in [
        (
            "ties",
            format!(
                "SELECT src, dst, 1 + (7 * src + 3 * dst) % 5 AS w FROM '{}'",
                ties.display()
            ),
        ),
        ("members", "SELECT value AS id FROM range(0, 34)".into()),
        (
            "links",
            "SELECT * FROM (VALUES ('a', 'b', 2.0, 0), ('b', 'c', 1.0, 1), ('c', 'd', 3.0, 0), \
             ('d', 'b', 0.5, 1), ('a', 'c', 1.0, 0), ('a', 'c', 1.5, 1), ('d', 'e', 1.0, 0), \
             ('e', 'e', 4.0, 1), ('h', 'e', 2.0, 0), ('e', 'f', 1.0, 1), ('f', 'g', 2.5, 0), \
             ('g', 'f', 0.5, 1), ('h', 'g', 1.0, 0), ('h', 'a', 2.0, 1)) AS t(src, dst, w, month)"
                .into(),
        ),
        (
            "pages",
            "SELECT * FROM (VALUES ('a'), ('b'), ('c'), ('d'), ('e'), ('f'), ('g'), ('h'), \
             ('i')) AS t(id)"
                .into(),
        ),
        (
            "reports",
            "SELECT * FROM (VALUES ('ceo', 'cto'), ('ceo', 'cfo'), ('cto', 'dev'), ('cto', 'ops'), \
             ('cfo', 'ops'), ('dev', 'intern'), ('ceo', 'intern')) AS t(src, dst)"
                .into(),
        ),
        (
            "staff",
            "SELECT * FROM (VALUES ('ceo'), ('cfo'), ('cto'), ('dev'), ('intern'), ('ops')) \
             AS t(id)"
                .into(),
        ),
    ] {
        ctx.sql(&format!("CREATE VIEW {view} AS {sql}"))
            .await
            .unwrap();
    }
    for (graph, edges, vertices) in [
        ("karate", "ties", "members"),
        ("web", "links", "pages"),
        ("org", "reports", "staff"),
    ] {
        let def = GraphDef {
            name: graph.into(),
            edges: EdgeTable::new(TableReference::bare(edges), "src", "dst"),
            vertices: Some(VertexTable::new(TableReference::bare(vertices), "id")),
        };
        create_graph(&ctx, def, false, false).await.unwrap();
    }
    (ctx, said)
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

/// Checks the values `sql` returns, row by row, against those in `want` to
/// 1e-9.
async fn close(ctx: &SessionContext, sql: &str, want: &str) {
    let got = rows(ctx, sql).await.join(" ");
    let got: Vec<&str> = got.split_whitespace().collect();
    let want: Vec<&str> = want.split_whitespace().collect();
    assert_eq!(got.len(), want.len(), "{sql}: {got:?}");
    for (i, (got, want)) in got.iter().zip(want).enumerate() {
        let near = match (got.parse::<f64>(), want.parse::<f64>()) {
            (Ok(x), Ok(y)) => (x - y).abs() < 1e-9,
            _ => *got == want,
        };
        assert!(near, "{sql}: value {i}: {got} is not {want}");
    }
}

/// Checks each call: a per-node function's column by id, or a statistic.
async fn check(ctx: &SessionContext, cases: &[(&str, &str)]) {
    for (call, want) in cases {
        let column = call.split('(').next().unwrap();
        let order = match column {
            "trophic_level" | "reaching_centrality" => " ORDER BY id",
            _ => "",
        };
        close(ctx, &format!("SELECT {column} FROM {call}{order}"), want).await;
    }
}

fn take(said: &Said) -> Vec<String> {
    std::mem::take(&mut *said.lock().unwrap())
}

#[tokio::test]
async fn karate_as_a_directed_graph_is_networkxs() {
    let (ctx, said) = session().await;
    check(
        &ctx,
        &[
            (
                "trophic_level(karate)",
                "1 2 2.5 2.833333333333 2 2 2.666666666667 3.083333333333 2.75 3.5 \
                 2.666666666667 2 2.916666666667 3.083333333333 1 1 3.333333333333 2.5 1 2.5 1 \
                 2.5 1 1 1 2 1 2.5 3.5 2 3.375 2.875 2.772727272727 3.109180035651",
            ),
            (
                "trophic_level(karate, weight => w)",
                "1 2 2.666666666667 2.787878787879 2 2 2.6 3.10303030303 2.740740740741 \
                 3.666666666667 2.833333333333 2 3.072727272727 2.871212121212 1 1 3.12 \
                 2.666666666667 1 2.625 1 2.2 1 1 1 2 1 2.185185185185 3.666666666667 2 \
                 3.296296296296 3.155555555556 2.809796893668 3.040127925763",
            ),
            ("trophic_incoherence(karate)", "0.7426326444491291"),
            (
                "trophic_incoherence(karate, weight => w)",
                "0.781451135011864",
            ),
            ("flow_hierarchy(karate)", "1"),
            ("flow_hierarchy(karate, weight => w)", "1"),
            (
                "reaching_centrality(karate)",
                "0.69696969697 0.484848484848 0.363636363636 0.121212121212 0.090909090909 \
                 0.090909090909 0.030303030303 0 0.090909090909 0.030303030303 0 0 0 \
                 0.030303030303 0.060606060606 0.060606060606 0 0 0.060606060606 0.030303030303 \
                 0.060606060606 0 0.060606060606 0.181818181818 0.151515151515 0.090909090909 \
                 0.090909090909 0.030303030303 0.090909090909 0.060606060606 0.060606060606 \
                 0.060606060606 0.030303030303 0",
            ),
            (
                "reaching_centrality(karate, direction => 'in')",
                "0 0.030303030303 0.060606060606 0.090909090909 0.030303030303 0.030303030303 \
                 0.090909090909 0.121212121212 0.090909090909 0.090909090909 0.090909090909 \
                 0.030303030303 0.121212121212 0.121212121212 0 0 0.121212121212 0.060606060606 0 \
                 0.060606060606 0 0.060606060606 0 0 0 0.060606060606 0 0.151515151515 \
                 0.090909090909 0.060606060606 0.121212121212 0.212121212121 0.515151515152 \
                 0.69696969697",
            ),
            ("global_reaching_centrality(karate)", "0.6207529843893481"),
        ],
    )
    .await;
    // Nothing to say, not of the direction either: none of the four is a
    // question about undirected edges.
    assert_eq!(take(&said), [""; 0]);
}

#[tokio::test]
async fn a_graph_with_cycles_repeated_rows_and_a_self_loop_is_networkxs() {
    let (ctx, said) = session().await;
    check(
        &ctx,
        &[
            (
                "trophic_level(web)",
                "2 4.4 3.8 4.8 4.4 5.266666666667 4.133333333333 1 1",
            ),
            (
                "trophic_level(web, weight => w)",
                "2 3.484848484848 3.424242424242 4.424242424242 4.474747474747 5.790404040404 \
                 5.421717171717 1 1",
            ),
            ("trophic_incoherence(web)", "1.3219384885543533"),
            (
                "trophic_incoherence(web, weight => w)",
                "1.2618052737001975",
            ),
            ("flow_hierarchy(web)", "0.5714285714285714"),
            ("flow_hierarchy(web, weight => w)", "0.5"),
            (
                "reaching_centrality(web)",
                "0.75 0.625 0.625 0.625 0.25 0.125 0.125 0.875 0",
            ),
            (
                "reaching_centrality(web, direction => 'in')",
                "0.125 0.5 0.5 0.5 0.625 0.875 0.875 0 0",
            ),
            ("global_reaching_centrality(web)", "0.484375"),
            (
                "global_reaching_centrality(web, direction => 'in')",
                "0.484375",
            ),
        ],
    )
    .await;
    // Two of the nine nodes looked for, the first and the fifth: a and e.
    check(
        &ctx,
        &[(
            "reaching_centrality(web, sample => 0.2)",
            "1 0.5 0.5 0.5 0 0 0 1 0",
        )],
    )
    .await;
    assert_eq!(take(&said), [""; 0]);
}

#[tokio::test]
async fn a_graph_without_cycles_is_networkxs() {
    let (ctx, _) = session().await;
    check(
        &ctx,
        &[
            // ceo, cfo, cto, dev, intern, ops.
            ("trophic_level(org)", "1 2 2 3 3 3"),
            ("trophic_incoherence(org)", "0.5345224838248488"),
            ("flow_hierarchy(org)", "1"),
            ("reaching_centrality(org)", "1 0.2 0.6 0.2 0 0"),
            ("global_reaching_centrality(org)", "0.8"),
            ("global_reaching_centrality(org, direction => 'in')", "0.32"),
        ],
    )
    .await;
    // Both per-node functions in one call.
    close(
        &ctx,
        "SELECT a.trophic_level, a.reaching_centrality \
         FROM algorithms(org, trophic_level(), reaching_centrality(direction => 'in')) a \
         WHERE id = 'ops'",
        "3 0.6",
    )
    .await;
}

#[tokio::test]
async fn exclude_is_the_graph_without_the_node() {
    let (ctx, said) = session().await;
    check(
        &ctx,
        &[
            (
                "trophic_level(web, exclude => 'h')",
                "1 3.4 2.8 3.8 5.8 8.8 9.8 1",
            ),
            (
                "trophic_level(web, weight => w, exclude => 'h')",
                "1 2.484848484848 2.424242424242 3.424242424242 8.424242424242 10.424242424242 \
                 11.424242424242 1",
            ),
            (
                "trophic_incoherence(web, exclude => 'h')",
                "1.2553883861180173",
            ),
            (
                "trophic_incoherence(web, weight => w, exclude => 'h')",
                "0.9884363550150906",
            ),
            ("flow_hierarchy(web, exclude => 'h')", "0.4545454545454546"),
            (
                "flow_hierarchy(web, weight => w, exclude => 'h')",
                "0.36111111111111116",
            ),
            (
                "reaching_centrality(web, exclude => 'h')",
                "0.857142857143 0.714285714286 0.714285714286 0.714285714286 0.285714285714 \
                 0.142857142857 0.142857142857 0",
            ),
            (
                "global_reaching_centrality(web, exclude => 'h')",
                "0.4693877551020407",
            ),
            // Edges alone: without d -> b and g -> f only e -> e is a cycle.
            (
                "flow_hierarchy(web, exclude_edges => (SELECT src, dst FROM links \
                 WHERE src = 'g' OR src = 'd' AND dst = 'b'))",
                "0.9166666666666666",
            ),
        ],
    )
    .await;
    assert_eq!(take(&said), [""; 0]);
}

/// Each month's rows on their own. NetworkX has no levels for the second
/// month, whose e has only its self-loop; the others' are by hand.
#[tokio::test]
async fn partition_runs_once_per_value() {
    let (ctx, said) = session().await;
    for (function, want) in [
        (
            "trophic_level",
            "0 1 0 2 0 2 0 3 0 3 0 1 0 2 0 1 1 2 1 2 1 3 1 1 1 NULL 1 NULL 1 1 1 1",
        ),
        (
            "reaching_centrality",
            "0 0.571428571429 0 0 0 0.285714285714 0 0.142857142857 0 0 0 0.142857142857 0 0 \
             0 0.285714285714 1 0.142857142857 1 0.142857142857 1 0 1 0.285714285714 \
             1 0.142857142857 1 0 1 0.142857142857 1 0.285714285714",
        ),
    ] {
        let sql = format!(
            "SELECT month, {function} FROM {function}(web, partition => month) ORDER BY month, id"
        );
        close(&ctx, &sql, want).await;
    }
    take(&said);
    for (function, want) in [
        ("trophic_incoherence", "0 0.5345224838248488 1 0"),
        ("flow_hierarchy", "0 1 1 0.8571428571428572"),
        (
            "global_reaching_centrality",
            "0 0.4489795918367347 1 0.16326530612244897",
        ),
    ] {
        let sql = format!(
            "SELECT month, {function} FROM {function}(web, partition => month) ORDER BY month"
        );
        close(&ctx, &sql, want).await;
    }
    assert_eq!(take(&said), [""; 0]);
}

/// A cycle nothing enters: NetworkX raises, and here its nodes and those
/// after them are NULL, with a notice.
#[tokio::test]
async fn a_node_with_no_level_is_null_and_said() {
    let (ctx, said) = session().await;
    // Without a and h, nothing enters b, c, d.
    check(
        &ctx,
        &[
            (
                "trophic_level(web, exclude => ['a', 'h'])",
                "NULL NULL NULL NULL NULL NULL 1",
            ),
            ("trophic_incoherence(web, exclude => ['a', 'h'])", "NULL"),
        ],
    )
    .await;
    assert_eq!(
        take(&said),
        [
            "trophic_level(): 6 of 7 nodes have no trophic level, so its level is NULL there: \
             each is on or after a cycle that no path enters from a node with no incoming edge",
            "trophic_incoherence(): 6 of 7 nodes have no trophic level, so it is NULL: each is \
             on or after a cycle that no path enters from a node with no incoming edge",
        ]
    );
    // An edge of weight 0 is none: without a's, nothing enters the cycle.
    check(
        &ctx,
        &[(
            "trophic_level(web, weight => CASE WHEN src = 'a' THEN 0 ELSE w END)",
            "2 NULL NULL NULL NULL NULL NULL 1 1",
        )],
    )
    .await;
    take(&said);
    // Karate both ways, and one way into it: levels in the hundreds.
    ctx.sql(
        "CREATE VIEW both_ways AS SELECT src, dst FROM ties UNION ALL SELECT dst, src FROM ties \
         UNION ALL SELECT 99, 0",
    )
    .await
    .unwrap();
    let def = GraphDef {
        name: "club".into(),
        edges: EdgeTable::new(TableReference::bare("both_ways"), "src", "dst"),
        vertices: None,
    };
    create_graph(&ctx, def, false, false).await.unwrap();
    close(
        &ctx,
        "SELECT trophic_level FROM trophic_level(club) WHERE id IN (0, 11, 33, 99) ORDER BY id",
        "158 159 178.605077363998 1",
    )
    .await;
    close(
        &ctx,
        "SELECT * FROM trophic_incoherence(club)",
        "13.561331603122513",
    )
    .await;
    assert_eq!(take(&said), [""; 0]);
    // Stopped too soon.
    for function in ["trophic_level", "trophic_incoherence"] {
        rows(
            &ctx,
            &format!("SELECT * FROM {function}(club, max_iter => 1)"),
        )
        .await;
    }
    assert_eq!(
        take(&said),
        [
            "trophic_level() did not converge in 1 iteration (max_iter => 1), so its levels can \
             be far off; pass a larger max_iter, such as max_iter => 10",
            "trophic_incoherence() did not converge in 1 iteration (max_iter => 1), so it can be \
             far off; pass a larger max_iter, such as max_iter => 10",
        ]
    );
}

#[tokio::test]
async fn no_edges() {
    let (ctx, said) = session().await;
    let all = "exclude => (SELECT id FROM pages WHERE id < 'h')";
    check(
        &ctx,
        &[
            (&format!("trophic_level(web, {all})"), "1 1"),
            (&format!("trophic_incoherence(web, {all})"), "NULL"),
            (&format!("flow_hierarchy(web, {all})"), "NULL"),
            (&format!("reaching_centrality(web, {all})"), "0 0"),
            (&format!("global_reaching_centrality(web, {all})"), "0"),
        ],
    )
    .await;
    // Edges that weigh nothing.
    check(&ctx, &[("flow_hierarchy(web, weight => 0.0)", "NULL")]).await;
    assert_eq!(take(&said), [""; 0]);
}

/// A graph with few cycles too large to count exactly by default.
#[tokio::test]
async fn a_large_graph_is_estimated_with_a_notice() {
    let (ctx, said) = session().await;
    // Every node points at two after it: 1.25 million nodes, and half of all
    // pairs are connected.
    ctx.sql(
        "CREATE TABLE steps AS SELECT value AS src, value + 1 + 2 * (value % 7) + k AS dst \
         FROM range(0, 1250000), (VALUES (0), (3)) AS t(k)",
    )
    .await
    .unwrap()
    .collect()
    .await
    .unwrap();
    let def = GraphDef {
        name: "chain".into(),
        edges: EdgeTable::new(TableReference::bare("steps"), "src", "dst"),
        vertices: None,
    };
    create_graph(&ctx, def, false, false).await.unwrap();
    rows(
        &ctx,
        "SELECT global_reaching_centrality FROM global_reaching_centrality(chain)",
    )
    .await;
    let notices = take(&said);
    let estimate: Vec<&String> = notices.iter().filter(|n| n.contains("estimate")).collect();
    assert_eq!(estimate.len(), 1, "{notices:?}");
    assert!(
        estimate[0].starts_with(
            "global_reaching_centrality() is an estimate, from which of 4096 of the 12500"
        ) && estimate[0].contains("pass sample => 1.0 for the exact value"),
        "{estimate:?}"
    );
}

#[tokio::test]
async fn bad_arguments() {
    let (ctx, _) = session().await;
    for (sql, want) in [
        (
            "SELECT * FROM reaching_centrality(web, direction => 'both')",
            "reaching_centrality(direction => 'both') is not supported",
        ),
        (
            "SELECT * FROM reaching_centrality(web, weight => w)",
            "reaching_centrality() has no parameter 'weight'",
        ),
        (
            "SELECT * FROM global_reaching_centrality(web, sample => 0)",
            "global_reaching_centrality(sample =>) must be above 0 and at most 1; got 0",
        ),
        (
            "SELECT * FROM flow_hierarchy(web, weight => -w)",
            "weight expression produced a negative value",
        ),
        (
            "SELECT * FROM algorithms(web, flow_hierarchy())",
            "algorithms(): flow_hierarchy() is a statistic",
        ),
    ] {
        let got = error(&ctx, sql).await;
        assert!(got.starts_with(want), "{sql}:\n{got}");
    }
}
