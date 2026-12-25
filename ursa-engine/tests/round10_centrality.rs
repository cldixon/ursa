//! Algorithms round 10 in SQL, centrality options (URSA-192):
//! `betweenness_subset`, `edge_betweenness_subset` and `group_betweenness`;
//! `normalized =>` on `degree`, `betweenness` and `edge_betweenness`, and
//! `endpoints =>` on `betweenness`; weighted seeds for
//! `personalized_pagerank`.
//!
//! Expected values are literals from NetworkX 3.7 on the same rows, to twelve
//! digits: karate read as `U = nx.Graph(rows)`, and `flows`, twelve weighted
//! rows between seven nodes with ties and cycles, as `G = nx.DiGraph(rows)`
//! and, for direction 'both', `U = G.to_undirected()`. Scores are in the order
//! of the node ids, and edge scores in the order of the rows.

use std::path::Path;

use datafusion::arrow::array::AsArray;
use datafusion::arrow::compute::cast;
use datafusion::arrow::datatypes::{DataType, Float64Type};
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{registry_of, EdgeTable, GraphDef};
use ursa_engine::{new_session, user_message};

/// `S` and `T` on karate; 0 is in both.
const KARATE_SETS: &str = "source => [0, 5, 6, 16], target => [24, 25, 31, 33, 0]";

/// `nx.betweenness_centrality_subset(U, S, T)`.
const KARATE_SUBSET: &str = "\
    6 0 0 0 0 1.25 1.25 0 0.5 0 0 0 0 0.5 0 0 0 0 0 0.5 0 0 0 0 0 0 0 0 0 0 0 4.5 0 0";

/// `nx.betweenness_centrality_subset(G, S, T)`.
const KARATE_SUBSET_OUT: &str = "\
    0 0 0 0 0 0 0 0 0.25 0 0 0 0 0.25 0 0 0 0 0 0.25 0 0 0 0 0 0 0 0 0 0 0 0.25 0 0";

/// `nx.edge_betweenness_centrality_subset(U, S, T)`.
const KARATE_EDGES_SUBSET: &str = "\
    0 0 0 0 3.75 3.75 0 0.5 0 0 0 0.5 0 0.5 0 6.5 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 \
    0 0 0 0 1.25 1.25 0 0 0.5 0 0.5 0 0 0 0 0 0 0.5 0 0 0 0 0 0 0 0 0 0 0 2 2 0 0 0 0 0 \
    0 0 0 0 0 0.5 0";

/// `nx.betweenness_centrality(U)`.
const KARATE_NORMALIZED: &str = "\
    0.437635281385 0.0539366883117 0.143656806157 0.0119092712843 0.000631313131313 \
    0.0299873737374 0.0299873737374 0 0.0559268278018 0.000847763347763 \
    0.000631313131313 0 0 0.0458633958634 0 0 0 0 0 0.0324750481 0 0 0 0.0176136363636 \
    0.0022095959596 0.00384048821549 0 0.0223334535835 0.00179473304473 0.00292207792208 \
    0.014411976912 0.138275613276 0.145247113997 0.30407497595";

/// `nx.betweenness_centrality(U, endpoints=True)`.
const KARATE_ENDPOINTS: &str = "\
    0.470715558951 0.109587471352 0.194029935206 0.0700322553264 0.0594177064765 \
    0.0870469399881 0.0870469399881 0.0588235294118 0.111460543813 0.0596214243273 \
    0.0594177064765 0.0588235294118 0.0588235294118 0.10198907846 0.0588235294118 \
    0.0588235294118 0.0588235294118 0.0588235294118 0.0588235294118 0.0893882805648 \
    0.0588235294118 0.0588235294118 0.0588235294118 0.0754010695187 0.0609031491384 \
    0.0624381065558 0.0588235294118 0.0798432504315 0.0605126899245 0.0615737203972 \
    0.072387742976 0.188965283083 0.195526695527 0.345011742071";

