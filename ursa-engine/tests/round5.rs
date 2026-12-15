//! Algorithms round 5 in SQL: `strength`, `eigenvector`, `katz`,
//! `robustness`, `transitivity` and `assortativity`, against NetworkX.
//!
//! Every expected value is a literal produced by NetworkX 3.7 on the same
//! rows, as its comment says: `G = nx.DiGraph(rows)` and `U = nx.Graph(G)`.
//! The power iterations are run to a tight `tol` on both sides, NetworkX's
//! scaled by the node count (`tol=1e-14 / n`), Ursa's as given. The
//! robustness curves are by brute force: remove the nodes in order, and
//! take the largest of `nx.connected_components` after each removal.

use std::path::Path;

use datafusion::arrow::util::pretty::pretty_format_batches;
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{registry_of, EdgeTable, GraphDef};
use ursa_engine::{new_session, user_message};

async fn karate() -> SessionContext {
    let ctx = new_session();
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../datasets/karate_edges.csv");
    ctx.sql(&format!(
        "CREATE VIEW ties AS SELECT * FROM '{}'",
        path.display()
    ))
    .await
    .unwrap();
    registry_of(&ctx).put(GraphDef {
        name: "karate".into(),
        edges: EdgeTable::new(TableReference::bare("ties"), "src", "dst"),
        vertices: None,
    });
    ctx
}

