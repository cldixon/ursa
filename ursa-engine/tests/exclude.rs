//! Leaving nodes or edges out of the graph for one call (URSA-131), against
//! NetworkX.
//!
//! `exclude =>` removes nodes as `G.remove_nodes_from` does, and
//! `exclude_edges =>` edges as `G.remove_edges_from` does. Every expected
//! value is a literal produced by NetworkX 3.7 on the karate rows, as its
//! comment says, with `G = nx.DiGraph(rows)` and `U = nx.Graph(rows)`.

use std::path::Path;

use datafusion::arrow::util::pretty::pretty_format_batches;
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{registry_of, EdgeTable, GraphDef, VertexTable};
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

#[tokio::test]
async fn excluded_nodes_leave_the_graph() {
    let ctx = karate().await;
    // Node 0 leaves; 11, whose only edge was to 0, stays, isolated.
    assert_eq!(
        table(
            &ctx,
            "SELECT count(*) AS n FROM pagerank(karate, direction => 'both', exclude => [0])"
        )
        .await,
        "\
+----+
| n  |
+----+
| 33 |
+----+"
    );
    // U.remove_node(0); nx.pagerank(U, tol=1e-15, max_iter=10000): the
    // isolated 11 gets its teleport share of 33 nodes, not 34.
    assert_eq!(
        table(
            &ctx,
            "SELECT id, round(pagerank, 6) AS pagerank FROM pagerank(karate, \
             direction => 'both', tol => 1e-12, max_iter => 1000, exclude => [0]) \
             WHERE id = 11 OR pagerank > 0.04 ORDER BY pagerank DESC, id"
        )
        .await,
        "\
+----+----------+
| id | pagerank |
+----+----------+
| 33 | 0.11562  |
| 32 | 0.081299 |
| 1  | 0.063585 |
| 2  | 0.0628   |
| 3  | 0.040392 |
| 11 | 0.004666 |
+----+----------+"
    );
    // U.remove_nodes_from([0, 33]); nx.closeness_centrality(U): the share
    // of the nodes reached is out of 32.
    assert_eq!(
        table(
            &ctx,
            "SELECT id, round(closeness, 6) AS closeness FROM closeness(karate, \
             direction => 'both', exclude => (SELECT * FROM (VALUES (0), (33)) t(id))) \
             ORDER BY closeness DESC, id LIMIT 5"
        )
        .await,
        "\
+----+-----------+
| id | closeness |
+----+-----------+
| 2  | 0.468867  |
| 32 | 0.468867  |
| 8  | 0.373357  |
| 30 | 0.373357  |
| 1  | 0.366569  |
+----+-----------+"
    );
    // nx.connected_components(U - 0): {1, ...} of 27, {4, 5, 6, 10, 16},
    // {11}. A label is the component's first node in first-seen order, as
    // without the exclusion: 11 was the eleventh node seen (10 counting
    // from 0).
    assert_eq!(
        table(
            &ctx,
            "SELECT connected_components AS c, count(*) AS n, min(id) AS first \
             FROM connected_components(karate, exclude => 0) GROUP BY c ORDER BY c"
        )
        .await,
        "\
+----+----+-------+
| c  | n  | first |
+----+----+-------+
| 1  | 27 | 1     |
| 4  | 5  | 4     |
| 10 | 1  | 11    |
+----+----+-------+"
    );
    // U - 0 has 33 nodes and 62 edges.
    assert_eq!(
        table(
            &ctx,
            "SELECT n_nodes, n_edges, n_components FROM describe(karate, full => true, \
             exclude => [0])"
        )
        .await,
        "\
+---------+---------+--------------+
| n_nodes | n_edges | n_components |
+---------+---------+--------------+
| 33      | 62      | 3            |
+---------+---------+--------------+"
    );
    // One exclusion for every call of algorithms().
    assert_eq!(
        table(
            &ctx,
            "SELECT * FROM algorithms(karate, degree(direction => 'both'), \
             c => connected_components(), exclude => [0]) WHERE id IN (0, 1, 4, 11) ORDER BY id"
        )
        .await,
        "\
+----+--------+----+
| id | degree | c  |
+----+--------+----+
| 1  | 8      | 1  |
| 4  | 2      | 4  |
| 11 | 0      | 10 |
+----+--------+----+"
    );
}