/// `nx.edge_betweenness_centrality(U)`.
const KARATE_EDGES_NORMALIZED: &str = "\
    0.0252525252525 0.0777876807289 0.0204991087344 0.0522875816993 0.0781342840166 \
    0.0781342840166 0.0228206434089 0.0742395948278 0.0522875816993 0.0588235294118 \
    0.0465240641711 0.0423718982543 0.0401239283592 0.0459369606428 0.0401239283592 \
    0.127259994907 0.0232323232323 0.00772430184195 0.00742296918768 0.0124055682879 \
    0.0186996010525 0.0146337322808 0.0186996010525 0.0322807911043 0.0224301841949 \
    0.0252143281555 0.00917579152873 0.0308038366862 0.00763093116034 0.0411920323685 \
    0.0227824463119 0.0689867866338 0.00336558865971 0.0122994652406 0.0149223325694 \
    0.00475341651812 0.00297088532383 0.00297088532383 0.00475341651812 0.0294117647059 \
    0.0294117647059 0.00980392156863 0.0304416716181 0.0404365786719 0.0296154825567 \
    0.0678238972357 0.0240839770252 0.0347395523866 0.0240839770252 0.0347395523866 \
    0.0240839770252 0.0347395523866 0.0593823387941 0.0240839770252 0.0347395523866 \
    0.0240839770252 0.0347395523866 0.0197761933056 0.0105367399485 0.00665478312537 \
    0.0223410576352 0.032669835611 0.00421865715983 0.0186571598336 0.0401069518717 \
    0.0420578332343 0.00453272217978 0.054290807232 0.0304770393006 0.0148544266191 \
    0.0245649775062 0.0233285233285 0.0298078827491 0.0170528817588 0.0268143621085 \
    0.0414339473163 0.0533938828056 0.00822510822511";

/// `nx.degree_centrality(U)`.
const KARATE_DEGREE: &str = "\
    0.484848484848 0.272727272727 0.30303030303 0.181818181818 0.0909090909091 \
    0.121212121212 0.121212121212 0.121212121212 0.151515151515 0.0606060606061 \
    0.0909090909091 0.030303030303 0.0606060606061 0.151515151515 0.0606060606061 \
    0.0606060606061 0.0606060606061 0.0606060606061 0.0606060606061 0.0909090909091 \
    0.0606060606061 0.0606060606061 0.0606060606061 0.151515151515 0.0909090909091 \
    0.0909090909091 0.0606060606061 0.121212121212 0.0909090909091 0.121212121212 \
    0.121212121212 0.181818181818 0.363636363636 0.515151515152";

/// `nx.pagerank(U, personalization={0: 3, 33: 1, 5: 0.5}, tol=1e-15)`.
const KARATE_PAGERANK: &str = "\
    0.205075156077 0.0545391151758 0.0505371354863 0.037911973972 0.0273645290924 \
    0.0521614880247 0.0378625093803 0.0257120535956 0.0269334117072 0.00913738346353 \
    0.0297322171147 0.0108946176666 0.016265480646 0.0305537805428 0.00797987487368 \
    0.00797987487368 0.0191300994486 0.0160455340998 0.00797987487368 0.0208872610471 \
    0.00797987487368 0.0160455340998 0.00797987487368 0.016872673684 0.00986156796261 \
    0.00964602507873 0.0078565174246 0.0147998489125 0.0131209430933 0.0141872493054 \
    0.0177094712972 0.0281192444451 0.0443032648444 0.096834538944";

async fn define(ctx: &SessionContext, graph: &str, sql: &str) {
    let table = format!("{graph}_rows");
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
        &format!("SELECT * FROM '{}'", karate.display()),
    )
    .await;
    define(
        &ctx,
        "flows",
        "SELECT * FROM (VALUES ('A', 'B', 2.0), ('B', 'C', 1.0), ('A', 'C', 3.0), \
         ('C', 'D', 1.0), ('B', 'D', 2.0), ('D', 'E', 2.0), ('C', 'E', 4.0), ('E', 'A', 1.0), \
         ('D', 'F', 3.0), ('F', 'E', 1.0), ('E', 'G', 1.0), ('B', 'G', 5.0)) AS t(src, dst, w)",
    )
    .await;
    // Three shortest paths from 0 to 4, two through 3 and one through 5; a
    // pair of parallel rows, a self-loop, and 8 -> 9 on their own.
    define(
        &ctx,
        "odd",
        "SELECT * FROM (VALUES (0, 1), (0, 2), (1, 3), (2, 3), (1, 5), (3, 4), (5, 4), (4, 6), \
         (6, 7), (6, 7), (4, 4), (8, 9)) AS t(src, dst)",
    )
    .await;
    ctx
}