/// A weighted directed graph with string ids: A, B and C strongly connected,
/// and D pointing into A only.
async fn weighted() -> SessionContext {
    let ctx = new_session();
    ctx.sql(
        "CREATE VIEW flows AS SELECT * FROM (VALUES ('A', 'B', 3.0), ('B', 'C', 1.0), \
         ('C', 'A', 2.0), ('A', 'C', 1.0), ('C', 'B', 4.0), ('B', 'A', 1.0), ('D', 'A', 2.0)) \
         AS t(src, dst, w)",
    )
    .await
    .unwrap();
    registry_of(&ctx).put(GraphDef {
        name: "flows".into(),
        edges: EdgeTable::new(TableReference::bare("flows"), "src", "dst"),
        vertices: None,
    });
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

/// `(id, value)` pairs of a one-value query, as strings and numbers.
async fn values(ctx: &SessionContext, sql: &str) -> Vec<(String, f64)> {
    use datafusion::arrow::array::{Array, AsArray};
    use datafusion::arrow::datatypes::{DataType, Float64Type, Int64Type};
    let batches = ctx.sql(sql).await.unwrap().collect().await.unwrap();
    let mut out = Vec::new();
    for b in batches {
        let ids = b.column(0);
        let vals = datafusion::arrow::compute::cast(b.column(1), &DataType::Float64).unwrap();
        let vals = vals.as_primitive::<Float64Type>();
        for i in 0..b.num_rows() {
            let id = match ids.data_type() {
                DataType::Int64 => ids.as_primitive::<Int64Type>().value(i).to_string(),
                _ => datafusion::arrow::compute::cast(ids, &DataType::Utf8)
                    .unwrap()
                    .as_string::<i32>()
                    .value(i)
                    .to_string(),
            };
            assert!(!vals.is_null(i));
            out.push((id, vals.value(i)));
        }
    }
    out
}

fn assert_close(got: &[(String, f64)], want: &[(&str, f64)], eps: f64) {
    assert_eq!(got.len(), want.len(), "{got:?}");
    for ((id, g), (wid, w)) in got.iter().zip(want) {
        assert_eq!(id, wid);
        assert!((g - w).abs() <= eps, "{id}: {g} vs {w}");
    }
}

#[tokio::test]
async fn transitivity_and_triangles_on_karate() {
    let ctx = karate().await;
    // nx.transitivity(U) == 0.2556818181818182; sum(nx.triangles(U).values()) // 3 == 45.
    assert_eq!(
        table(
            &ctx,
            "SELECT round(transitivity, 12) AS t, triangles FROM transitivity(karate)"
        )
        .await,
        "\
+----------------+-----------+
| t              | triangles |
+----------------+-----------+
| 0.255681818182 | 45        |
+----------------+-----------+"
    );
    // The triangle count is an integer, not a decimal (URSA-151).
    assert_eq!(
        table(
            &ctx,
            "SELECT arrow_typeof(triangles) AS ty FROM transitivity(karate)"
        )
        .await,
        "\
+-------+
| ty    |
+-------+
| Int64 |
+-------+"
    );
}

#[tokio::test]
async fn assortativity_matches_networkx() {
    let ctx = karate().await;
    // nx.degree_assortativity_coefficient(U) == -0.47561309768461413;
    // nx.degree_assortativity_coefficient(G) == -0.5687686833898793.
    let both = values(
        &ctx,
        "SELECT 'both', assortativity FROM assortativity(karate, direction => 'both')",
    )
    .await;
    assert_close(&both, &[("both", -0.47561309768461413)], 1e-12);
    let out = values(
        &ctx,
        "SELECT 'out', assortativity FROM assortativity(karate)",
    )
    .await;
    assert_close(&out, &[("out", -0.5687686833898793)], 1e-12);
    let ctx = weighted().await;
    // nx.degree_assortativity_coefficient(G) == -0.4714045207910292.
    let out = values(
        &ctx,
        "SELECT 'out', assortativity FROM assortativity(flows)",
    )
    .await;
    assert_close(&out, &[("out", -0.4714045207910292)], 1e-12);
    assert!(error(
        &ctx,
        "SELECT * FROM assortativity(flows, direction => 'in')"
    )
    .await
    .contains("'out', 'both'"),);
}

#[tokio::test]
async fn assortativity_is_null_when_undefined() {
    let ctx = new_session();
    ctx.sql("CREATE VIEW ring AS SELECT * FROM (VALUES (1, 2), (2, 3), (3, 1)) AS t(src, dst)")
        .await
        .unwrap();
    registry_of(&ctx).put(GraphDef {
        name: "ring".into(),
        edges: EdgeTable::new(TableReference::bare("ring"), "src", "dst"),
        vertices: None,
    });
    // Every end has degree 1 (or 2): no variance, NaN in NetworkX.
    assert_eq!(
        table(
            &ctx,
            "SELECT assortativity IS NULL AS undefined FROM assortativity(ring, direction => 'both')"
        )
        .await,
        "\
+-----------+
| undefined |
+-----------+
| true      |
+-----------+"
    );
}

#[tokio::test]
async fn eigenvector_and_katz_on_karate() {
    let ctx = karate().await;
    // nx.eigenvector_centrality(U, tol=1e-14 / 34), the five highest.
    let got = values(
        &ctx,
        "SELECT id, eigenvector FROM eigenvector(karate, direction => 'both', tol => 1e-14) \
         ORDER BY eigenvector DESC LIMIT 5",
    )
    .await;
    assert_close(
        &got,
        &[
            ("33", 0.37336347029148514),
            ("0", 0.35549144452456444),
            ("2", 0.3171925044864309),
            ("32", 0.308644219791049),
            ("1", 0.2659599195524902),
        ],
        1e-10,
    );
    // nx.katz_centrality(U, alpha=0.1, tol=1e-14 / 34), the five highest.
    let got = values(
        &ctx,
        "SELECT id, katz FROM katz(karate, direction => 'both', tol => 1e-14) \
         ORDER BY katz DESC LIMIT 5",
    )
    .await;
    assert_close(
        &got,
        &[
            ("33", 0.3314064273997825),
            ("0", 0.32132462191241123),
            ("32", 0.27508516748505335),
            ("2", 0.26576591973677494),
            ("1", 0.23548427483304848),
        ],
        1e-10,
    );
}

#[tokio::test]
async fn weighted_directed_centralities_match_networkx() {
    let ctx = weighted().await;
    // nx.eigenvector_centrality(G, weight='weight', tol=1e-14 / 4).
    let got = values(
        &ctx,
        "SELECT id, eigenvector FROM eigenvector(flows, weight => w, tol => 1e-14) ORDER BY id",
    )
    .await;
    assert_close(
        &got,
        &[
            ("A", 0.4487271698239038),
            ("B", 0.8151113697544952),
            ("C", 0.36638419993059196),
            ("D", 0.0),
        ],
        1e-10,
    );
    // nx.katz_centrality(G, alpha=0.1, weight='weight', tol=1e-14 / 4).
    let got = values(
        &ctx,
        "SELECT id, katz FROM katz(flows, weight => w, tol => 1e-14) ORDER BY id",
    )
    .await;
    assert_close(
        &got,
        &[
            ("A", 0.5332763078697895),
            ("B", 0.6517821540630759),
            ("C", 0.4359322199253041),
            ("D", 0.3174263737320177),
        ],
        1e-10,
    );
    // G.in_degree(weight='weight') and G.out_degree(weight='weight').
    let got = values(
        &ctx,
        "SELECT id, strength FROM strength(flows, weight => w, direction => 'in') ORDER BY id",
    )
    .await;
    assert_close(&got, &[("A", 5.0), ("B", 7.0), ("C", 2.0), ("D", 0.0)], 0.0);
    let got = values(
        &ctx,
        "SELECT id, strength FROM strength(flows, weight => w) ORDER BY id",
    )
    .await;
    assert_close(&got, &[("A", 4.0), ("B", 2.0), ("C", 6.0), ("D", 2.0)], 0.0);
    // Unweighted, strength is the degree.
    assert_eq!(
        table(
            &ctx,
            "SELECT count(*) AS differ FROM strength(flows, direction => 'both') s \
             JOIN degree(flows, direction => 'both') d USING (id) WHERE s.strength <> d.degree"
        )
        .await,
        "\
+--------+
| differ |
+--------+
| 0      |
+--------+"
    );
}

#[tokio::test]
async fn a_divergent_katz_says_so() {
    use std::sync::{Arc, Mutex};
    let ctx = karate().await;
    let notices = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&notices);
    ursa_engine::notices::set_sink(
        &ctx.state(),
        Some(Arc::new(move |line: &str| {
            sink.lock().unwrap().push(line.to_string())
        })),
    );
    // The largest eigenvalue of U is about 6.7, so alpha 0.5 diverges.
    table(
        &ctx,
        "SELECT count(*) FROM katz(karate, alpha => 0.5, direction => 'both')",
    )
    .await;
    let said = notices.lock().unwrap().join("\n");
    assert!(
        said.contains("katz() did not converge in 1000 iterations"),
        "{said}"
    );
    assert!(said.contains("smaller alpha"), "{said}");
}