#[tokio::test]
async fn weights_and_values_follow_the_kept_edges_and_nodes() {
    let ctx = karate().await;
    // G with weight (u + v) % 5 + 1, G.remove_node(33); nx.pagerank(G,
    // weight='weight', tol=1e-15, max_iter=10000).
    assert_eq!(
        table(
            &ctx,
            "SELECT id, round(pagerank, 6) AS p FROM pagerank(karate, \
             weight => (src + dst) % 5 + 1, tol => 1e-12, max_iter => 1000, exclude => [33]) \
             ORDER BY p DESC, id LIMIT 5"
        )
        .await,
        "\
+----+----------+
| id | p        |
+----+----------+
| 32 | 0.216141 |
| 31 | 0.064529 |
| 16 | 0.04683  |
| 29 | 0.037649 |
| 10 | 0.034685 |
+----+----------+"
    );
    // sum(U.neighbors(1)) and sum(U.neighbors(2)) in U - 0, each node's
    // value its id.
    assert_eq!(
        table(
            &ctx,
            "SELECT id, neighbors_agg FROM neighbors_agg(karate, \
             values => (SELECT src AS id, CAST(src AS DOUBLE) FROM ties \
                        UNION SELECT dst, CAST(dst AS DOUBLE) FROM ties), \
             direction => 'both', agg => 'sum', exclude => [0]) WHERE id IN (0, 1, 2) \
             ORDER BY id"
        )
        .await,
        "\
+----+---------------+
| id | neighbors_agg |
+----+---------------+
| 1  | 112.0         |
| 2  | 128.0         |
+----+---------------+"
    );
}

#[tokio::test]
async fn per_edge_rows_are_the_edge_tables() {
    let ctx = karate().await;
    // nx.bridges(U - 0), each named by its row in the edge table.
    assert_eq!(
        table(&ctx, "SELECT * FROM bridges(karate, exclude => [0])").await,
        "\
+-----+-----+------+
| src | dst | edge |
+-----+-----+------+
| 1   | 17  | 20   |
| 1   | 21  | 22   |
| 3   | 12  | 33   |
+-----+-----+------+"
    );
    // nx.edge_betweenness_centrality(U - 0, normalized=False): 62 edges.
    assert_eq!(
        table(
            &ctx,
            "SELECT src, dst, edge, round(edge_betweenness, 6) AS eb, count(*) OVER () AS n \
             FROM edge_betweenness(karate, direction => 'both', exclude => [0]) \
             ORDER BY eb DESC, edge LIMIT 3"
        )
        .await,
        "\
+-----+-----+------+-----------+----+
| src | dst | edge | eb        | n  |
+-----+-----+------+-----------+----+
| 2   | 32  | 31   | 36.0005   | 62 |
| 13  | 33  | 45   | 35.015218 | 62 |
| 1   | 2   | 16   | 26.087179 | 62 |
+-----+-----+------+-----------+----+"
    );
}

#[tokio::test]
async fn excluded_edges_keep_every_node() {
    let ctx = karate().await;
    // U.remove_edges_from([(0, 31), (32, 33)]);
    // nx.betweenness_centrality(U, normalized=False).
    assert_eq!(
        table(
            &ctx,
            "SELECT id, round(betweenness, 6) AS b FROM betweenness(karate, \
             direction => 'both', \
             exclude_edges => (SELECT * FROM (VALUES (0, 31), (32, 33)) t(src, dst))) \
             ORDER BY b DESC, id LIMIT 5"
        )
        .await,
        "\
+----+------------+
| id | b          |
+----+------------+
| 0  | 213.142674 |
| 33 | 173.655922 |
| 2  | 110.684676 |
| 32 | 83.894322  |
| 8  | 44.616972  |
+----+------------+"
    );
    // Every edge at 11 gone: 11 stays, with degree 0. An edge is a stored
    // row, so (11, 0) names no edge: rows run 0 -> 11.
    assert_eq!(
        table(
            &ctx,
            "SELECT id, degree FROM degree(karate, direction => 'both', \
             exclude_edges => (SELECT src, dst FROM ties WHERE dst = 11)) \
             WHERE id IN (0, 11) ORDER BY id"
        )
        .await,
        "\
+----+--------+
| id | degree |
+----+--------+
| 0  | 15     |
| 11 | 0      |
+----+--------+"
    );
    assert_eq!(
        table(
            &ctx,
            "SELECT degree FROM degree(karate, direction => 'both', \
             exclude_edges => (SELECT * FROM (VALUES (11, 0)) t(src, dst))) WHERE id = 11"
        )
        .await,
        "\
+--------+
| degree |
+--------+
| 1      |
+--------+"
    );
    // Both at once: the nodes' edges and the edges given.
    assert_eq!(
        table(
            &ctx,
            "SELECT n_nodes, n_edges FROM describe(karate, exclude => [0], \
             exclude_edges => (SELECT src, dst FROM ties WHERE src = 1))"
        )
        .await,
        "\
+---------+---------+
| n_nodes | n_edges |
+---------+---------+
| 33      | 54      |
+---------+---------+"
    );
}