async fn error(ctx: &SessionContext, sql: &str) -> String {
    let run = async { ctx.sql(sql).await?.collect().await };
    match run.await {
        Ok(_) => panic!("{sql} should have failed"),
        Err(e) => user_message(&e),
    }
}

/// The one column of a query's rows, as numbers.
async fn numbers(ctx: &SessionContext, sql: &str) -> Vec<f64> {
    let frame = ctx.sql(sql).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
    let batches = frame
        .collect()
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    let mut out = Vec::new();
    for b in batches {
        let column = cast(b.column(0), &DataType::Float64).unwrap();
        out.extend(column.as_primitive::<Float64Type>().values());
    }
    out
}

/// The query gives the numbers of `want`.
async fn check(ctx: &SessionContext, sql: &str, want: &str) {
    let got = numbers(ctx, sql).await;
    let want: Vec<f64> = want
        .split_whitespace()
        .map(|x| x.parse().unwrap())
        .collect();
    assert_eq!(got.len(), want.len(), "{sql}: {got:?}");
    for (i, (a, b)) in got.iter().zip(&want).enumerate() {
        assert!(
            (a - b).abs() < 1e-9 * b.abs().max(1.0),
            "{sql}: row {i} is {a}, not {b}"
        );
    }
}

#[tokio::test]
async fn betweenness_subset_matches_networkx() {
    let ctx = session().await;
    for (direction, want) in [("both", KARATE_SUBSET), ("out", KARATE_SUBSET_OUT)] {
        let sql = format!(
            "SELECT betweenness_subset FROM betweenness_subset(karate, {KARATE_SETS}, \
             direction => '{direction}') ORDER BY id"
        );
        check(&ctx, &sql, want).await;
    }
    for (args, want) in [
        ("direction => 'out'", "0 1.5 2 0.5 0 0 0"),
        ("direction => 'in'", "2 0 0 0 2 0 0"),
        (
            "direction => 'both'",
            "0.125 0.416666666667 0.291666666667 0.125 0.416666666667 0 0.125",
        ),
        (
            "weight => w, direction => 'out'",
            "0 2.08333333333 3.16666666667 3.41666666667 1.41666666667 0 0",
        ),
        ("weight => w, direction => 'in'", "2 0 0 0 2 0 0"),
        ("weight => w, direction => 'both'", "1 0 0.25 0 1.5 0 0"),
    ] {
        let sql = format!(
            "SELECT betweenness_subset FROM betweenness_subset(flows, source => ['A', 'B'], \
             target => (SELECT DISTINCT dst FROM flows_rows WHERE dst IN ('D', 'E', 'G')), \
             {args}) ORDER BY id"
        );
        check(&ctx, &sql, want).await;
    }
}

#[tokio::test]
async fn edge_betweenness_subset_matches_networkx() {
    let ctx = session().await;
    let sql = format!(
        "SELECT edge_betweenness_subset FROM edge_betweenness_subset(karate, {KARATE_SETS}, \
         direction => 'both') ORDER BY edge"
    );
    check(&ctx, &sql, KARATE_EDGES_SUBSET).await;
    for (args, want) in [
        ("direction => 'out'", "1.5 0.5 1.5 0.5 2 0.5 1.5 0 0 0 0 2"),
        ("direction => 'both'", "0.541666666667 0.125 0.166666666667 0.166666666667 0.791666666667 0.291666666667 0.125 1.04166666667 0 0 0.375 0.875"),
        ("weight => w, direction => 'out'", "2.08333333333 2.25 0.916666666667 3.16666666667 2.25 3.41666666667 0 0 0 0 1.41666666667 0.583333333333"),
        ("weight => w, direction => 'both'", "1 0.25 0 0.25 0.25 0.5 0 2.5 0 0 1 0"),
    ] {
        let sql = format!(
            "SELECT edge_betweenness_subset FROM edge_betweenness_subset(flows, \
             source => ['A', 'B'], target => ['D', 'E', 'G'], {args}) ORDER BY edge"
        );
        check(&ctx, &sql, want).await;
    }
    // 'in' runs against the rows: the paths back from the targets.
    check(
        &ctx,
        "SELECT a.edge_betweenness_subset - b.edge_betweenness_subset FROM \
         edge_betweenness_subset(flows, source => ['A', 'B'], target => ['D', 'E'], weight => w) \
         AS a JOIN edge_betweenness_subset(flows, source => ['D', 'E'], target => ['A', 'B'], \
         weight => w, direction => 'in') AS b USING (edge)",
        "0 0 0 0 0 0 0 0 0 0 0 0",
    )
    .await;
}