#[tokio::test]
async fn robustness_curves_on_karate() {
    let ctx = karate().await;
    // Degree order, ties by first appearance: 33, 0, 32, 2, 1, ...; the
    // largest piece after each: 33, 26, 20, 10, 8.
    assert_eq!(
        table(
            &ctx,
            "SELECT id, removed, largest_component FROM robustness(karate) \
             WHERE removed <= 5 ORDER BY removed"
        )
        .await,
        "\
+----+---------+-------------------+
| id | removed | largest_component |
+----+---------+-------------------+
| 33 | 1       | 33                |
| 0  | 2       | 26                |
| 32 | 3       | 20                |
| 2  | 4       | 10                |
| 1  | 5       | 8                 |
+----+---------+-------------------+"
    );
    // The robustness index: the sum of the curve is 166 static, 158
    // adaptive (degrees counted again: 1 goes before 2).
    assert_eq!(
        table(
            &ctx,
            "SELECT (SELECT sum(largest_component) FROM robustness(karate)) AS static, \
             (SELECT sum(largest_component) FROM robustness(karate, order => 'adaptive')) \
             AS adaptive"
        )
        .await,
        "\
+--------+----------+
| static | adaptive |
+--------+----------+
| 166    | 158      |
+--------+----------+"
    );
    assert_eq!(
        table(
            &ctx,
            "SELECT id, largest_component FROM robustness(karate, order => 'adaptive') \
             WHERE removed BETWEEN 4 AND 5 ORDER BY removed"
        )
        .await,
        "\
+----+-------------------+
| id | largest_component |
+----+-------------------+
| 1  | 16                |
| 2  | 8                 |
+----+-------------------+"
    );
}

#[tokio::test]
async fn robustness_by_node_scores() {
    let ctx = karate().await;
    // Removing by PageRank: the scores' order is the removal order.
    assert_eq!(
        table(
            &ctx,
            "SELECT count(*) AS out_of_order FROM robustness(karate, values => \
             (SELECT id, pagerank FROM pagerank(karate, direction => 'both'))) r \
             JOIN (SELECT id, row_number() OVER (ORDER BY pagerank DESC, id) AS k \
                   FROM pagerank(karate, direction => 'both')) p USING (id) \
             WHERE r.removed <> p.k"
        )
        .await,
        "\
+--------------+
| out_of_order |
+--------------+
| 0            |
+--------------+"
    );
    // A node with no score goes last.
    assert_eq!(
        table(
            &ctx,
            "SELECT id, removed FROM robustness(karate, values => (SELECT 5 AS id, 1.0 AS v)) \
             WHERE removed IN (1, 2) ORDER BY removed"
        )
        .await,
        "\
+----+---------+
| id | removed |
+----+---------+
| 5  | 1       |
| 0  | 2       |
+----+---------+"
    );
    assert!(error(
        &ctx,
        "SELECT * FROM robustness(karate, values => (SELECT 5 AS id, 'x' AS v))"
    )
    .await
    .contains("node scores must be numbers"));
}

#[tokio::test]
async fn round5_functions_take_exclude() {
    let ctx = karate().await;
    // Without the instructor (0) and the president (33), the club's
    // transitivity: nx.transitivity(U.subgraph(set(U) - {0, 33})).
    let got = values(
        &ctx,
        "SELECT 'x', transitivity FROM transitivity(karate, exclude => [0, 33])",
    )
    .await;
    assert_close(&got, &[("x", 0.2057142857142857)], 1e-12);
}
