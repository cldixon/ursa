//! Algorithms round 11 in SQL, connectivity (URSA-188): `biconnected_components`,
//! `node_connectivity` and `min_node_cut`, and `global_min_cut`.
//!
//! Expected values are literals from NetworkX 3.7 on the same rows, the block
//! counts and karate's node connectivity checked with igraph 1.0.0 too:
//! `nx.biconnected_component_edges(U)` renumbered by each block's first row,
//! `nx.node_connectivity` and `nx.minimum_node_cut` over `U = nx.Graph(rows)`
//! or `G = nx.DiGraph(rows)` (sets of nodes: each contracted to one), and
//! `nx.stoer_wagner` over `U` with the weights of the rows between two nodes
//! added up. Where several cuts are minimum, the size is NetworkX's and the
//! cut is checked to be one.

use std::path::Path;

use datafusion::arrow::util::display::array_value_to_string;
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{registry_of, EdgeTable, GraphDef, VertexTable};
use ursa_engine::{new_session, user_message};

/// Per karate row, its block: the club, node 11's one tie, and the five nodes
/// that only 0 joins to the rest.
const KARATE_BLOCKS: &str = "\
    0 0 0 1 1 1 0 0 1 2 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 1 1 1 1 1 0 0 0 0 \
    0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0";

async fn define(ctx: &SessionContext, graph: &str, sql: &str, nodes: Option<&str>) {
    let table = format!("{graph}_rows");
    ctx.sql(&format!("CREATE VIEW {table} AS {sql}"))
        .await
        .unwrap();
    let mut vertices = None;
    if let Some(nodes) = nodes {
        let of = format!("{graph}_nodes");
        ctx.sql(&format!(
            "CREATE VIEW {of} AS SELECT * FROM (VALUES {nodes}) AS t(id)"
        ))
        .await
        .unwrap();
        vertices = Some(VertexTable::new(TableReference::bare(of), "id"));
    }
    registry_of(ctx).put(GraphDef {
        name: graph.into(),
        edges: EdgeTable::new(TableReference::bare(table), "src", "dst"),
        vertices,
    });
}