/// Where the edges into a node carry different numbers of shortest paths,
/// NetworkX 3.7's edge subset splits what goes on past the node evenly over
/// them. Ursa splits by paths, as `nx.edge_betweenness_centrality` does and
/// as listing `nx.all_shortest_paths(G, 0, 6)` gives: of the three paths, two
/// take 3 -> 4.
#[tokio::test]
async fn a_pair_is_split_over_its_paths_and_rows() {
    let ctx = session().await;
    let third = "0.333333333333";
    let two = "0.666666666667";
    check(
        &ctx,
        "SELECT edge_betweenness_subset FROM edge_betweenness_subset(odd, source => 0, \
         target => 6) ORDER BY edge",
        &format!("{two} {third} {third} {third} {third} {two} {third} 1 0 0 0 0"),
    )
    .await;
    check(
        &ctx,
        "SELECT betweenness_subset FROM betweenness_subset(odd, source => 0, target => 6) \
         ORDER BY id",
        &format!("0 {two} {third} {two} 1 {third} 0 0 0 0"),
    )
    .await;
    // Parallel rows share a pair; a repeated id counts once.
    check(
        &ctx,
        "SELECT edge_betweenness_subset FROM edge_betweenness_subset(odd, source => [4, 4], \
         target => [7, 7]) ORDER BY edge",
        "0 0 0 0 0 0 0 1 0.5 0.5 0 0",
    )
    .await;
}

#[tokio::test]
async fn every_node_in_both_sets_is_betweenness() {
    let ctx = session().await;
    for args in [
        "direction => 'out'",
        "direction => 'in'",
        "direction => 'both'",
    ] {
        let every = "(SELECT id FROM degree(odd))";
        for (graph, keys, function) in [
            ("odd", "id", "betweenness"),
            ("odd", "edge", "edge_betweenness"),
        ] {
            let sql = format!(
                "SELECT max(abs(s.{function}_subset - b.{function})) FROM \
                 {function}_subset({graph}, source => {every}, target => {every}, {args}) AS s \
                 JOIN {function}({graph}, {args}) AS b USING ({keys})"
            );
            check(&ctx, &sql, "0").await;
        }
    }
}

#[tokio::test]
async fn subsets_leave_out_and_skip_nodes() {
    let ctx = session().await;
    // Without 3, every path from 0 to 4 is by 1 and 5; 3 has no row.
    check(
        &ctx,
        "SELECT betweenness_subset FROM betweenness_subset(odd, source => 0, target => 6, \
         exclude => [3]) ORDER BY id",
        "0 1 0 1 1 0 0 0 0",
    )
    .await;
    check(
        &ctx,
        "SELECT edge_betweenness_subset FROM edge_betweenness_subset(odd, source => 0, \
         target => 6, exclude => [3], direction => 'both') ORDER BY edge",
        "0.5 0 0.5 0.5 0.5 0 0",
    )
    .await;
    // An excluded source is not in the graph, and nor is an id of a query.
    check(
        &ctx,
        "SELECT sum(betweenness_subset) FROM betweenness_subset(odd, source => 0, target => 6, \
         exclude => [0])",
        "0",
    )
    .await;
    check(
        &ctx,
        "SELECT sum(betweenness_subset) FROM betweenness_subset(odd, source => (SELECT 99), \
         target => 6)",
        "0",
    )
    .await;
}

