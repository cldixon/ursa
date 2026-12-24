//! Algorithms round 9 in SQL, two-mode graphs (URSA-186):
//! `bipartite_projection`, `bipartite_sets` and `max_matching`.
//!
//! Expected values are literals from NetworkX 3.7 on the same rows, read as
//! `nx.Graph(rows)`: the four projections of the Davis southern women graph
//! (`nx.davis_southern_women_graph()`, the women by first name) onto each
//! side, and the sizes of `nx.bipartite.hopcroft_karp_matching`. A colouring
//! and a matching, of which several can be right, are also checked for what
//! makes them right.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use datafusion::arrow::array::AsArray;
use datafusion::arrow::compute::cast;
use datafusion::arrow::datatypes::DataType;
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{registry_of, EdgeTable, GraphDef};
use ursa_engine::{new_session, user_message};

/// Who came to which event: the 89 edges of the Davis graph.
const DAVIS: &[(&str, &[u32])] = &[
    ("Evelyn", &[1, 2, 3, 4, 5, 6, 8, 9]),
    ("Laura", &[1, 2, 3, 5, 6, 7, 8]),
    ("Theresa", &[2, 3, 4, 5, 6, 7, 8, 9]),
    ("Brenda", &[1, 3, 4, 5, 6, 7, 8]),
    ("Charlotte", &[3, 4, 5, 7]),
    ("Frances", &[3, 5, 6, 8]),
    ("Eleanor", &[5, 6, 7, 8]),
    ("Pearl", &[6, 8, 9]),
    ("Ruth", &[5, 7, 8, 9]),
    ("Verne", &[7, 8, 9, 12]),
    ("Myra", &[8, 9, 10, 12]),
    ("Katherina", &[8, 9, 10, 12, 13, 14]),
    ("Sylvia", &[7, 8, 9, 10, 12, 13, 14]),
    ("Nora", &[6, 7, 9, 10, 11, 12, 13, 14]),
    ("Helen", &[7, 8, 10, 11, 12]),
    ("Dorothy", &[8, 9]),
    ("Olivia", &[9, 11]),
    ("Flora", &[9, 11]),
];