#[tokio::test]
async fn messages() {
    let ctx = karate().await;
    for (sql, message) in [
        (
            "SELECT * FROM degree(karate, exclude => [99])",
            "degree(exclude =>): 99 is not a node of graph 'karate'",
        ),
        (
            "SELECT * FROM degree(karate, exclude => 'a')",
            "degree(exclude =>) must be node ids of graph 'karate', which are integers; got 'a'",
        ),
        (
            "SELECT * FROM degree(karate, exclude => (SELECT src, dst FROM ties))",
            "degree(exclude =>) must be a query of one column of node ids; it returns 2 columns",
        ),
        (
            "SELECT * FROM degree(karate, exclude => 1, exclude => 2)",
            "degree() was given 'exclude' more than once",
        ),
        (
            "SELECT * FROM degree(karate, exclude_edges => [1, 2])",
            "degree(exclude_edges =>) must be a query of two columns, the source and \
             destination ids of each edge, as exclude_edges => (SELECT src, dst FROM ...); \
             got [1, 2]",
        ),
        (
            "SELECT * FROM degree(karate, exclude_edges => (SELECT src FROM ties))",
            "degree(exclude_edges =>) must be a query of two columns, the source and \
             destination ids of each edge, as exclude_edges => (SELECT src, dst FROM ...); \
             it returns 1 columns",
        ),
        (
            "SELECT * FROM degree(karate, exclude_edges => (SELECT 1.5, 2.5))",
            "degree(exclude_edges =>) must be node ids of graph 'karate', which are integers; \
             got a column of type Float64",
        ),
    ] {
        assert_eq!(error(&ctx, sql).await, message, "{sql}");
    }
    // Ids from a query that are not nodes are skipped; NULL leaves nothing
    // out.
    for sql in [
        "SELECT count(*) AS n FROM degree(karate, exclude => (SELECT 99))",
        "SELECT count(*) AS n FROM degree(karate, exclude => NULL, exclude_edges => NULL)",
    ] {
        assert_eq!(
            table(&ctx, sql).await,
            "\
+----+
| n  |
+----+
| 34 |
+----+",
            "{sql}"
        );
    }
}