#[tokio::test]
async fn subsets_check_their_arguments() {
    let ctx = session().await;
    for (sql, want) in [
        (
            "betweenness_subset(karate, source => 0, target => 1, sample => 0.5)",
            "betweenness_subset() takes no 'sample': it searches from the nodes of source only, \
             so give fewer of them for a cheaper run; betweenness(sample =>) estimates the paths \
             between every pair of nodes",
        ),
        (
            "edge_betweenness(karate, sources => [0], targets => [1])",
            "edge_betweenness() has no parameter 'sources': it counts the paths between every \
             pair of nodes; for those from one set of nodes to another, use \
             edge_betweenness_subset(<graph>, source => [<id>, ...], target => [<id>, ...])",
        ),
        (
            "betweenness_subset(karate, sources => [0], target => 1)",
            "betweenness_subset() has no parameter 'sources'; did you mean 'source'? Its \
             parameters are: source, target, weight, direction, exclude, exclude_edges",
        ),
        (
            "betweenness_subset(karate, source => [0], targets => [1])",
            "betweenness_subset() has no parameter 'targets'; did you mean 'target'? Its \
             parameters are: source, target, weight, direction, exclude, exclude_edges",
        ),
        (
            "betweenness_subset(karate, source => [0])",
            "betweenness_subset() needs 'target': betweenness_subset(<graph>, source => <id>, \
             target => <id>, weight => NULL, direction => 'out')",
        ),
        (
            "betweenness_subset(karate, source => [0, 99], target => 1)",
            "betweenness_subset(source =>): 99 is not a node of graph 'karate'",
        ),
        (
            "betweenness_subset(flows, source => 'A', target => 'B', weight => w / 0.0)",
            "betweenness_subset(): weight expression produced NaN or an infinity; weights must \
             be finite numbers",
        ),
    ] {
        assert_eq!(error(&ctx, &format!("SELECT * FROM {sql}")).await, want);
    }
}

#[tokio::test]
async fn normalized_betweenness_matches_networkx() {
    let ctx = session().await;
    for (args, want) in [
        ("", KARATE_NORMALIZED),
        (", endpoints => true", KARATE_ENDPOINTS),
    ] {
        let sql = format!(
            "SELECT betweenness FROM betweenness(karate, direction => 'both', \
             normalized => true{args}) ORDER BY id"
        );
        check(&ctx, &sql, want).await;
    }
    for (args, want) in [
        ("direction => 'out', normalized => false, endpoints => false", "10 3.5 4.5 5 13 0 0"),
        ("direction => 'out', normalized => false, endpoints => true", "21 14.5 15.5 16 24 11 6"),
        ("direction => 'out', normalized => true, endpoints => false", "0.333333333333 0.116666666667 0.15 0.166666666667 0.433333333333 0 0"),
        ("direction => 'out', normalized => true, endpoints => true", "0.5 0.345238095238 0.369047619048 0.380952380952 0.571428571429 0.261904761905 0.142857142857"),
        ("direction => 'both', normalized => false, endpoints => false", "0.25 1.83333333333 0.583333333333 1.75 4.33333333333 0 0.25"),
        ("direction => 'both', normalized => false, endpoints => true", "6.25 7.83333333333 6.58333333333 7.75 10.3333333333 6 6.25"),
        ("direction => 'both', normalized => true, endpoints => false", "0.0166666666667 0.122222222222 0.0388888888889 0.116666666667 0.288888888889 0 0.0166666666667"),
        ("direction => 'both', normalized => true, endpoints => true", "0.297619047619 0.373015873016 0.313492063492 0.369047619048 0.492063492063 0.285714285714 0.297619047619"),
        ("weight => w, direction => 'out', normalized => false, endpoints => false", "10 6.75 6.83333333333 12.4166666667 14.4166666667 0 0"),
        ("weight => w, direction => 'out', normalized => false, endpoints => true", "21 17.75 17.8333333333 23.4166666667 25.4166666667 11 6"),
        ("weight => w, direction => 'out', normalized => true, endpoints => false", "0.333333333333 0.225 0.227777777778 0.413888888889 0.480555555556 0 0"),
        ("weight => w, direction => 'out', normalized => true, endpoints => true", "0.5 0.422619047619 0.424603174603 0.55753968254 0.605158730159 0.261904761905 0.142857142857"),
        ("weight => w, direction => 'both', normalized => false, endpoints => false", "3 0.5 0.5 3 9 0 0"),
        ("weight => w, direction => 'both', normalized => false, endpoints => true", "9 6.5 6.5 9 15 6 6"),
        ("weight => w, direction => 'both', normalized => true, endpoints => false", "0.2 0.0333333333333 0.0333333333333 0.2 0.6 0 0"),
        ("weight => w, direction => 'both', normalized => true, endpoints => true", "0.428571428571 0.309523809524 0.309523809524 0.428571428571 0.714285714286 0.285714285714 0.285714285714"),
    ] {
        let sql = format!("SELECT betweenness FROM betweenness(flows, {args}) ORDER BY id");
        check(&ctx, &sql, want).await;
    }
    // A sample's estimate is scaled the same way.
    check(
        &ctx,
        "SELECT max(abs(a.betweenness - b.betweenness / (33 * 32 / 2))) FROM \
         betweenness(karate, sample => 0.3, seed => 5, direction => 'both', normalized => true) \
         AS a JOIN betweenness(karate, sample => 0.3, seed => 5, direction => 'both') AS b \
         USING (id)",
        "0",
    )
    .await;
}