/// NetworkX's projections of the Davis graph onto the women, one edge as
/// `a b count jaccard overlap newman`: `weighted_projected_graph`,
/// `overlap_weighted_projected_graph` with `jaccard` True and False, and
/// `collaboration_weighted_projected_graph`, to ten digits.
const WOMEN: &str = "\
    Evelyn Laura 6 0.6666666667 0.8571428571 1.562637363; Evelyn Theresa 7 0.7777777778 0.875 1.486879787; \
    Evelyn Brenda 6 0.6666666667 0.8571428571 1.395970696; Evelyn Charlotte 3 0.3333333333 0.75 0.6761904762; \
    Evelyn Frances 4 0.5 1 0.5626373626; Evelyn Eleanor 3 0.3333333333 0.75 0.3626373626; \
    Evelyn Pearl 3 0.375 1 0.3106893107; Evelyn Ruth 3 0.3333333333 0.75 0.3106893107; \
    Evelyn Verne 2 0.2 0.5 0.1678321678; Evelyn Myra 2 0.2 0.5 0.1678321678; \
    Evelyn Katherina 2 0.1666666667 0.3333333333 0.1678321678; Evelyn Sylvia 2 0.1538461538 0.2857142857 0.1678321678; \
    Evelyn Nora 2 0.1428571429 0.25 0.2337662338; Evelyn Helen 1 0.08333333333 0.2 0.07692307692; \
    Evelyn Dorothy 2 0.25 1 0.1678321678; Evelyn Olivia 1 0.1111111111 0.5 0.09090909091; \
    Evelyn Flora 1 0.1111111111 0.5 0.09090909091; Laura Theresa 6 0.6666666667 0.8571428571 1.173748474; \
    Laura Brenda 6 0.75 0.8571428571 1.173748474; Laura Charlotte 3 0.375 0.75 0.453968254; \
    Laura Frances 4 0.5714285714 1 0.5626373626; Laura Eleanor 4 0.5714285714 1 0.4737484737; \
    Laura Pearl 2 0.25 0.6666666667 0.2197802198; Laura Ruth 3 0.375 0.75 0.3308913309; \
    Laura Verne 2 0.2222222222 0.5 0.188034188; Laura Myra 1 0.1 0.25 0.07692307692; \
    Laura Katherina 1 0.08333333333 0.1666666667 0.07692307692; Laura Sylvia 2 0.1666666667 0.2857142857 0.188034188; \
    Laura Nora 2 0.1538461538 0.2857142857 0.253968254; Laura Helen 2 0.2 0.4 0.188034188; \
    Laura Dorothy 1 0.125 0.5 0.07692307692; Theresa Brenda 6 0.6666666667 0.8571428571 1.007081807; \
    Theresa Charlotte 4 0.5 1 0.7873015873; Theresa Frances 4 0.5 1 0.5626373626; \
    Theresa Eleanor 4 0.5 1 0.4737484737; Theresa Pearl 3 0.375 1 0.3106893107; \
    Theresa Ruth 4 0.5 1 0.4218004218; Theresa Verne 3 0.3333333333 0.75 0.2789432789; \
    Theresa Myra 2 0.2 0.5 0.1678321678; Theresa Katherina 2 0.1666666667 0.3333333333 0.1678321678; \
    Theresa Sylvia 3 0.25 0.4285714286 0.2789432789; Theresa Nora 3 0.2307692308 0.375 0.3448773449; \
    Theresa Helen 2 0.1818181818 0.4 0.188034188; Theresa Dorothy 2 0.25 1 0.1678321678; \
    Theresa Olivia 1 0.1111111111 0.5 0.09090909091; Theresa Flora 1 0.1111111111 0.5 0.09090909091; \
    Brenda Charlotte 4 0.5714285714 1 0.7873015873; Brenda Frances 4 0.5714285714 1 0.5626373626; \
    Brenda Eleanor 4 0.5714285714 1 0.4737484737; Brenda Pearl 2 0.25 0.6666666667 0.2197802198; \
    Brenda Ruth 3 0.375 0.75 0.3308913309; Brenda Verne 2 0.2222222222 0.5 0.188034188; \
    Brenda Myra 1 0.1 0.25 0.07692307692; Brenda Katherina 1 0.08333333333 0.1666666667 0.07692307692; \
    Brenda Sylvia 2 0.1666666667 0.2857142857 0.188034188; Brenda Nora 2 0.1538461538 0.2857142857 0.253968254; \
    Brenda Helen 2 0.2 0.4 0.188034188; Brenda Dorothy 1 0.125 0.5 0.07692307692; \
    Charlotte Frances 2 0.3333333333 0.5 0.3428571429; Charlotte Eleanor 2 0.3333333333 0.5 0.253968254; \
    Charlotte Ruth 2 0.3333333333 0.5 0.253968254; Charlotte Verne 1 0.1428571429 0.25 0.1111111111; \
    Charlotte Sylvia 1 0.1 0.25 0.1111111111; Charlotte Nora 1 0.09090909091 0.25 0.1111111111; \
    Charlotte Helen 1 0.125 0.25 0.1111111111; Frances Eleanor 3 0.6 0.75 0.3626373626; \
    Frances Pearl 2 0.4 0.6666666667 0.2197802198; Frances Ruth 2 0.3333333333 0.5 0.2197802198; \
    Frances Verne 1 0.1428571429 0.25 0.07692307692; Frances Myra 1 0.1428571429 0.25 0.07692307692; \
    Frances Katherina 1 0.1111111111 0.25 0.07692307692; Frances Sylvia 1 0.1 0.25 0.07692307692; \
    Frances Nora 1 0.09090909091 0.25 0.1428571429; Frances Helen 1 0.125 0.25 0.07692307692; \
    Frances Dorothy 1 0.2 0.5 0.07692307692; Eleanor Pearl 2 0.4 0.6666666667 0.2197802198; \
    Eleanor Ruth 3 0.6 0.75 0.3308913309; Eleanor Verne 2 0.3333333333 0.5 0.188034188; \
    Eleanor Myra 1 0.1428571429 0.25 0.07692307692; Eleanor Katherina 1 0.1111111111 0.25 0.07692307692; \
    Eleanor Sylvia 2 0.2222222222 0.5 0.188034188; Eleanor Nora 2 0.2 0.5 0.253968254; \
    Eleanor Helen 2 0.2857142857 0.5 0.188034188; Eleanor Dorothy 1 0.2 0.5 0.07692307692; \
    Pearl Ruth 2 0.4 0.6666666667 0.1678321678; Pearl Verne 2 0.4 0.6666666667 0.1678321678; \
    Pearl Myra 2 0.4 0.6666666667 0.1678321678; Pearl Katherina 2 0.2857142857 0.6666666667 0.1678321678; \
    Pearl Sylvia 2 0.25 0.6666666667 0.1678321678; Pearl Nora 2 0.2222222222 0.6666666667 0.2337662338; \
    Pearl Helen 1 0.1428571429 0.3333333333 0.07692307692; Pearl Dorothy 2 0.6666666667 1 0.1678321678; \
    Pearl Olivia 1 0.25 0.5 0.09090909091; Pearl Flora 1 0.25 0.5 0.09090909091; \
    Ruth Verne 3 0.6 0.75 0.2789432789; Ruth Myra 2 0.3333333333 0.5 0.1678321678; \
    Ruth Katherina 2 0.25 0.5 0.1678321678; Ruth Sylvia 3 0.375 0.75 0.2789432789; \
    Ruth Nora 2 0.2 0.5 0.202020202; Ruth Helen 2 0.2857142857 0.5 0.188034188; \
    Ruth Dorothy 2 0.5 1 0.1678321678; Ruth Olivia 1 0.2 0.5 0.09090909091; \
    Ruth Flora 1 0.2 0.5 0.09090909091; Verne Myra 3 0.6 0.75 0.3678321678; \
    Verne Katherina 3 0.4285714286 0.75 0.3678321678; Verne Sylvia 4 0.5714285714 1 0.4789432789; \
    Verne Nora 3 0.3333333333 0.75 0.402020202; Verne Helen 3 0.5 0.75 0.388034188; \
    Verne Dorothy 2 0.5 1 0.1678321678; Verne Olivia 1 0.2 0.5 0.09090909091; \
    Verne Flora 1 0.2 0.5 0.09090909091; Myra Katherina 4 0.6666666667 1 0.6178321678; \
    Myra Sylvia 4 0.5714285714 1 0.6178321678; Myra Nora 3 0.3333333333 0.75 0.5409090909; \
    Myra Helen 3 0.5 0.75 0.5269230769; Myra Dorothy 2 0.5 1 0.1678321678; \
    Myra Olivia 1 0.2 0.5 0.09090909091; Myra Flora 1 0.2 0.5 0.09090909091; \
    Katherina Sylvia 6 0.8571428571 1 1.617832168; Katherina Nora 5 0.5555555556 0.8333333333 1.540909091; \
    Katherina Helen 3 0.375 0.6 0.5269230769; Katherina Dorothy 2 0.3333333333 1 0.1678321678; \
    Katherina Olivia 1 0.1428571429 0.5 0.09090909091; Katherina Flora 1 0.1428571429 0.5 0.09090909091; \
    Sylvia Nora 6 0.6666666667 0.8571428571 1.652020202; Sylvia Helen 4 0.5 0.8 0.638034188; \
    Sylvia Dorothy 2 0.2857142857 1 0.1678321678; Sylvia Olivia 1 0.125 0.5 0.09090909091; \
    Sylvia Flora 1 0.125 0.5 0.09090909091; Nora Helen 4 0.4444444444 0.8 0.8944444444; \
    Nora Dorothy 1 0.1111111111 0.5 0.09090909091; Nora Olivia 2 0.25 1 0.4242424242; \
    Nora Flora 2 0.25 1 0.4242424242; Helen Dorothy 1 0.1666666667 0.5 0.07692307692; \
    Helen Olivia 1 0.1666666667 0.5 0.3333333333; Helen Flora 1 0.1666666667 0.5 0.3333333333; \
    Dorothy Olivia 1 0.3333333333 0.5 0.09090909091; Dorothy Flora 1 0.3333333333 0.5 0.09090909091; \
    Olivia Flora 2 1 1 0.4242424242 \
";