/// A graph large enough that its index renumbers its nodes (#172), so the
/// compacted graph's order and labels are put back in the parent's terms;
/// checked against the same graph built from the kept rows, with the kept
/// nodes as its vertex table.
#[tokio::test]
async fn a_relabelled_index_gives_the_kept_rows_graph() {
    let ctx = new_session();
    for sql in [
        "CREATE VIEW big_edges AS SELECT value % 20011 AS src, \
         (value * 7919 + 13) % 20011 AS dst FROM range(70000)",
        "CREATE VIEW big_nodes AS SELECT DISTINCT src AS id FROM big_edges \
         UNION SELECT DISTINCT dst FROM big_edges",
        "CREATE VIEW kept_nodes AS SELECT id FROM big_nodes WHERE id % 97 <> 0",
        "CREATE VIEW kept_edges AS SELECT * FROM big_edges \
         WHERE src % 97 <> 0 AND dst % 97 <> 0",
        "CREATE VIEW other_edges AS SELECT * FROM big_edges WHERE src % 97 <> 0",
    ] {
        ctx.sql(sql).await.unwrap();
    }
    registry_of(&ctx).put(GraphDef {
        name: "big".into(),
        edges: EdgeTable::new(TableReference::bare("big_edges"), "src", "dst"),
        vertices: None,
    });
    registry_of(&ctx).put(GraphDef {
        name: "kept".into(),
        edges: EdgeTable::new(TableReference::bare("kept_edges"), "src", "dst"),
        vertices: Some(VertexTable::new(TableReference::bare("kept_nodes"), "id")),
    });
    registry_of(&ctx).put(GraphDef {
        name: "other".into(),
        edges: EdgeTable::new(TableReference::bare("other_edges"), "src", "dst"),
        vertices: Some(VertexTable::new(TableReference::bare("big_nodes"), "id")),
    });
    let exclude = "exclude => (SELECT id FROM big_nodes WHERE id % 97 = 0)";
    let same = |sql: String| {
        let ctx = &ctx;
        async move {
            assert_eq!(
                table(ctx, &sql).await,
                "\
+------+
| diff |
+------+
| 0    |
+------+",
                "{sql}"
            );
        }
    };
    same(format!(
        "SELECT count(*) AS diff FROM degree(big, direction => 'both', {exclude}) a \
         FULL JOIN degree(kept, direction => 'both') b USING (id) \
         WHERE a.degree IS DISTINCT FROM b.degree"
    ))
    .await;
    same(format!(
        "SELECT count(*) AS diff FROM pagerank(big, tol => 1e-12, max_iter => 1000, {exclude}) a \
         FULL JOIN pagerank(kept, tol => 1e-12, max_iter => 1000) b USING (id) \
         WHERE a.pagerank IS NULL OR b.pagerank IS NULL OR abs(a.pagerank - b.pagerank) > 1e-12"
    ))
    .await;
    // Edges only: masked out of the parent's index, every node kept.
    same(
        "SELECT count(*) AS diff FROM pagerank(big, tol => 1e-12, max_iter => 1000, \
         exclude_edges => (SELECT src, dst FROM big_edges WHERE src % 97 = 0)) a \
         FULL JOIN pagerank(other, tol => 1e-12, max_iter => 1000) b USING (id) \
         WHERE a.pagerank IS NULL OR b.pagerank IS NULL OR abs(a.pagerank - b.pagerank) > 1e-12"
            .to_string(),
    )
    .await;
    // The same partition: each component of one is one of the other.
    same(format!(
        "SELECT count(DISTINCT (a.connected_components, b.connected_components)) \
         - count(DISTINCT a.connected_components) AS diff \
         FROM connected_components(big, {exclude}) a \
         JOIN connected_components(kept) b USING (id)"
    ))
    .await;
    // In the order the parent's rows come, without the excluded ones, and
    // through a limit, which reads the ids of the rows it keeps only.
    assert_eq!(
        table(
            &ctx,
            &format!(
                "SELECT id, degree FROM degree(big, direction => 'both', {exclude}) \
                 ORDER BY degree DESC, id LIMIT 3"
            )
        )
        .await,
        table(
            &ctx,
            "SELECT id, degree FROM degree(kept, direction => 'both') \
             ORDER BY degree DESC, id LIMIT 3"
        )
        .await
    );
    // Unordered, the kept rows come in the parent's order (on one
    // partition, which nothing reorders).
    ctx.sql("SET datafusion.execution.target_partitions = 1")
        .await
        .unwrap();
    same(format!(
        "SELECT count(*) AS diff FROM \
         (SELECT id, row_number() OVER () AS r FROM degree(big, {exclude})) a \
         JOIN (SELECT id, row_number() OVER () AS r FROM degree(big) \
               WHERE id % 97 <> 0) b USING (r) WHERE a.id <> b.id"
    ))
    .await;
}