#[tokio::test]
async fn normalized_edge_betweenness_matches_networkx() {
    let ctx = session().await;
    check(
        &ctx,
        "SELECT edge_betweenness FROM edge_betweenness(karate, direction => 'both', \
         normalized => true) ORDER BY edge",
        KARATE_EDGES_NORMALIZED,
    )
    .await;
    for (args, want) in [
        ("direction => 'out'", "0.202380952381 0.047619047619 0.178571428571 0.107142857143 0.130952380952 0.142857142857 0.142857142857 0.357142857143 0.119047619048 0.142857142857 0.0952380952381 0.047619047619"),
        ("direction => 'both'", "0.0992063492063 0.0833333333333 0.0634920634921 0.0873015873016 0.146825396825 0.0992063492063 0.107142857143 0.146825396825 0.119047619048 0.166666666667 0.178571428571 0.130952380952"),
        ("weight => w, direction => 'out'", "0.279761904762 0.180555555556 0.10119047619 0.305555555556 0.109126984127 0.319444444444 0 0.357142857143 0.119047619048 0.142857142857 0.128968253968 0.0138888888889"),
        ("weight => w, direction => 'both'", "0.214285714286 0.0952380952381 0.0238095238095 0.214285714286 0.0238095238095 0.285714285714 0 0.333333333333 0.047619047619 0.238095238095 0.285714285714 0"),
    ] {
        let sql = format!(
            "SELECT edge_betweenness FROM edge_betweenness(flows, {args}, normalized => true) \
             ORDER BY edge"
        );
        check(&ctx, &sql, want).await;
    }
}

#[tokio::test]
async fn normalized_degree_matches_networkx() {
    let ctx = session().await;
    check(
        &ctx,
        "SELECT degree FROM degree(karate, direction => 'both', normalized => true) ORDER BY id",
        KARATE_DEGREE,
    )
    .await;
    // nx.out_degree_centrality(G), nx.in_degree_centrality(G) and
    // nx.degree_centrality(U).
    for (direction, want) in [
        ("out", "0.333333333333 0.5 0.333333333333 0.333333333333 0.333333333333 0.166666666667 0"),
        ("in", "0.166666666667 0.166666666667 0.333333333333 0.333333333333 0.5 0.166666666667 0.333333333333"),
        ("both", "0.5 0.666666666667 0.666666666667 0.666666666667 0.833333333333 0.333333333333 0.333333333333"),
    ] {
        let sql = format!(
            "SELECT degree FROM degree(flows, direction => '{direction}', normalized => true) \
             ORDER BY id"
        );
        check(&ctx, &sql, want).await;
    }
    // The column is a number with a fraction only then, in algorithms() too.
    let frame = ctx
        .sql(
            "SELECT * FROM algorithms(flows, d => degree(), c => degree(normalized => true), \
             b => betweenness(normalized => true))",
        )
        .await
        .unwrap();
    let types: Vec<DataType> = frame
        .schema()
        .fields()
        .iter()
        .map(|f| f.data_type().clone())
        .collect();
    assert_eq!(
        types[1..],
        [DataType::UInt32, DataType::Float64, DataType::Float64]
    );
    let batches = frame.collect().await.unwrap();
    assert_eq!(batches[0].column(1).data_type(), &DataType::UInt32);
    assert_eq!(batches[0].column(2).data_type(), &DataType::Float64);
    // An excluded node is not one of the others.
    check(
        &ctx,
        "SELECT degree FROM degree(flows, normalized => true, exclude => ['G']) ORDER BY id",
        "0.4 0.4 0.4 0.4 0.2 0.2",
    )
    .await;
}