/// The same onto the events.
const EVENTS: &str = "\
    E1 E2 2 0.5 0.6666666667 0.3095238095; E1 E3 3 0.5 1 0.4761904762; \
    E1 E4 2 0.4 0.6666666667 0.3095238095; E1 E5 3 0.375 1 0.4761904762; \
    E1 E6 3 0.375 1 0.4761904762; E1 E7 2 0.1818181818 0.6666666667 0.3333333333; \
    E1 E8 3 0.2142857143 1 0.4761904762; E1 E9 1 0.07142857143 0.3333333333 0.1428571429; \
    E2 E3 3 0.5 1 0.4523809524; E2 E4 2 0.4 0.6666666667 0.2857142857; \
    E2 E5 3 0.375 1 0.4523809524; E2 E6 3 0.375 1 0.4523809524; \
    E2 E7 2 0.1818181818 0.6666666667 0.3095238095; E2 E8 3 0.2142857143 1 0.4523809524; \
    E2 E9 2 0.1538461538 0.6666666667 0.2857142857; E3 E4 4 0.6666666667 1 0.7857142857; \
    E3 E5 6 0.75 1 1.285714286; E3 E6 5 0.5555555556 0.8333333333 0.9523809524; \
    E3 E7 4 0.3333333333 0.6666666667 0.8095238095; E3 E8 5 0.3333333333 0.8333333333 0.9523809524; \
    E3 E9 2 0.125 0.3333333333 0.2857142857; E4 E5 4 0.5 1 0.7857142857; \
    E4 E6 3 0.3333333333 0.75 0.4523809524; E4 E7 3 0.2727272727 0.75 0.6428571429; \
    E4 E8 3 0.2 0.75 0.4523809524; E4 E9 2 0.1428571429 0.5 0.2857142857; \
    E5 E6 6 0.6 0.75 1.285714286; E5 E7 6 0.5 0.75 1.476190476; \
    E5 E8 7 0.4666666667 0.875 1.619047619; E5 E9 3 0.1764705882 0.375 0.619047619; \
    E6 E7 5 0.3846153846 0.625 0.9523809524; E6 E8 7 0.4666666667 0.875 1.785714286; \
    E6 E9 4 0.25 0.5 0.9285714286; E6 E10 1 0.08333333333 0.2 0.1428571429; \
    E6 E11 1 0.09090909091 0.25 0.1428571429; E6 E12 1 0.07692307692 0.1666666667 0.1428571429; \
    E6 E13 1 0.1 0.3333333333 0.1428571429; E6 E14 1 0.1 0.3333333333 0.1428571429; \
    E7 E8 8 0.5 0.8 1.892857143; E7 E9 5 0.2941176471 0.5 1.119047619; \
    E7 E10 3 0.25 0.6 0.5595238095; E7 E11 2 0.1666666667 0.5 0.3928571429; \
    E7 E12 4 0.3333333333 0.6666666667 0.8928571429; E7 E13 2 0.1818181818 0.6666666667 0.3095238095; \
    E7 E14 2 0.1818181818 0.6666666667 0.3095238095; E8 E9 9 0.5294117647 0.75 3.152380952; \
    E8 E10 4 0.2666666667 0.8 0.95; E8 E11 1 0.05882352941 0.25 0.25; \
    E8 E12 5 0.3333333333 0.8333333333 1.283333333; E8 E13 2 0.1333333333 0.6666666667 0.3666666667; \
    E8 E14 2 0.1333333333 0.6666666667 0.3666666667; E9 E10 4 0.3076923077 0.8 0.8428571429; \
    E9 E11 3 0.2307692308 0.75 2.142857143; E9 E12 5 0.3846153846 0.8333333333 1.176190476; \
    E9 E13 3 0.25 1 0.5095238095; E9 E14 3 0.25 1 0.5095238095; \
    E10 E11 2 0.2857142857 0.5 0.3928571429; E10 E12 5 0.8333333333 1 1.092857143; \
    E10 E13 3 0.6 1 0.5095238095; E10 E14 3 0.6 1 0.5095238095; \
    E11 E12 2 0.25 0.5 0.3928571429; E11 E13 1 0.1666666667 0.3333333333 0.1428571429; \
    E11 E14 1 0.1666666667 0.3333333333 0.1428571429; E12 E13 3 0.5 1 0.5095238095; \
    E12 E14 3 0.5 1 0.5095238095; E13 E14 3 1 1 0.5095238095 \
";