/// The traversals leave nodes and edges out as the catalog functions do: an
/// excluded node is not in the graph, so nothing reaches it and a seed,
/// source or target that is one gives no rows; an excluded edge is not
/// followed.
#[tokio::test]
async fn traversals_leave_nodes_and_edges_out() {
    let ctx = karate().await;
    let one = |sql: &'static str, want: &'static str| {
        let ctx = &ctx;
        async move { assert_eq!(table(ctx, sql).await, want, "{sql}") }
    };
    // U.remove_node(2); nx.single_source_shortest_path_length(U, 0,
    // cutoff=2): 22 nodes besides 0, their distances summing to 29.
    one(
        "SELECT count(*) AS n, sum(distance) AS total FROM hop(karate, seeds => [0], \
         steps => 2, direction => 'both', exclude => [2])",
        "\
+----+-------+
| n  | total |
+----+-------+
| 22 | 29    |
+----+-------+",
    )
    .await;
    // An excluded seed starts nothing, and an excluded node is never
    // reached: U.remove_nodes_from([1, 2]);
    // nx.single_source_shortest_path_length(U, 0, cutoff=3) has 31 nodes
    // besides 0.
    one(
        "SELECT count(*) AS n, count(*) FILTER (WHERE id = 2) AS twos FROM hop(karate, \
         seeds => [0, 1], steps => 3, direction => 'both', exclude => [1, 2])",
        "\
+----+------+
| n  | twos |
+----+------+
| 31 | 0    |
+----+------+",
    )
    .await;
    // U.remove_nodes_from([5, 6]): 16 reaches nothing else.
    one(
        "SELECT count(*) AS n FROM shortest_path(karate, source => 16, target => 33, \
         direction => 'both', exclude => (SELECT * FROM (VALUES (5), (6)) t(id)))",
        "\
+---+
| n |
+---+
| 0 |
+---+",
    )
    .await;
    // U.remove_nodes_from([8, 13, 19, 31]); nx.shortest_path_length(U, 0,
    // 33) is 3.
    one(
        "SELECT count(*) AS n, bool_and(src NOT IN (8, 13, 19, 31)) AS around \
         FROM shortest_path(karate, source => 0, target => 33, direction => 'both', \
         exclude => [8, 13, 19, 31])",
        "\
+---+--------+
| n | around |
+---+--------+
| 3 | true   |
+---+--------+",
    )
    .await;
    // U.remove_nodes_from([2, 31, 8, 13]);
    // nx.single_source_shortest_path_length(U, 0): 30 nodes, the farthest
    // at 4, the distances summing to 62.
    one(
        "SELECT count(*) AS n, max(distance) AS far, sum(distance) AS total \
         FROM distances(karate, source => 0, direction => 'both', exclude => [2, 31, 8, 13])",
        "\
+----+-----+-------+
| n  | far | total |
+----+-----+-------+
| 30 | 4.0 | 62.0  |
+----+-----+-------+",
    )
    .await;
    // An excluded source reaches nothing.
    one(
        "SELECT count(*) AS n FROM distances(karate, source => 0, exclude => [0])",
        "\
+---+
| n |
+---+
| 0 |
+---+",
    )
    .await;
    // nx.maximum_flow_value(U, 0, 33) with capacity 1 is 10; without 2, 5;
    // without the edges 0-1, 0-2 and 0-3, 8.
    one(
        "SELECT (SELECT max_flow FROM max_flow(karate, source => 0, target => 33, \
         direction => 'both')) AS whole, \
         (SELECT max_flow FROM max_flow(karate, source => 0, target => 33, \
         direction => 'both', exclude => [2])) AS without_2, \
         (SELECT max_flow FROM max_flow(karate, source => 0, target => 33, \
         direction => 'both', exclude_edges => (SELECT src, dst FROM ties \
         WHERE src = 0 AND dst IN (1, 2, 3)))) AS without_edges",
        "\
+-------+-----------+---------------+
| whole | without_2 | without_edges |
+-------+-----------+---------------+
| 10.0  | 5.0       | 8.0           |
+-------+-----------+---------------+",
    )
    .await;
    // The cut and the edge flows agree with the flow, and pass by no
    // excluded node.
    one(
        "SELECT (SELECT sum(capacity) FROM min_cut(karate, source => 0, target => 33, \
         direction => 'both', exclude => [2])) AS cut, \
         (SELECT sum(flow) FROM max_flow_edges(karate, source => 0, target => 33, \
         direction => 'both', exclude => [2]) WHERE src = 0) AS sent, \
         (SELECT count(*) FROM max_flow_edges(karate, source => 0, target => 33, \
         direction => 'both', exclude => [2]) WHERE src = 2 OR dst = 2) AS through_2",
        "\
+-----+------+-----------+
| cut | sent | through_2 |
+-----+------+-----------+
| 5.0 | 5.0  | 0         |
+-----+------+-----------+",
    )
    .await;
    // An excluded target: no row, as for an id not in the graph.
    one(
        "SELECT count(*) AS n FROM max_flow(karate, source => 0, target => 33, \
         exclude => [33])",
        "\
+---+
| n |
+---+
| 0 |
+---+",
    )
    .await;
    // G.subgraph([0, 1, 2, 3]) has 6 edges; without node 1, 3; without the
    // edge 0 -> 1 too, 2.
    one(
        "SELECT (SELECT count(*) FROM induced_edges(karate, nodes => [0, 1, 2, 3])) AS all_4, \
         (SELECT count(*) FROM induced_edges(karate, nodes => [0, 1, 2, 3], \
         exclude => [1])) AS without_1, \
         (SELECT count(*) FROM induced_edges(karate, nodes => [0, 1, 2, 3], exclude => [3], \
         exclude_edges => (SELECT 0, 1))) AS without_3_and_0_1",
        "\
+-------+-----------+-------------------+
| all_4 | without_1 | without_3_and_0_1 |
+-------+-----------+-------------------+
| 6     | 3         | 2                 |
+-------+-----------+-------------------+",
    )
    .await;
    // A walk never steps onto an excluded node, and starts at none.
    one(
        "SELECT count(*) FILTER (WHERE id IN (1, 2, 3)) AS onto, \
         count(DISTINCT walk_id) AS walks FROM random_walk(karate, seeds => [0, 1], \
         steps => 20, walks_per_node => 50, random_seed => 7, exclude => [1, 2, 3])",
        "\
+------+-------+
| onto | walks |
+------+-------+
| 0    | 50    |
+------+-------+",
    )
    .await;
    // EXPLAIN shows them, and messages name the traversal.
    let plan = table(
        &ctx,
        "EXPLAIN SELECT * FROM hop(karate, seeds => [0], exclude => [2])",
    )
    .await;
    assert!(plan.contains("exclude=[2]"), "{plan}");
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM hop(karate, seeds => [0], exclude => [99])"
        )
        .await,
        "hop(exclude =>): 99 is not a node of graph 'karate'"
    );
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM shortest_path(karate, source => 0, target => 1, exclude_edges => [1])"
        )
        .await,
        "shortest_path(exclude_edges =>) must be a query of two columns, the source and \
         destination ids of each edge, as exclude_edges => (SELECT src, dst FROM ...); got [1]"
    );
}