/// Each partition is a graph of its own nodes, so it is normalized by their
/// number.
#[tokio::test]
async fn partitions_are_normalized_by_their_own_nodes() {
    let ctx = session().await;
    // A path of three nodes, and one of two.
    define(
        &ctx,
        "monthly",
        "SELECT * FROM (VALUES (0, 1, 'a'), (1, 2, 'a'), (3, 4, 'b')) AS t(src, dst, m)",
    )
    .await;
    check(
        &ctx,
        "SELECT degree FROM degree(monthly, normalized => true, direction => 'both', \
         partition => m) ORDER BY m, id",
        "0.5 1 0.5 1 1",
    )
    .await;
    check(
        &ctx,
        "SELECT betweenness FROM betweenness(monthly, normalized => true, direction => 'both', \
         partition => m) ORDER BY m, id",
        "0 1 0 0 0",
    )
    .await;
}

#[tokio::test]
async fn weighted_seeds_match_networkx() {
    let ctx = session().await;
    let run = |graph: &str, seeds: &str, args: &str| {
        format!(
            "SELECT personalized_pagerank FROM personalized_pagerank({graph}, seeds => {seeds}, \
             {args}tol => 1e-15, max_iter => 10000) ORDER BY id"
        )
    };
    // A repeated seed's weights add up; one of weight 0 is no seed.
    let karate = "(SELECT * FROM (VALUES (0, 1), (33, 1), (0, 2), (5, 0.5), (7, 0)) AS s(id, w))";
    check(
        &ctx,
        &run("karate", karate, "direction => 'both', "),
        KARATE_PAGERANK,
    )
    .await;
    // nx.pagerank(G, personalization={'A': 1, 'D': 2.5}), without and with
    // weight='w'.
    let flows = "(SELECT * FROM (VALUES ('A', 1.0), ('D', 2.5)) AS s(id, w))";
    check(&ctx, &run("flows", flows, ""), "0.165695235575 0.0704204751193 0.0903729430698 0.23525783542 0.223379973903 0.0999845800534 0.114888956859").await;
    check(&ctx, &run("flows", flows, "weight => w, "), "0.170896117723 0.0581046800258 0.0933306422915 0.212983335671 0.2282074469 0.108621501192 0.127856276196").await;
    // Equal weights are none, to the bit; a repeat in one column is one seed.
    let equal = "(SELECT * FROM (VALUES ('D', 7), ('A', 7)) AS s(id, w))";
    let want = numbers(&ctx, &run("flows", "['A', 'D']", "")).await;
    assert_eq!(numbers(&ctx, &run("flows", equal, "")).await, want);
    assert_eq!(
        numbers(&ctx, &run("flows", "['A', 'D', 'A']", "")).await,
        want
    );
    // The weight of an id that is not a node, or that is left out, is not
    // counted.
    let stray = "(SELECT * FROM (VALUES ('D', 7), ('Z', 100), ('A', 7)) AS s(id, w))";
    assert_eq!(numbers(&ctx, &run("flows", stray, "")).await, want);
    let without = numbers(&ctx, &run("flows", "'D'", "exclude => ['A'], ")).await;
    assert_eq!(
        numbers(&ctx, &run("flows", flows, "exclude => ['A'], ")).await,
        without
    );
}