async fn session() -> SessionContext {
    let ctx = new_session();
    let karate = Path::new(env!("CARGO_MANIFEST_DIR")).join("../datasets/karate_edges.csv");
    define(
        &ctx,
        "karate",
        &format!(
            "SELECT *, 1 + (src * 7 + dst * 3) % 5 AS w FROM '{}'",
            karate.display()
        ),
        None,
    )
    .await;
    // A triangle, a tie stored both ways (one block of two rows), a triangle
    // with one side stored both ways, a self-loop, a tie stored twice, and
    // on their own four nodes in a square with a diagonal.
    define(
        &ctx,
        "hand",
        "SELECT * FROM (VALUES ('a', 'b'), ('b', 'c'), ('c', 'a'), ('c', 'd'), ('d', 'c'), \
         ('d', 'e'), ('e', 'f'), ('f', 'd'), ('f', 'e'), ('f', 'f'), ('f', 'g'), ('f', 'g'), \
         ('h', 'i'), ('i', 'j'), ('j', 'k'), ('k', 'h'), ('h', 'j')) AS t(src, dst)",
        None,
    )
    .await;
    // Two triangles joined by three light rows, two of them one pair's.
    define(
        &ctx,
        "two",
        "SELECT * FROM (VALUES (1, 2, 3.0), (2, 3, 2.5), (3, 1, 2.0), (4, 5, 3.0), (5, 6, 2.0), \
         (6, 4, 2.5), (3, 4, 0.5), (4, 3, 0.75), (1, 6, 0.25), (5, 5, 9.0), (2, 3, 1.0)) \
         AS t(src, dst, w)",
        None,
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

/// A query's rows, the columns of each separated by a comma and the rows by a
/// space, NULL as `-`.
async fn text(ctx: &SessionContext, sql: &str) -> String {
    let frame = ctx.sql(sql).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
    let batches = frame
        .collect()
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    let mut rows = Vec::new();
    for b in &batches {
        for i in 0..b.num_rows() {
            let cells = b.columns().iter().map(|c| match c.is_null(i) {
                true => "-".to_string(),
                false => array_value_to_string(c, i).unwrap(),
            });
            rows.push(cells.collect::<Vec<_>>().join(","));
        }
    }
    rows.join(" ")
}

#[tokio::test]
async fn blocks_match_networkx() {
    let ctx = session().await;
    assert_eq!(
        text(&ctx, "SELECT component FROM biconnected_components(karate)").await,
        KARATE_BLOCKS
    );
    assert_eq!(
        text(&ctx, "SELECT * FROM biconnected_components(hand)").await,
        "a,b,0,0 b,c,1,0 c,a,2,0 c,d,3,1 d,c,4,1 d,e,5,2 e,f,6,2 f,d,7,2 f,e,8,2 f,f,9,- \
         f,g,10,3 f,g,11,3 h,i,12,4 i,j,13,4 j,k,14,4 k,h,15,4 h,j,16,4"
    );
    // The nodes of each block, as the docs say to get them: an articulation
    // point is in as many as articulation_points counts pieces.
    let nodes = |g: &str| {
        format!(
            "(SELECT component, src AS id FROM biconnected_components({g}) \
             WHERE component IS NOT NULL \
             UNION SELECT component, dst FROM biconnected_components({g}) \
             WHERE component IS NOT NULL)"
        )
    };
    assert_eq!(
        text(
            &ctx,
            &format!(
                "SELECT component, string_agg(id, '' ORDER BY id) FROM {} \
                 GROUP BY component ORDER BY component",
                nodes("hand")
            )
        )
        .await,
        "0,abc 1,cd 2,def 3,fg 4,hijk"
    );
    for g in ["karate", "hand"] {
        let sql = format!(
            "SELECT count(*) FROM articulation_points({g}) p JOIN \
             (SELECT id, count(*) AS n FROM {} GROUP BY id) b USING (id) WHERE p.pieces <> b.n",
            nodes(g)
        );
        assert_eq!(text(&ctx, &sql).await, "0", "{g}");
    }
}

/// Rows left out are in no block and are no rows; one run per partition.
#[tokio::test]
async fn blocks_with_exclude_and_partition() {
    let ctx = session().await;
    // Without 'c' the first triangle is one tie, and 'd' only starts the next.
    assert_eq!(
        text(
            &ctx,
            "SELECT src, dst, edge, component FROM biconnected_components(hand, \
             exclude => ['c', 'h', 'g'])"
        )
        .await,
        "a,b,0,0 d,e,5,1 e,f,6,1 f,d,7,1 f,e,8,1 f,f,9,- i,j,13,2 j,k,14,3"
    );
    // Without the side d-e the triangle falls into two ties.
    assert_eq!(
        text(
            &ctx,
            "SELECT edge, component FROM biconnected_components(hand, \
             exclude_edges => (SELECT 'd', 'e')) WHERE edge BETWEEN 5 AND 11"
        )
        .await,
        "6,2 7,3 8,2 9,- 10,4 11,4"
    );
    define(
        &ctx,
        "monthly",
        "SELECT * FROM (VALUES (1, 2, 1), (2, 3, 1), (3, 1, 1), (1, 2, 2), (2, 3, 2)) \
         AS t(src, dst, month)",
        None,
    )
    .await;
    assert_eq!(
        text(
            &ctx,
            "SELECT month, src, dst, component FROM \
             biconnected_components(monthly, partition => month) ORDER BY month, edge"
        )
        .await,
        "1,1,2,0 1,2,3,0 1,3,1,0 2,1,2,0 2,2,3,1"
    );
}

#[tokio::test]
async fn node_cuts_match_networkx() {
    let ctx = session().await;
    for (args, size) in [
        // nx.node_connectivity(U, s, t).
        ("source => 0, target => 33, direction => 'both'", 6),
        ("source => 33, target => 0, direction => 'both'", 6),
        ("source => 11, target => 33, direction => 'both'", 1),
        ("source => 26, target => 9, direction => 'both'", 2),
        (
            "source => [0, 1], target => [33, 32], direction => 'both'",
            6,
        ),
        (
            "source => [4, 5], target => [24, 25], direction => 'both'",
            1,
        ),
        // nx.node_connectivity(G, s, t), and G.reverse().
        ("source => 0, target => 33", 6),
        ("source => 33, target => 0", 0),
        ("source => 33, target => 0, direction => 'in'", 6),
        ("source => 0, target => 33, direction => 'in'", 0),
    ] {
        let sql = format!("SELECT * FROM node_connectivity(karate, {args})");
        assert_eq!(text(&ctx, &sql).await, size.to_string(), "{args}");
        let sql = format!("SELECT count(*), count(DISTINCT id) FROM min_node_cut(karate, {args})");
        assert_eq!(text(&ctx, &sql).await, format!("{size},{size}"), "{args}");
    }
    // The only minimum cut: nx.minimum_node_cut's.
    for args in [
        "source => 11, target => 33",
        "source => [4, 5], target => [24, 25]",
    ] {
        let sql = format!("SELECT * FROM min_node_cut(karate, {args}, direction => 'both')");
        assert_eq!(text(&ctx, &sql).await, "0", "{args}");
    }
    // Every cut cuts: without its nodes there is no path, and with any one of
    // them back there is.
    for args in [
        "source => 0, target => 33, direction => 'both'",
        "source => 33, target => 0, direction => 'both'",
        "source => 26, target => 9, direction => 'both'",
        "source => 0, target => 33",
        "source => 33, target => 0, direction => 'in'",
    ] {
        let cut = text(&ctx, &format!("SELECT * FROM min_node_cut(karate, {args})")).await;
        let cut: Vec<&str> = cut.split(' ').collect();
        let left = |out: &[&str]| {
            format!(
                "SELECT * FROM node_connectivity(karate, {args}, exclude => [{}])",
                out.join(", ")
            )
        };
        assert_eq!(text(&ctx, &left(&cut)).await, "0", "{args}");
        for i in 0..cut.len() {
            let mut out = cut.clone();
            out.remove(i);
            let sql = match out.is_empty() {
                true => continue,
                false => left(&out),
            };
            assert_eq!(text(&ctx, &sql).await, "1", "{args} {i}");
        }
    }
}

/// Parallel rows, a self-loop and other components change nothing; an edge
/// across, a shared node and an unknown id follow max_flow.
#[tokio::test]
async fn node_cuts_at_the_edges() {
    let ctx = session().await;
    let cut = |args: &str| format!("SELECT * FROM min_node_cut(hand, {args}, direction => 'both')");
    // d and f both cut g off from a: the cut nearest the target.
    assert_eq!(text(&ctx, &cut("source => 'a', target => 'g'")).await, "f");
    assert_eq!(text(&ctx, &cut("source => 'g', target => 'a'")).await, "c");
    assert_eq!(text(&ctx, &cut("source => 'a', target => 'i'")).await, "");
    // In node order, the first-seen one.
    assert_eq!(
        text(&ctx, &cut("source => 'k', target => 'i'")).await,
        "h j"
    );
    // An excluded node cannot be used, and is not a node.
    assert_eq!(
        text(&ctx, &cut("source => 'k', target => 'i', exclude => 'h'")).await,
        "j"
    );
    assert_eq!(
        text(
            &ctx,
            "SELECT * FROM node_connectivity(hand, source => 'a', target => 'i')"
        )
        .await,
        "0"
    );
    // An id that is not there, or left out: no row, as max_flow.
    for sql in [
        "SELECT * FROM node_connectivity(hand, source => (SELECT 'zz'), target => 'i')",
        "SELECT * FROM node_connectivity(hand, source => 'a', target => 'i', exclude => 'a')",
        "SELECT * FROM min_node_cut(hand, source => (SELECT 'zz'), target => 'i')",
    ] {
        assert_eq!(text(&ctx, sql).await, "", "{sql}");
    }
    let count = |args: &str| format!("SELECT * FROM node_connectivity(hand, {args})");
    for f in ["node_connectivity", "min_node_cut"] {
        assert_eq!(
            error(
                &ctx,
                &format!("SELECT * FROM {f}(hand, source => ['a', 'd'], target => ['g', 'c'])")
            )
            .await,
            format!(
                "{f}(): an edge joins source 'd' and target 'c', so removing other nodes cannot \
                 separate them; leave such edges out with exclude_edges, or cut edges with \
                 min_cut()"
            )
        );
    }
    // Directed, the edge must run from the source.
    assert_eq!(
        text(&ctx, &count("source => 'c', target => 'b'")).await,
        "1"
    );
    // Its rows left out, the rest of the paths count.
    assert_eq!(
        text(
            &ctx,
            &count(
                "source => 'a', target => 'c', direction => 'both', \
                 exclude_edges => (SELECT 'c', 'a')"
            )
        )
        .await,
        "1"
    );
    assert_eq!(
        error(&ctx, &count("source => 'a', target => 'a'")).await,
        "node_connectivity(): the source and the target are the same node"
    );
    assert_eq!(
        error(&ctx, &count("source => ['a', 'b'], target => ['b']")).await,
        "node_connectivity(): a node is both a source and a target"
    );
    assert_eq!(
        error(&ctx, &count("source => 'a'")).await,
        "node_connectivity() needs 'target': node_connectivity(<graph>, source => <id>, target \
         => <id>, direction => 'out')"
    );
}

/// The rows across the sides add up to cut_weight.
async fn across(ctx: &SessionContext, args: &str, table: &str, weight: &str) -> String {
    text(
        ctx,
        &format!(
            "WITH c AS (SELECT * FROM global_min_cut({args})) \
             SELECT (SELECT max(cut_weight) FROM c), \
                    (SELECT min(cut_weight) FROM c), \
                    sum(CAST({weight} AS DOUBLE)), \
                    (SELECT count(DISTINCT side) FROM c) \
             FROM {table} e JOIN c a ON e.src = a.id JOIN c b ON e.dst = b.id \
             WHERE a.side <> b.side"
        ),
    )
    .await
}

#[tokio::test]
async fn the_global_minimum_cut_matches_networkx() {
    let ctx = session().await;
    // nx.stoer_wagner: (1, [11]), and weighted (4, [18]); node 0 is on side 0.
    assert_eq!(
        text(&ctx, "SELECT * FROM global_min_cut(karate) WHERE side = 1").await,
        "11,1,1.0"
    );
    assert_eq!(
        across(&ctx, "karate", "karate_rows", "1").await,
        "1.0,1.0,1.0,2"
    );
    assert_eq!(
        across(&ctx, "karate, weight => w", "karate_rows", "w").await,
        "4.0,4.0,4.0,2"
    );
    // Without node 11, 2: the excluded node is not a component of its own.
    assert_eq!(
        across(&ctx, "karate, exclude => 11", "karate_rows", "1").await,
        "2.0,2.0,2.0,2"
    );
    assert_eq!(
        text(
            &ctx,
            "SELECT count(*), sum(CAST(id = 11 AS INT)) FROM global_min_cut(karate, exclude => 11)"
        )
        .await,
        "33,0"
    );
    // The only minimum cuts, parallel and reciprocal rows added up: 1.5
    // between the triangles, and 2 around node 5.
    assert_eq!(
        text(&ctx, "SELECT * FROM global_min_cut(two, weight => w)").await,
        "1,0,1.5 2,0,1.5 3,0,1.5 4,1,1.5 5,1,1.5 6,1,1.5"
    );
    assert_eq!(
        text(&ctx, "SELECT * FROM global_min_cut(two)").await,
        "1,0,2.0 2,0,2.0 3,0,2.0 4,0,2.0 5,1,2.0 6,0,2.0"
    );
    // It is the least of the cuts between node 0 and each other node.
    for v in [11, 9, 33] {
        let sql = format!(
            "SELECT (SELECT max_flow FROM max_flow(karate, source => 0, target => {v}, \
             capacity => w, direction => 'both')) >= \
             (SELECT max(cut_weight) FROM global_min_cut(karate, weight => w))"
        );
        assert_eq!(text(&ctx, &sql).await, "true");
    }
}

/// A graph in pieces has a cut of 0, a graph of one node none.
#[tokio::test]
async fn global_cuts_at_the_edges() {
    let ctx = session().await;
    assert_eq!(
        text(
            &ctx,
            "SELECT side, max(cut_weight), string_agg(id, '' ORDER BY id) \
             FROM global_min_cut(hand) GROUP BY side ORDER BY side"
        )
        .await,
        "0,0.0,abcdefg 1,0.0,hijk"
    );
    // nx.stoer_wagner of the first component: 2 (as either tie of two rows,
    // or around a or b).
    assert_eq!(
        across(
            &ctx,
            "hand, exclude => ['h', 'i', 'j', 'k']",
            "hand_rows",
            "1"
        )
        .await,
        "2.0,2.0,2.0,2"
    );
    // An isolated node is a piece of the graph, and the first row's node is
    // not the first node here.
    define(
        &ctx,
        "alone",
        "SELECT * FROM (VALUES (1, 2)) AS t(src, dst)",
        Some("(7), (1), (2)"),
    )
    .await;
    assert_eq!(
        text(&ctx, "SELECT * FROM global_min_cut(alone)").await,
        "7,0,0.0 1,1,0.0 2,1,0.0"
    );
    assert_eq!(
        text(
            &ctx,
            "SELECT * FROM global_min_cut(alone, exclude => [1, 7])"
        )
        .await,
        "2,0,-"
    );
    // Weights of 0 join nothing.
    assert_eq!(
        text(
            &ctx,
            "SELECT id, side, cut_weight FROM global_min_cut(two, \
             weight => CASE WHEN w < 1 THEN 0 ELSE w END)"
        )
        .await,
        "1,0,0.0 2,0,0.0 3,0,0.0 4,1,0.0 5,1,0.0 6,1,0.0"
    );
    assert_eq!(
        error(&ctx, "SELECT * FROM global_min_cut(two, weight => w / 0)").await,
        "global_min_cut(): weight expression produced NaN or an infinity; weights must be \
         finite numbers"
    );
}

#[tokio::test]
async fn listed_with_their_networkx_equivalents() {
    let ctx = session().await;
    assert_eq!(
        text(
            &ctx,
            "SELECT name, networkx LIKE 'nx.%' FROM ursa_functions() WHERE name IN \
             ('biconnected_components', 'node_connectivity', 'min_node_cut', 'global_min_cut')"
        )
        .await,
        "biconnected_components,true node_connectivity,true min_node_cut,true \
         global_min_cut,true"
    );
}