/// articulation_points' weight stranded (URSA-163), against NetworkX: for
/// each articulation point v of U, the pieces of v's component without v
/// (nx.connected_components of the rest), all but the largest (most nodes,
/// then most weight), their weights summed. Each node weighs id * id.
#[tokio::test]
async fn stranded_weight() {
    let ctx = karate().await;
    let weights = "values => (SELECT id, id * id FROM (SELECT DISTINCT src AS id FROM ties \
                   UNION SELECT dst FROM ties))";
    let points = |extra: &str| {
        format!(
            "SELECT id, pieces, stranded, stranded_weight FROM articulation_points(karate, \
             {extra}) WHERE articulation_point ORDER BY id"
        )
    };
    assert_eq!(
        table(&ctx, &points(weights)).await,
        "\
+----+--------+----------+-----------------+
| id | pieces | stranded | stranded_weight |
+----+--------+----------+-----------------+
| 0  | 3      | 6        | 554.0           |
+----+--------+----------+-----------------+"
    );
    // With hubs closed: U.remove_nodes_from([0, 33]).
    assert_eq!(
        table(&ctx, &points(&format!("{weights}, exclude => [0, 33]"))).await,
        "\
+----+--------+----------+-----------------+
| id | pieces | stranded | stranded_weight |
+----+--------+----------+-----------------+
| 1  | 4      | 3        | 1091.0          |
| 2  | 2      | 1        | 81.0            |
| 3  | 2      | 1        | 144.0           |
| 29 | 2      | 1        | 676.0           |
| 32 | 6      | 5        | 1629.0          |
+----+--------+----------+-----------------+"
    );
    // A node with no value weighs nothing; a node that cuts nothing strands
    // nothing.
    assert_eq!(
        table(
            &ctx,
            "SELECT sum(stranded_weight) FILTER (WHERE NOT articulation_point) AS others, \
             max(stranded_weight) AS most FROM articulation_points(karate, \
             values => (SELECT 4 AS id, 1000.0 AS w))"
        )
        .await,
        "\
+--------+--------+
| others | most   |
+--------+--------+
| 0.0    | 1000.0 |
+--------+--------+"
    );
    // Without node values, no column; NULL gives none.
    for sql in [
        "SELECT * FROM articulation_points(karate) LIMIT 1",
        "SELECT * FROM articulation_points(karate, values => NULL) LIMIT 1",
    ] {
        let t = table(&ctx, sql).await;
        assert!(!t.contains("stranded_weight"), "{sql}: {t}");
    }
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM articulation_points(karate, values => (SELECT src, 'x' FROM ties))"
        )
        .await,
        "articulation_points(values =>): the node weights must be numbers; got a column of \
         type Utf8"
    );
}