async fn define(ctx: &SessionContext, graph: &str, sql: &str) {
    let table = format!("{graph}_edges");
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
    let davis: Vec<String> = DAVIS
        .iter()
        .flat_map(|(w, events)| events.iter().map(move |e| format!("('{w}', 'E{e}')")))
        .collect();
    assert_eq!(davis.len(), 89);
    define(
        &ctx,
        "davis",
        &format!("SELECT * FROM (VALUES {}) AS t(src, dst)", davis.join(", ")),
    )
    .await;
    // 41 edges between 34 and 31 nodes, in 24 components.
    define(
        &ctx,
        "sparse",
        "SELECT i AS src, 100 + j AS dst \
         FROM (SELECT value AS i FROM generate_series(0, 59)) \
         CROSS JOIN (SELECT value AS j FROM generate_series(0, 59)) \
         WHERE (i * i * 7 + j * 17 + i * j) % 41 < 2 AND (i + j) % 5 = 0 ORDER BY i, j",
    )
    .await;
    // A square stored any way round, with rows 1 and 4 the same pair, and
    // an edge apart.
    define(
        &ctx,
        "square",
        "SELECT * FROM (VALUES (1, 2), (3, 2), (3, 4), (1, 4), (2, 3), (9, 8)) AS t(src, dst)",
    )
    .await;
    // A triangle 5, 6, 7 behind a path from 1, and an edge apart.
    define(
        &ctx,
        "triangle",
        "SELECT * FROM (VALUES (1, 2), (2, 5), (5, 6), (6, 7), (7, 5), (3, 4)) AS t(src, dst)",
    )
    .await;
    define(
        &ctx,
        "selfish",
        "SELECT * FROM (VALUES (1, 2), (2, 2)) AS t(src, dst)",
    )
    .await;
    let karate = Path::new(env!("CARGO_MANIFEST_DIR")).join("../datasets/karate_edges.csv");
    define(
        &ctx,
        "karate",
        &format!("SELECT * FROM '{}'", karate.display()),
    )
    .await;
    ctx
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

/// `rows`, each as its values with a space between.
async fn lines(ctx: &SessionContext, sql: &str) -> Vec<String> {
    let rows = rows(ctx, sql).await;
    rows.into_iter().map(|r| r.join(" ")).collect()
}

/// The two ends in alphabetical order.
fn pair(a: &str, b: &str) -> (String, String) {
    (a.min(b).to_string(), a.max(b).to_string())
}

#[tokio::test]
async fn projections_match_networkx_on_both_sides() {
    let ctx = session().await;
    for (direction, expected, n) in [("out", WOMEN, 139), ("in", EVENTS, 66)] {
        let want: BTreeMap<(String, String), Vec<f64>> = expected
            .split(';')
            .map(|edge| {
                let f: Vec<&str> = edge.split_whitespace().collect();
                let weights = f[2..].iter().map(|x| x.parse().unwrap()).collect();
                (pair(f[0], f[1]), weights)
            })
            .collect();
        assert_eq!(want.len(), n);
        for (i, metric) in ["count", "jaccard", "overlap", "newman"].iter().enumerate() {
            let sql = format!(
                "SELECT * FROM bipartite_projection(davis, metric => '{metric}', direction => \
                 '{direction}')"
            );
            let got = rows(&ctx, &sql).await;
            assert_eq!(got.len(), n, "{sql}");
            let mut seen = BTreeSet::new();
            for r in got {
                let key = pair(&r[0], &r[1]);
                let weights = &want[&key];
                let weight: f64 = r[2].parse().unwrap();
                assert!((weight - weights[i]).abs() < 1e-9, "{sql}: {r:?}");
                assert_eq!(r[3].parse::<f64>().unwrap(), weights[0], "{sql}: {r:?}");
                assert!(seen.insert(key), "{sql}: {r:?} twice");
            }
        }
    }
}

#[tokio::test]
async fn projection_defaults_order_and_bounds() {
    let ctx = session().await;
    let all = lines(&ctx, "SELECT * FROM bipartite_projection(davis)").await;
    assert_eq!(
        all,
        lines(
            &ctx,
            "SELECT * FROM bipartite_projection(davis, metric => 'count', min_shared => 1, \
             degree_cutoff => NULL, direction => 'out')"
        )
        .await
    );
    // Each pair once, by src then dst in the graph's node order.
    let order: BTreeMap<String, usize> = lines(&ctx, "SELECT id FROM bipartite_sets(davis)")
        .await
        .into_iter()
        .enumerate()
        .map(|(i, id)| (id, i))
        .collect();
    let places: Vec<(usize, usize)> = all
        .iter()
        .map(|l| {
            let f: Vec<&str> = l.split(' ').collect();
            (order[f[0]], order[f[1]])
        })
        .collect();
    assert!(places.iter().all(|(a, b)| a < b));
    assert!(places.windows(2).all(|w| w[0] < w[1]));
    // min_shared is a filter on shared: 46 pairs of women share three events.
    let three = lines(
        &ctx,
        "SELECT * FROM bipartite_projection(davis, min_shared => 3)",
    )
    .await;
    assert_eq!(three.len(), 46);
    let filtered = lines(
        &ctx,
        "SELECT * FROM bipartite_projection(davis) WHERE shared >= 3",
    )
    .await;
    assert_eq!(three, filtered);
    // Pairs with an event of at most six women in common, whose counts are
    // still of every event.
    let small: BTreeSet<(String, String)> = {
        let mut guests: BTreeMap<u32, Vec<&str>> = BTreeMap::new();
        for (w, events) in DAVIS {
            for e in *events {
                guests.entry(*e).or_default().push(w);
            }
        }
        guests
            .values()
            .filter(|g| g.len() <= 6)
            .flat_map(|g| g.iter().flat_map(|a| g.iter().map(move |b| (a, b))))
            .filter(|(a, b)| a != b)
            .map(|(a, b)| pair(a, b))
            .collect()
    };
    let cut = lines(
        &ctx,
        "SELECT * FROM bipartite_projection(davis, degree_cutoff => 6)",
    )
    .await;
    let kept: Vec<String> = all
        .iter()
        .filter(|l| {
            let f: Vec<&str> = l.split(' ').collect();
            small.contains(&pair(f[0], f[1]))
        })
        .cloned()
        .collect();
    assert!(!kept.is_empty() && kept.len() < all.len());
    assert_eq!(cut, kept);
}

/// The result is an edge table: a graph over a view of it, and an algorithm
/// on that.
#[tokio::test]
async fn a_projection_is_a_graph() {
    let ctx = session().await;
    ctx.sql("CREATE VIEW met AS SELECT * FROM bipartite_projection(davis)")
        .await
        .unwrap()
        .collect()
        .await
        .unwrap();
    registry_of(&ctx).put(GraphDef {
        name: "women".into(),
        edges: EdgeTable::new(TableReference::bare("met"), "src", "dst"),
        vertices: None,
    });
    // NetworkX: dict(P.degree(weight='weight')).
    assert_eq!(
        lines(
            &ctx,
            "SELECT id, strength FROM strength(women, weight => weight, direction => 'both') \
             ORDER BY strength DESC, id LIMIT 3"
        )
        .await,
        ["Theresa 57.0", "Evelyn 50.0", "Brenda 46.0"]
    );
}

#[tokio::test]
async fn sides_of_a_two_mode_graph() {
    let ctx = session().await;
    // The first node, a woman or an event, is on side 0; the graph is
    // connected, so one side is the women.
    let sides = rows(&ctx, "SELECT * FROM bipartite_sets(davis)").await;
    assert_eq!(sides.len(), 32);
    assert_eq!(sides[0][1], "0");
    let women: BTreeSet<&str> = DAVIS.iter().map(|(w, _)| *w).collect();
    let of_women = &sides
        .iter()
        .find(|r| women.contains(r[0].as_str()))
        .unwrap()[1];
    for r in &sides {
        assert_eq!(women.contains(r[0].as_str()), r[1] == *of_women, "{r:?}");
    }
    // Node order is the order of the edge table, so 9 comes before 8.
    assert_eq!(
        lines(&ctx, "SELECT * FROM bipartite_sets(square) ORDER BY id").await,
        ["1 0", "2 1", "3 0", "4 1", "8 1", "9 0"]
    );
    // Many components: every edge joins the sides, and the first node of
    // each component is on side 0.
    let across = "SELECT count(*) FROM sparse_edges e JOIN bipartite_sets(sparse) a ON a.id = \
                  e.src JOIN bipartite_sets(sparse) b ON b.id = e.dst WHERE a.side + b.side = 1";
    assert_eq!(lines(&ctx, across).await, ["41"]);
    let component: BTreeMap<String, String> = rows(
        &ctx,
        "SELECT id, connected_components FROM connected_components(sparse)",
    )
    .await
    .into_iter()
    .map(|r| (r[0].clone(), r[1].clone()))
    .collect();
    let mut seen = BTreeSet::new();
    for r in rows(&ctx, "SELECT * FROM bipartite_sets(sparse)").await {
        if seen.insert(&component[&r[0]]) {
            assert_eq!(r[1], "0", "{r:?}");
        }
    }
    assert_eq!(seen.len(), 24);
}

#[tokio::test]
async fn a_graph_that_is_not_bipartite_is_an_error() {
    let ctx = session().await;
    let text = |f: &str, node: &str| {
        format!(
            "{f}(): the graph is not bipartite: {node} is on a cycle of an odd number of edges, \
             so the nodes do not split into two sides with every edge between them"
        )
    };
    for f in ["bipartite_sets", "max_matching"] {
        for (graph, node) in [("karate", "1"), ("triangle", "6"), ("selfish", "2")] {
            let sql = format!("SELECT * FROM {f}({graph})");
            assert_eq!(error(&ctx, &sql).await, text(f, node), "{sql}");
        }
        // Without the odd cycle there is an answer.
        for sql in [
            format!("SELECT * FROM {f}(triangle, exclude => 7)"),
            format!("SELECT * FROM {f}(triangle, exclude_edges => (SELECT 7 AS a, 5 AS b))"),
            format!("SELECT * FROM {f}(selfish, exclude_edges => (SELECT 2 AS a, 2 AS b))"),
        ] {
            assert!(!rows(&ctx, &sql).await.is_empty(), "{sql}");
        }
    }
    // A projection asks for no sides, so it runs on any graph.
    assert_eq!(
        lines(&ctx, "SELECT * FROM bipartite_projection(triangle)").await,
        ["2 7 1.0 1"]
    );
}

#[tokio::test]
async fn matchings_are_valid_and_as_large_as_networkx() {
    let ctx = session().await;
    for (graph, size) in [("davis", 14), ("sparse", 27), ("square", 3)] {
        let table = rows(&ctx, &format!("SELECT src, dst FROM {graph}_edges")).await;
        let found = rows(&ctx, &format!("SELECT * FROM max_matching({graph})")).await;
        assert_eq!(found.len(), size, "{graph}");
        let mut ends = BTreeSet::new();
        let mut last = None;
        for r in &found {
            // The row it names is the edge.
            let edge: usize = r[2].parse().unwrap();
            assert_eq!(table[edge], r[..2], "{graph}");
            assert!(ends.insert(r[0].clone()) && ends.insert(r[1].clone()));
            assert!(last < Some(edge), "{graph}: not in edge order");
            last = Some(edge);
        }
        let again = rows(&ctx, &format!("SELECT * FROM max_matching({graph})")).await;
        assert_eq!(again, found);
    }
}

#[tokio::test]
async fn what_if_leaves_nodes_and_edges_out() {
    let ctx = session().await;
    // Without node 2, 1 - 4 - 3 is a path: an excluded node has no row, and
    // one edge of the two can be matched.
    assert_eq!(
        lines(
            &ctx,
            "SELECT * FROM bipartite_sets(square, exclude => 2) ORDER BY id"
        )
        .await,
        ["1 0", "3 0", "4 1", "8 1", "9 0"]
    );
    assert_eq!(
        lines(&ctx, "SELECT * FROM max_matching(square, exclude => 2)")
            .await
            .len(),
        2
    );
    assert_eq!(
        lines(
            &ctx,
            "SELECT * FROM bipartite_projection(davis, direction => 'in', exclude => (SELECT \
             DISTINCT src FROM davis_edges WHERE src <> 'Olivia'))"
        )
        .await
        .len(),
        1
    );
}

#[tokio::test]
async fn bad_arguments_say_what_to_use() {
    let ctx = session().await;
    for (call, want) in [
        (
            "metric => 'cosine'",
            "bipartite_projection(metric => 'cosine') is not supported; use one of 'count', \
             'jaccard', 'overlap', 'newman'",
        ),
        (
            "min_shared => 0",
            "bipartite_projection(min_shared =>) must be at least 1; got 0",
        ),
        (
            "degree_cutoff => 0",
            "bipartite_projection(degree_cutoff =>) must be at least 1; got 0",
        ),
        (
            "direction => 'both'",
            "bipartite_projection(direction => 'both') is not supported; use one of 'out', 'in'",
        ),
    ] {
        let sql = format!("SELECT * FROM bipartite_projection(davis, {call})");
        assert_eq!(error(&ctx, &sql).await, want);
    }
}