#[tokio::test]
async fn weighted_seeds_are_checked() {
    let ctx = session().await;
    for (seeds, want) in [
        (
            "(SELECT id, 0 FROM degree(karate))",
            "personalized_pagerank(seeds =>): every seed weighs 0, so the walk has nowhere to \
             restart; give at least one a weight above 0",
        ),
        (
            "(SELECT id, -1 FROM degree(karate))",
            "personalized_pagerank(seeds =>): weights must be finite numbers, 0 or above; got -1",
        ),
        (
            "(SELECT id, CAST(NULL AS DOUBLE) FROM degree(karate))",
            "personalized_pagerank(seeds =>): weights must be finite numbers, 0 or above; got \
             NULL",
        ),
        (
            "(SELECT id, 'a' FROM degree(karate))",
            "personalized_pagerank(seeds =>): the second column, the weight of each node, must \
             be a number; got a column of type Utf8",
        ),
        (
            "(SELECT id, 1, 2 FROM degree(karate))",
            "personalized_pagerank(seeds =>) must be a query of one column of node ids, or of \
             two, node ids then weights, as seeds => (SELECT id, weight FROM ...); it returns 3 \
             columns",
        ),
    ] {
        let sql = format!("SELECT * FROM personalized_pagerank(karate, seeds => {seeds})");
        assert_eq!(error(&ctx, &sql).await, want);
    }
    // No seed in the graph still gives every node 0, weighted or not.
    check(
        &ctx,
        "SELECT sum(personalized_pagerank) FROM personalized_pagerank(karate, \
         seeds => (SELECT 99, 1))",
        "0",
    )
    .await;
    // Other seeds take no weights.
    assert_eq!(
        error(&ctx, "SELECT * FROM hop(karate, seeds => (SELECT 0, 1))").await,
        "hop(seeds =>) must be a query of one column of node ids; it returns 2 columns"
    );
}

#[tokio::test]
async fn group_betweenness_matches_networkx() {
    let ctx = session().await;
    for (args, count, share) in [
        (
            "flows, nodes => ['C', 'D'], direction => 'out'",
            6_f64,
            0.3_f64,
        ),
        (
            "flows, nodes => ['B', 'E'], direction => 'out'",
            11_f64,
            0.55_f64,
        ),
        (
            "flows, nodes => ['C', 'D'], direction => 'both'",
            1.5_f64,
            0.15_f64,
        ),
        (
            "flows, nodes => ['B', 'E'], direction => 'both'",
            6.16666666667_f64,
            0.616666666667_f64,
        ),
        (
            "flows, nodes => ['C', 'D'], weight => w, direction => 'out'",
            7.41666666667_f64,
            0.370833333333_f64,
        ),
        (
            "flows, nodes => ['B', 'E'], weight => w, direction => 'out'",
            11.8333333333_f64,
            0.591666666667_f64,
        ),
        (
            "flows, nodes => ['C', 'D'], weight => w, direction => 'both'",
            0_f64,
            0_f64,
        ),
        (
            "flows, nodes => ['B', 'E'], weight => w, direction => 'both'",
            7.5_f64,
            0.75_f64,
        ),
        (
            "karate, nodes => [0, 33], direction => 'both'",
            339.54047619_f64,
            0.684557411674_f64,
        ),
        (
            "karate, nodes => [0, 1, 2, 32, 33], direction => 'both'",
            374.85_f64,
            0.923275862069_f64,
        ),
        ("karate, nodes => [11], direction => 'both'", 0_f64, 0_f64),
    ] {
        let sql = format!("SELECT group_betweenness FROM group_betweenness({args}");
        check(&ctx, &format!("{sql})"), &count.to_string()).await;
        check(
            &ctx,
            &format!("{sql}, normalized => true)"),
            &share.to_string(),
        )
        .await;
    }
    // One node's is its betweenness, and an empty set's 0; a graph in pieces
    // and parallel rows are as betweenness has them.
    check(
        &ctx,
        "SELECT group_betweenness - (SELECT betweenness FROM betweenness(odd) WHERE id = 4) \
         FROM group_betweenness(odd, nodes => 4)",
        "0",
    )
    .await;
    check(
        &ctx,
        "SELECT group_betweenness FROM group_betweenness(odd, nodes => [])",
        "0",
    )
    .await;
    // An excluded node is in no pair: 6 is left, reached from 0 and from 1.
    check(
        &ctx,
        "SELECT group_betweenness FROM group_betweenness(odd, nodes => [4, 5], \
         exclude => [3, 7], direction => 'in')",
        "2",
    )
    .await;
}
