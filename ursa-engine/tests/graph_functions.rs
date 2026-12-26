//! Graph algorithms as table functions: planning, errors, and the index cache.
//!
//! Graphs are defined through the session's registry, as `CREATE PROPERTY
//! GRAPH` does, over views of CSV files.

use std::path::{Path, PathBuf};

use datafusion::arrow::util::pretty::pretty_format_batches;
use datafusion::common::TableReference;
use datafusion::error::Result;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{index_builds, registry_of, EdgeTable, GraphDef};
use ursa_engine::{new_session, user_message};

fn data(file: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../datasets")
        .join(file)
}

/// Define `graph` over a view `view` of the CSV at `path`, with endpoints
/// `src` and `dst`.
async fn define(ctx: &SessionContext, graph: &str, view: &str, path: &Path) {
    ctx.sql(&format!(
        "CREATE OR REPLACE VIEW {view} AS SELECT * FROM '{}'",
        path.display()
    ))
    .await
    .unwrap();
    registry_of(ctx).put(GraphDef {
        name: graph.into(),
        edges: EdgeTable::new(TableReference::bare(view), "src", "dst"),
        vertices: None,
    });
}

async fn karate() -> SessionContext {
    let ctx = new_session();
    define(&ctx, "karate", "ties", &data("karate_edges.csv")).await;
    ctx
}

async fn table(ctx: &SessionContext, sql: &str) -> Result<String> {
    let batches = ctx.sql(sql).await?.collect().await?;
    Ok(pretty_format_batches(&batches)?.to_string())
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

/// Getting Started, "Run an algorithm".
#[tokio::test]
async fn run_an_algorithm_matches_getting_started() {
    let ctx = karate().await;
    let out = table(
        &ctx,
        "SELECT id, round(pagerank, 4) AS pagerank \
         FROM pagerank(karate, direction => 'both') \
         ORDER BY pagerank DESC LIMIT 5",
    )
    .await
    .unwrap();
    assert_eq!(
        out,
        "\
+----+----------+
| id | pagerank |
+----+----------+
| 33 | 0.1009   |
| 0  | 0.097    |
| 32 | 0.0717   |
| 2  | 0.0571   |
| 1  | 0.0529   |
+----+----------+"
    );
}

/// An algorithm's rows come in batches of the session's batch size, not as
/// one batch (URSA-76): over a graph with more nodes than that, several, of
/// that many rows at most, which together are the one batch's rows in its
/// order. A result of no more rows than the batch size is one batch.
#[tokio::test]
async fn an_algorithm_gives_its_rows_in_batches_of_the_batch_size() {
    use datafusion::arrow::compute::concat_batches;

    async fn session(batch_size: Option<usize>) -> SessionContext {
        let ctx = karate().await;
        // String ids: a slice of a string column reads the same too.
        let lesmis = data("lesmis_edges.csv");
        define(&ctx, "lesmis", "lesmis_edges", &lesmis).await;
        if let Some(rows) = batch_size {
            ctx.sql(&format!("SET datafusion.execution.batch_size = {rows}"))
                .await
                .unwrap();
        }
        ctx
    }
    let (whole, small) = (session(None).await, session(Some(8)).await);
    for (sql, nodes) in [
        ("SELECT * FROM pagerank(karate)", 34),
        ("SELECT * FROM connected_components(karate)", 34),
        (
            "SELECT * FROM algorithms(karate, pagerank(), degree(direction => 'both'))",
            34,
        ),
        ("SELECT * FROM degree(lesmis, direction => 'both')", 77),
        ("SELECT * FROM describe(karate)", 1),
    ] {
        let one = whole.sql(sql).await.unwrap().collect().await.unwrap();
        assert_eq!(one.len(), 1, "{sql}");
        assert_eq!(one[0].num_rows(), nodes, "{sql}");
        let many = small.sql(sql).await.unwrap().collect().await.unwrap();
        assert_eq!(many.len(), nodes.div_ceil(8), "{sql}");
        assert!(many.iter().all(|b| b.num_rows() <= 8), "{sql}");
        assert!(
            many[..many.len() - 1].iter().all(|b| b.num_rows() == 8),
            "{sql}"
        );
        assert_eq!(
            concat_batches(&one[0].schema(), &many).unwrap(),
            one[0],
            "{sql}"
        );
    }
    // The operators above it see every row.
    let sql = "SELECT count(*) AS n, count(DISTINCT id) AS ids FROM pagerank(karate)";
    assert_eq!(
        table(&small, sql).await.unwrap(),
        table(&whole, sql).await.unwrap()
    );
}

/// `louvain(g, parallel => true)` (#387): a community per node, the same as
/// a column of `algorithms()`, and only a boolean is accepted.
#[tokio::test]
async fn louvain_runs_in_parallel_on_request() {
    let ctx = karate().await;
    let alone = table(
        &ctx,
        "SELECT id, louvain FROM louvain(karate, seed => 1, parallel => true) ORDER BY id",
    )
    .await
    .unwrap();
    let within = table(
        &ctx,
        "SELECT id, c AS louvain FROM algorithms(karate, c => louvain(seed => 1, parallel => true)) \
         ORDER BY id",
    )
    .await
    .unwrap();
    assert_eq!(alone, within);
    let count = table(
        &ctx,
        "SELECT count(*) AS n, count(DISTINCT louvain) > 1 AS split \
         FROM louvain(karate, parallel => true)",
    )
    .await
    .unwrap();
    assert!(count.contains("| 34 | true  |"), "{count}");
    assert_eq!(
        error(&ctx, "SELECT * FROM louvain(karate, parallel => 1)").await,
        "louvain(parallel =>) must be a boolean or NULL; got 1"
    );
}

/// `label_propagation(g, parallel => true)` (#453): a label per node, the
/// same as a column of `algorithms()`, and only a boolean is accepted. Karate
/// has at most 64 nodes, so each sub-round holds one node and the labels are
/// the serial run's.
#[tokio::test]
async fn label_propagation_runs_in_parallel_on_request() {
    let ctx = karate().await;
    let alone = table(
        &ctx,
        "SELECT id, label_propagation FROM label_propagation(karate, seed => 1, parallel => true) \
         ORDER BY id",
    )
    .await
    .unwrap();
    let within = table(
        &ctx,
        "SELECT id, c AS label_propagation FROM algorithms(karate, \
         c => label_propagation(seed => 1, parallel => true)) ORDER BY id",
    )
    .await
    .unwrap();
    assert_eq!(alone, within);
    let serial = table(
        &ctx,
        "SELECT id, label_propagation FROM label_propagation(karate, seed => 1) ORDER BY id",
    )
    .await
    .unwrap();
    assert_eq!(alone, serial);
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM label_propagation(karate, parallel => 1)"
        )
        .await,
        "label_propagation(parallel =>) must be a boolean; got 1"
    );
}

/// Getting Started, "Combine algorithms and attributes", with the node
/// attributes read from a view of the file (`karate.nodes` belongs to the
/// graph DDL), and the joins written with `ON`: DataFusion 55 cannot plan a
/// chain of four `USING` joins, for plain tables too (see
/// `four_using_joins_are_ambiguous_in_datafusion`).
#[tokio::test]
async fn combine_algorithms_and_attributes() {
    let ctx = karate().await;
    ctx.sql(&format!(
        "CREATE VIEW members AS SELECT * FROM '{}'",
        data("karate_nodes.csv").display()
    ))
    .await
    .unwrap();
    let out = table(
        &ctx,
        "SELECT m.id, club, degree, triangle_count AS triangles, louvain AS community \
         FROM members AS m \
         JOIN degree(karate, direction => 'both') AS d ON d.id = m.id \
         JOIN triangle_count(karate)               AS t ON t.id = m.id \
         JOIN louvain(karate, seed => 1)           AS l ON l.id = m.id \
         ORDER BY degree DESC \
         LIMIT 5",
    )
    .await
    .unwrap();
    assert_eq!(
        out,
        "\
+----+---------+--------+-----------+-----------+
| id | club    | degree | triangles | community |
+----+---------+--------+-----------+-----------+
| 33 | Officer | 17     | 15        | 2         |
| 0  | Mr. Hi  | 16     | 18        | 0         |
| 32 | Officer | 12     | 13        | 2         |
| 2  | Mr. Hi  | 10     | 11        | 0         |
| 1  | Mr. Hi  | 9      | 12        | 0         |
+----+---------+--------+-----------+-----------+"
    );
    // Three algorithms, one graph, one query: one index.
    assert_eq!(index_builds(&ctx), 1);
}

/// The DataFusion limitation the test above works around. When this fails,
/// DataFusion has fixed it: run the Getting Started query as written.
#[tokio::test]
async fn four_using_joins_are_ambiguous_in_datafusion() {
    let ctx = new_session();
    let message = error(
        &ctx,
        "WITH a AS (SELECT 1 AS id), b AS (SELECT 1 AS id), c AS (SELECT 1 AS id), \
         d AS (SELECT 1 AS id) \
         SELECT a.id FROM a JOIN b USING (id) JOIN c USING (id) JOIN d USING (id)",
    )
    .await;
    assert_eq!(message, "Ambiguous reference to unqualified field id");
}

#[tokio::test]
async fn three_queries_build_the_index_once() {
    let ctx = karate().await;
    for sql in [
        "SELECT * FROM pagerank(karate)",
        "SELECT * FROM degree(karate, direction => 'in')",
        "SELECT * FROM connected_components(karate, mode => 'strong')",
    ] {
        table(&ctx, sql).await.unwrap();
    }
    assert_eq!(index_builds(&ctx), 1);
    // Two graphs over the same edges share it too: the key is the edges.
    define(&ctx, "club", "ties", &data("karate_edges.csv")).await;
    table(&ctx, "SELECT * FROM triangle_count(club)")
        .await
        .unwrap();
    assert_eq!(index_builds(&ctx), 1);
}

#[tokio::test]
async fn rewriting_the_file_rebuilds_the_index() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("edges.csv");
    std::fs::write(&path, "src,dst\n1,2\n2,3\n").unwrap();
    let ctx = new_session();
    define(&ctx, "g", "e", &path).await;
    let sql = "SELECT id, degree FROM degree(g, direction => 'both') ORDER BY id";
    let before = table(&ctx, sql).await.unwrap();
    assert!(before.contains("| 3  | 1      |"), "{before}");
    table(&ctx, sql).await.unwrap();
    assert_eq!(index_builds(&ctx), 1);

    // Same schema, new contents (and a new size and modification time).
    std::fs::write(&path, "src,dst\n1,2\n2,3\n3,1\n3,4\n").unwrap();
    let after = table(&ctx, sql).await.unwrap();
    assert_eq!(index_builds(&ctx), 2);
    assert_eq!(
        after,
        "\
+----+--------+
| id | degree |
+----+--------+
| 1  | 2      |
| 2  | 2      |
| 3  | 3      |
| 4  | 1      |
+----+--------+"
    );
    table(&ctx, sql).await.unwrap();
    assert_eq!(index_builds(&ctx), 2);
}

#[tokio::test]
async fn a_filtered_view_is_a_subgraph_with_its_own_index() {
    let ctx = karate().await;
    ctx.sql("CREATE VIEW near AS SELECT * FROM ties WHERE src < 10 AND dst < 10")
        .await
        .unwrap();
    registry_of(&ctx).put(GraphDef {
        name: "near".into(),
        edges: EdgeTable::new(TableReference::bare("near"), "src", "dst"),
        vertices: None,
    });
    let out = table(
        &ctx,
        "SELECT count(*) AS n, max(id) AS top FROM degree(near)",
    )
    .await
    .unwrap();
    assert!(out.contains("| 10 | 9   |"), "{out}");
    table(&ctx, "SELECT * FROM degree(karate)").await.unwrap();
    assert_eq!(index_builds(&ctx), 2);
}

#[tokio::test]
async fn the_scan_reads_only_the_endpoints() {
    let ctx = new_session();
    define(&ctx, "lesmis", "scenes", &data("lesmis_edges.csv")).await;
    let plan = table(&ctx, "EXPLAIN SELECT * FROM degree(lesmis)")
        .await
        .unwrap();
    assert!(plan.contains("GraphAlgorithm: graph=lesmis"), "{plan}");
    assert!(plan.contains("GraphAlgorithmExec: graph=lesmis"), "{plan}");
    // lesmis_edges.csv has src, dst and weight; only the endpoints are read.
    assert!(plan.contains("projection=[src, dst]"), "{plan}");
    assert!(!plan.contains("weight"), "{plan}");
}

#[tokio::test]
async fn aliases_and_schema() {
    let ctx = karate().await;
    let out = table(
        &ctx,
        "SELECT p.id, p.pagerank > 0 AS positive FROM pagerank(karate) AS p WHERE p.id = 0",
    )
    .await
    .unwrap();
    assert!(out.contains("| 0  | true     |"), "{out}");
    let schema = table(&ctx, "DESCRIBE SELECT * FROM pagerank(karate)")
        .await
        .unwrap();
    assert!(
        schema.contains("| id          | Int64     | NO          |"),
        "{schema}"
    );
    assert!(
        schema.contains("| pagerank    | Float64   | NO          |"),
        "{schema}"
    );
    // Function and graph names are identifiers, normalized as table names are.
    table(&ctx, "SELECT * FROM PageRank(KARATE)").await.unwrap();
}

/// A hub of a large graph is in more triangles than a `u32` counts, so the
/// column is unsigned 64-bit, as planned and as returned, from the function
/// and from `algorithms` (URSA-68).
#[tokio::test]
async fn triangle_counts_are_unsigned_64_bit() {
    use datafusion::arrow::array::UInt64Array;
    use datafusion::arrow::datatypes::DataType;
    let ctx = karate().await;
    for (sql, column) in [
        ("SELECT * FROM triangle_count(karate)", "triangle_count"),
        (
            "SELECT * FROM algorithms(karate, triangles => triangle_count())",
            "triangles",
        ),
    ] {
        let frame = ctx.sql(sql).await.unwrap();
        let planned = frame.schema().as_arrow().clone();
        assert_eq!(
            planned.field_with_name(column).unwrap().data_type(),
            &DataType::UInt64,
            "{sql}"
        );
        let batches = frame.collect().await.unwrap();
        let mut total = 0;
        for batch in &batches {
            let counts = batch.column_by_name(column).unwrap();
            assert_eq!(counts.data_type(), &DataType::UInt64, "{sql}");
            let counts = counts.as_any().downcast_ref::<UInt64Array>().unwrap();
            total += counts.values().iter().sum::<u64>();
        }
        // The karate club has 45 triangles, each counted at its three nodes.
        assert_eq!(total, 3 * 45, "{sql}");
    }
}

#[tokio::test]
async fn string_ids_keep_their_type() {
    let ctx = new_session();
    define(
        &ctx,
        "florentine",
        "marriages",
        &data("florentine_edges.csv"),
    )
    .await;
    let out = table(
        &ctx,
        "SELECT id, degree FROM degree(florentine, direction => 'both') \
         ORDER BY degree DESC, id LIMIT 2",
    )
    .await
    .unwrap();
    assert_eq!(
        out,
        "\
+----------+--------+
| id       | degree |
+----------+--------+
| Medici   | 6      |
| Guadagni | 4      |
+----------+--------+"
    );
}

#[tokio::test]
async fn planning_errors() {
    let ctx = karate().await;
    for (sql, expected) in [
        (
            "SELECT * FROM pagerank(karete)",
            "graph 'karete' does not exist; did you mean 'karate'?",
        ),
        (
            "SELECT * FROM pagerank(social)",
            "graph 'social' does not exist. The graphs are: karate",
        ),
        (
            "SELECT * FROM pagerenk(karate)",
            "there is no graph function 'pagerenk'; did you mean 'pagerank'?",
        ),
        (
            "SELECT * FROM bellman_ford(karate)",
            "there is no graph function 'bellman_ford'. The graph functions are: degree, \
             pagerank, connected_components, triangle_count, clustering_coefficient, \
             betweenness, closeness, harmonic, label_propagation, louvain, leiden, articulation_points, bridges, biconnected_components, \
             edge_betweenness, spanning_tree, core_number, edge_support, truss_number, local_bridges, strength, eigenvector, katz, fiedler, robustness, hits, \
             avg_neighbor_degree, eccentricity, node_reciprocity, directed_triangles, trophic_level, reaching_centrality, constraint, effective_size, \
             local_efficiency, coloring, independent_set, fastrp, layout_fa2, layout_fr, neighbors_agg, density, avg_path_length, \
             diameter, transitivity, assortativity, algebraic_connectivity, efficiency, reciprocity, trophic_incoherence, flow_hierarchy, global_reaching_centrality, describe, hop, shortest_path, distances, random_walk, \
             induced_edges, max_flow, max_flow_edges, min_cut, node_connectivity, min_node_cut, global_min_cut, personalized_pagerank, \
             topological_sort, find_cycle, longest_path, node_similarity, \
             k_shortest_paths, all_shortest_paths, bipartite_projection, bipartite_sets, \
             max_matching, modularity, community_stats, mixing_matrix, rich_club, dyad_census, triad_census, \
             betweenness_subset, edge_betweenness_subset, group_betweenness, maximal_cliques, rewire, temporal_reach, earliest_arrival, cascade, cascade_size, sir, influence_maximization, voterank, closeness_top_k, harmonic_top_k, brokerage_roles, algorithms",
        ),
        (
            "SELECT * FROM dijkstra(karate)",
            "dijkstra() is DuckPGQ's name, which Ursa does not run yet; for the cheapest \
             distance from one source, call distances(g, <vertex table>, <edge table>, source \
             => …, weight => <column>), which returns a row for each node it reaches",
        ),
        (
            "SELECT * FROM shortest_paths(karate)",
            "there is no graph function 'shortest_paths'; did you mean 'shortest_path'?",
        ),
        (
            "SELECT * FROM pagerank(karate, dampng => 0.9)",
            "pagerank() has no parameter 'dampng'; did you mean 'damping'? Its parameters are: \
             damping, max_iter, tol, weight, direction, exclude, exclude_edges, partition",
        ),
        // The parameters every call takes, besides the function's own.
        (
            "SELECT * FROM connected_components(karate, excludes => [0])",
            "connected_components() has no parameter 'excludes'; did you mean 'exclude'? Its \
             parameters are: mode, exclude, exclude_edges, partition",
        ),
        (
            "SELECT * FROM hop(karate, seeds => [0], excluded => [1])",
            "hop() has no parameter 'excluded'; did you mean 'exclude'? Its parameters are: \
             seeds, steps, direction, per_seed, exclude, exclude_edges",
        ),
        (
            "SELECT * FROM algorithms(karate, degree(), excludes => [0])",
            "algorithms(): each argument after the graph is a call to a per-node graph \
             function, as degree() or name => louvain(seed => 1); got excludes => [0]; \
             did you mean 'exclude'?",
        ),
        (
            "SELECT * FROM pagerank(karate, damping => 0.9, damping => 0.8)",
            "pagerank() was given 'damping' more than once",
        ),
        (
            "SELECT * FROM pagerank(karate, damping => 'high')",
            "pagerank(damping =>) must be a number; got 'high'",
        ),
        (
            "SELECT * FROM pagerank(karate, max_iter => -1)",
            "pagerank(max_iter =>) must be a non-negative integer below 2^32; got -1",
        ),
        // A number outside a parameter's range (#416) used to give a
        // plausible-looking result: a negative PageRank, the start vector.
        (
            "SELECT * FROM pagerank(karate, damping => -1)",
            "pagerank(damping =>) must be between 0 and 1; got -1",
        ),
        (
            "SELECT * FROM pagerank(karate, damping => 1.5)",
            "pagerank(damping =>) must be between 0 and 1; got 1.5",
        ),
        (
            "SELECT * FROM pagerank(karate, max_iter => 0)",
            "pagerank(max_iter =>) must be at least 1; got 0",
        ),
        (
            "SELECT * FROM pagerank(karate, tol => -1)",
            "pagerank(tol =>) must be at least 0; got -1",
        ),
        (
            "SELECT * FROM betweenness(karate, sample => 2)",
            "betweenness(sample =>) must be above 0 and at most 1; got 2",
        ),
        (
            "SELECT * FROM betweenness(karate, sample => -1)",
            "betweenness(sample =>) must be above 0 and at most 1; got -1",
        ),
        (
            "SELECT * FROM closeness(karate, sample => 0)",
            "closeness(sample =>) must be above 0 and at most 1; got 0",
        ),
        (
            "SELECT * FROM closeness(karate, sample => 64)",
            "closeness(sample =>) must be above 0 and at most 1; got 64",
        ),
        (
            "SELECT * FROM avg_path_length(karate, sample => 5)",
            "avg_path_length(sample =>) must be above 0 and at most 1; got 5",
        ),
        (
            "SELECT * FROM louvain(karate, resolution => -1)",
            "louvain(resolution =>) must be above 0; got -1",
        ),
        (
            "SELECT * FROM label_propagation(karate, max_iter => 0)",
            "label_propagation(max_iter =>) must be at least 1; got 0",
        ),
        (
            "SELECT * FROM algorithms(karate, pagerank(damping => -1))",
            "algorithms(): pagerank(damping =>) must be between 0 and 1; got -1",
        ),
        (
            "SELECT * FROM pagerank(karate, direction => 'up')",
            "pagerank(direction => 'up') is not supported; use one of 'out', 'in', 'both'",
        ),
        (
            "SELECT * FROM pagerank(karate, damping => 1 - 0.1)",
            "pagerank(damping =>) must be a literal (a number, a string, a boolean or NULL); got \
             1 - 0.1",
        ),
        (
            "SELECT * FROM pagerank()",
            "pagerank() needs a graph as its first argument: pagerank(<graph>, damping => 0.85, \
             max_iter => 100, tol => 1e-6, weight => NULL, direction => 'out')",
        ),
        (
            "SELECT * FROM pagerank(damping => 0.9)",
            "pagerank() needs a graph as its first argument: pagerank(<graph>, damping => 0.85, \
             max_iter => 100, tol => 1e-6, weight => NULL, direction => 'out')",
        ),
        (
            "SELECT * FROM pagerank('karat')",
            "graph 'karat' does not exist; did you mean 'karate'?",
        ),
        (
            "SELECT * FROM pagerank(karate.edges)",
            "the first argument of pagerank() must be the name of a graph; got karate.edges",
        ),
        (
            "SELECT * FROM pagerank(karate, 0.9)",
            "pagerank() takes its parameters by name, as name => value; got 0.9. Write \
             pagerank(<graph>, damping => 0.85, max_iter => 100, tol => 1e-6, weight => NULL, direction => 'out')",
        ),
        (
            "SELECT * FROM triangle_count(karate, direction => 'both')",
            "triangle_count() has no parameter 'direction'. Its parameters are: exclude, exclude_edges, \
             partition",
        ),
    ] {
        assert_eq!(error(&ctx, sql).await, expected, "{sql}");
    }
    // A table function that is not a graph function is DataFusion's.
    let out = table(&ctx, "SELECT count(*) AS n FROM generate_series(1, 3)")
        .await
        .unwrap();
    assert!(out.contains("| 3 |"), "{out}");
}

/// An edge with a NULL source or destination is not part of the graph, with
/// or without a vertex table (#336): it is dropped and counted, and its other
/// end is no node by it. (Until 0.13 this was an error without a vertex
/// table.)
#[tokio::test]
async fn null_endpoints_are_dropped_and_counted() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("edges.csv");
    std::fs::write(&path, "src,dst\n1,2\n2,\n,3\n").unwrap();
    let ctx = new_session();
    define(&ctx, "g", "e", &path).await;
    let out = table(&ctx, "SELECT * FROM degree(g) ORDER BY id")
        .await
        .unwrap();
    assert_eq!(
        out,
        "\
+----+--------+
| id | degree |
+----+--------+
| 1  | 1      |
| 2  | 0      |
+----+--------+"
    );
    let out = table(
        &ctx,
        "SELECT n_nodes, n_edges, n_dropped_edges FROM describe(g)",
    )
    .await
    .unwrap();
    assert!(
        out.contains("| 2       | 1       | 2               |"),
        "{out}"
    );
}

#[tokio::test]
async fn an_empty_edge_set_has_no_nodes() {
    let ctx = karate().await;
    let out = table(
        &ctx,
        "SELECT count(*) AS n FROM (SELECT * FROM pagerank(karate) WHERE id < 0)",
    )
    .await
    .unwrap();
    assert!(out.contains("| 0 |"), "{out}");
    ctx.sql("CREATE VIEW none AS SELECT * FROM ties WHERE src < 0")
        .await
        .unwrap();
    registry_of(&ctx).put(GraphDef {
        name: "empty".into(),
        edges: EdgeTable::new(TableReference::bare("none"), "src", "dst"),
        vertices: None,
    });
    for f in [
        "degree",
        "pagerank",
        "connected_components",
        "triangle_count",
        "louvain",
    ] {
        let out = table(&ctx, &format!("SELECT count(*) AS n FROM {f}(empty)"))
            .await
            .unwrap();
        assert!(out.contains("| 0 |"), "{f}: {out}");
    }
}

/// #415: `name = value` and `name := value` are `name => value`, at the top
/// level and inside `algorithms()`.
#[tokio::test]
async fn named_arguments_take_any_operator() {
    let ctx = karate().await;
    let arrow = table(
        &ctx,
        "SELECT * FROM pagerank(karate, damping => 0.5, direction => 'both') ORDER BY id LIMIT 3",
    )
    .await
    .unwrap();
    for sql in [
        "SELECT * FROM pagerank(karate, damping = 0.5, direction = 'both') ORDER BY id LIMIT 3",
        "SELECT * FROM pagerank(karate, damping := 0.5, direction := 'both') ORDER BY id LIMIT 3",
        "SELECT * FROM pagerank(karate, damping = 0.5, direction => 'both') ORDER BY id LIMIT 3",
    ] {
        assert_eq!(table(&ctx, sql).await.unwrap(), arrow, "{sql}");
    }
    let nested = table(
        &ctx,
        "SELECT * FROM algorithms(karate, c => louvain(seed => 1), degree(direction => 'in')) \
         ORDER BY id LIMIT 3",
    )
    .await
    .unwrap();
    assert_eq!(
        table(
            &ctx,
            "SELECT * FROM algorithms(karate, c = louvain(seed := 1), degree(direction = 'in')) \
             ORDER BY id LIMIT 3",
        )
        .await
        .unwrap(),
        nested
    );
    let hop = "SELECT * FROM hop(karate, seeds => [0], steps => 2) ORDER BY seed, id";
    assert_eq!(
        table(
            &ctx,
            "SELECT * FROM hop(karate, seeds = [0], steps := 2) ORDER BY seed, id"
        )
        .await
        .unwrap(),
        table(&ctx, hop).await.unwrap()
    );
    assert_eq!(
        error(&ctx, "SELECT * FROM pagerank(karate, dampng = 0.5)").await,
        "pagerank() has no parameter 'dampng'; did you mean 'damping'? Its parameters are: \
         damping, max_iter, tol, weight, direction, exclude, exclude_edges, partition"
    );
}

/// #415: a direction in any case; 'undirected' is pointed to 'both';
/// `pagerank` and `betweenness` take 'in', the reversed graph.
#[tokio::test]
async fn directions_in_any_case_and_in_for_pagerank() {
    let ctx = karate().await;
    let both = table(
        &ctx,
        "SELECT * FROM degree(karate, direction => 'both') ORDER BY id",
    )
    .await
    .unwrap();
    for text in ["BOTH", "Both"] {
        let sql = format!("SELECT * FROM degree(karate, direction => '{text}') ORDER BY id");
        assert_eq!(table(&ctx, &sql).await.unwrap(), both, "{text}");
    }
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM degree(karate, direction => 'undirected')"
        )
        .await,
        "degree(direction => 'undirected') is not supported; use 'both', which reads every \
         edge both ways (the undirected view)"
    );
    // 'in' is the stored rows reversed.
    ctx.sql("CREATE VIEW reversed AS SELECT dst AS src, src AS dst FROM ties")
        .await
        .unwrap();
    registry_of(&ctx).put(GraphDef {
        name: "reversed".into(),
        edges: EdgeTable::new(TableReference::bare("reversed"), "src", "dst"),
        vertices: None,
    });
    for (function, args) in [
        ("pagerank", "max_iter => 200, tol => 1e-12"),
        ("betweenness", "seed => 1"),
    ] {
        let rows = |graph: &str, direction: &str| {
            format!(
                "SELECT id, round({function}, 9) AS v FROM {function}({graph}, {args}, \
                 direction => '{direction}') ORDER BY id"
            )
        };
        assert_eq!(
            table(&ctx, &rows("karate", "in")).await.unwrap(),
            table(&ctx, &rows("reversed", "out")).await.unwrap(),
            "{function}"
        );
    }
}

/// The line of `sql`'s physical plan that runs the graph function.
async fn operator(ctx: &SessionContext, sql: &str) -> String {
    let plan = table(ctx, &format!("EXPLAIN {sql}")).await.unwrap();
    let line = plan
        .lines()
        .find(|line| line.contains("GraphAlgorithmExec: "))
        .unwrap_or_else(|| panic!("no graph operator in {plan}"));
    let line = &line[line.find("GraphAlgorithmExec: ").expect("found above")..];
    line.trim_end_matches(|c: char| c == '|' || c.is_whitespace())
        .to_string()
}

/// A graph function builds only the columns the query reads (URSA-76): the
/// plan's operator says which (`projection=[...]`), for `count(*)` none, and
/// says nothing when the query reads them all, as before. What it gives is
/// what the whole result has in those columns, rows in the same order,
/// integer and string ids alike.
#[tokio::test]
async fn a_graph_function_builds_only_the_columns_the_query_reads() {
    use datafusion::arrow::compute::concat_batches;

    let ctx = karate().await;
    define(&ctx, "lesmis", "lesmis_edges", &data("lesmis_edges.csv")).await;
    let pagerank = "GraphAlgorithmExec: graph=karate, outputs=[pagerank(damping => 0.85, \
                    max_iter => 100, tol => 1e-6, direction => 'out')]";
    for (sql, projection) in [
        ("SELECT count(*) FROM pagerank(karate)", ", projection=[]"),
        (
            "SELECT pagerank FROM pagerank(karate)",
            ", projection=[pagerank]",
        ),
        ("SELECT id FROM pagerank(karate)", ", projection=[id]"),
        (
            "SELECT count(DISTINCT pagerank) FROM pagerank(karate)",
            ", projection=[pagerank]",
        ),
        // A top-k sort's ties settled by each row's number (URSA-108).
        (
            "SELECT pagerank FROM pagerank(karate) ORDER BY pagerank DESC LIMIT 3",
            ", projection=[pagerank], row_numbers=[__ursa_row]",
        ),
        (
            "SELECT pagerank * 2 AS twice FROM pagerank(karate) WHERE pagerank > 0.05",
            ", projection=[pagerank]",
        ),
        // Every column is read: the operator is as it was.
        ("SELECT * FROM pagerank(karate)", ""),
        ("SELECT pagerank, id FROM pagerank(karate)", ""),
        // ... and its ids are read for the three rows kept (URSA-98).
        (
            "SELECT * FROM pagerank(karate) ORDER BY pagerank DESC LIMIT 3",
            ", node_numbers=[id], row_numbers=[__ursa_row]",
        ),
        (
            "SELECT id FROM pagerank(karate) ORDER BY pagerank DESC LIMIT 3",
            ", node_numbers=[id], row_numbers=[__ursa_row]",
        ),
        ("SELECT id FROM pagerank(karate) WHERE pagerank > 0.05", ""),
    ] {
        assert_eq!(
            operator(&ctx, sql).await,
            format!("{pagerank}{projection}"),
            "{sql}"
        );
    }
    // Some of several functions' columns, in the function's order.
    let several = "algorithms(karate, pagerank(), degree(direction => 'both'), triangle_count())";
    for (columns, projection) in [
        ("degree", "projection=[degree]"),
        ("triangle_count, id", "projection=[id, triangle_count]"),
        ("pagerank + degree AS x", "projection=[pagerank, degree]"),
    ] {
        let line = operator(&ctx, &format!("SELECT {columns} FROM {several}")).await;
        assert!(
            line.ends_with(&format!("triangle_count()], {projection}")),
            "{line}"
        );
    }
    let line = operator(&ctx, &format!("SELECT * FROM {several}")).await;
    assert!(line.ends_with("triangle_count()]"), "{line}");
    // A result of one row that is not per node.
    let line = operator(&ctx, "SELECT n_edges FROM describe(karate)").await;
    assert!(line.ends_with(", projection=[n_edges]"), "{line}");

    // The rows: those of the whole result, in its order.
    let collect = |sql: String| {
        let ctx = ctx.clone();
        async move {
            let frame = ctx.sql(&sql).await.unwrap();
            let schema = std::sync::Arc::new(frame.schema().as_arrow().clone());
            concat_batches(&schema, &frame.collect().await.unwrap()).unwrap()
        }
    };
    for (function, nodes) in [
        ("pagerank(karate)", 34),
        (
            "algorithms(karate, pagerank(), degree(direction => 'both'), triangle_count())",
            34,
        ),
        ("connected_components(lesmis)", 77),
        ("algorithms(lesmis, degree(), louvain(seed => 1))", 77),
        ("describe(karate)", 1),
    ] {
        let whole = collect(format!("SELECT * FROM {function}")).await;
        assert_eq!(whole.num_rows(), nodes, "{function}");
        let schema = whole.schema();
        for (i, field) in schema.fields().iter().enumerate() {
            let one = collect(format!("SELECT \"{}\" FROM {function}", field.name())).await;
            assert_eq!(one.num_columns(), 1, "{function}");
            assert_eq!(
                one.column(0),
                whole.column(i),
                "{function}: {}",
                field.name()
            );
        }
        let count = table(&ctx, &format!("SELECT count(*) AS n FROM {function}"))
            .await
            .unwrap();
        assert!(count.contains(&format!("| {nodes}")), "{function}: {count}");
    }
    // Under the operators of the queries above.
    assert_eq!(
        table(
            &ctx,
            "SELECT pagerank FROM pagerank(karate) ORDER BY pagerank DESC LIMIT 3"
        )
        .await
        .unwrap(),
        table(
            &ctx,
            "SELECT pagerank FROM (SELECT id, pagerank FROM pagerank(karate) \
             ORDER BY pagerank DESC, id LIMIT 3)"
        )
        .await
        .unwrap()
    );
    let both = "SELECT count(*) AS n, count(DISTINCT connected_components) AS c \
                FROM connected_components(lesmis)";
    let table_of = table(&ctx, both).await.unwrap();
    assert!(table_of.contains("| 77 | 1 |"), "{table_of}");
    // A batch of no column is cut into batches of the batch size as any
    // other is.
    ctx.sql("SET datafusion.execution.batch_size = 8")
        .await
        .unwrap();
    let count = table(&ctx, "SELECT count(*) AS n FROM pagerank(lesmis)")
        .await
        .unwrap();
    assert!(count.contains("| 77 |"), "{count}");
}

/// `closeness` scales by the share of the graph reached by default, and
/// `wf_improved => false` gives the unscaled score; `harmonic` sums inverse
/// distances (URSA-127). Both against NetworkX on a graph that is not
/// strongly connected, with an isolated node from the vertex table, weighted
/// and not, in each direction.
#[tokio::test]
async fn closeness_and_harmonic_match_networkx() {
    use datafusion::arrow::array::{Array, Float64Array, Int64Array};
    use ursa_engine::graph::VertexTable;

    let ctx = new_session();
    // The cycle 0-1-2, the chord 1->3, the tail 2->3->4->5 ending in a dead
    // end, the pair 6->7, and node 8 on no edge.
    ctx.sql(
        "CREATE VIEW links AS SELECT * FROM (VALUES (0, 1, 0.5), (1, 2, 2.0), (2, 0, 1.5), \
         (2, 3, 3.0), (3, 4, 1.0), (1, 3, 2.5), (4, 5, 0.75), (6, 7, 4.0)) AS t(src, dst, w)",
    )
    .await
    .unwrap();
    ctx.sql("CREATE VIEW points AS SELECT * FROM (VALUES (0), (1), (2), (3), (4), (5), (6), (7), (8)) AS t(id)")
        .await
        .unwrap();
    registry_of(&ctx).put(GraphDef {
        name: "g".into(),
        edges: EdgeTable::new(TableReference::bare("links"), "src", "dst"),
        vertices: Some(VertexTable::new(TableReference::bare("points"), "id")),
    });
    // Expected values from NetworkX 3.7: G = nx.DiGraph() with nodes 0..8
    // and the edges above, each with its `weight`; H = G.reverse() for
    // 'out', G for 'in', nx.Graph(G) for 'both'; then, with d None or
    // "weight", nx.closeness_centrality(H, distance=d), the same with
    // wf_improved=False, and nx.harmonic_centrality(H, distance=d).
    type Case = (bool, &'static str, [f64; 9], [f64; 9], [f64; 9]);
    #[rustfmt::skip]
    let cases: [Case; 6] = [
        (false, "out",
         [0.2604166666666667, 0.3472222222222222, 0.3472222222222222, 0.16666666666666666, 0.125, 0.0, 0.125, 0.0, 0.0],
         [0.4166666666666667, 0.5555555555555556, 0.5555555555555556, 0.6666666666666666, 1.0, 0.0, 1.0, 0.0, 0.0],
         [2.5833333333333335, 3.3333333333333335, 3.3333333333333335, 1.5, 1.0, 0.0, 1.0, 0.0, 0.0]),
        (false, "in",
         [0.16666666666666666, 0.16666666666666666, 0.16666666666666666, 0.28125, 0.25, 0.2403846153846154, 0.0, 0.125, 0.0],
         [0.6666666666666666, 0.6666666666666666, 0.6666666666666666, 0.75, 0.5, 0.38461538461538464, 0.0, 1.0, 0.0],
         [1.5, 1.5, 1.5, 2.5, 2.333333333333333, 2.4166666666666665, 0.0, 1.0, 0.0]),
        (false, "both",
         [0.28409090909090906, 0.390625, 0.390625, 0.44642857142857145, 0.3472222222222222, 0.2403846153846154, 0.125, 0.125, 0.0],
         [0.45454545454545453, 0.625, 0.625, 0.7142857142857143, 0.5555555555555556, 0.38461538461538464, 1.0, 1.0, 0.0],
         [3.0833333333333335, 3.8333333333333335, 3.8333333333333335, 4.0, 3.333333333333333, 2.4166666666666665, 1.0, 1.0, 0.0]),
        (true, "out",
         [0.211864406779661, 0.1984126984126984, 0.20491803278688522, 0.18181818181818182, 0.16666666666666666, 0.0, 0.03125, 0.0, 0.0],
         [0.3389830508474576, 0.31746031746031744, 0.32786885245901637, 0.7272727272727273, 1.3333333333333333, 0.0, 0.25, 0.0, 0.0],
         [3.193859649122807, 1.7067226890756304, 1.9605263157894735, 1.5714285714285714, 1.3333333333333333, 0.0, 0.25, 0.0, 0.0]),
        (true, "in",
         [0.1, 0.2, 0.1111111111111111, 0.1323529411764706, 0.16, 0.19230769230769232, 0.0, 0.03125, 0.0],
         [0.4, 0.8, 0.4444444444444444, 0.35294117647058826, 0.32, 0.3076923076923077, 0.0, 0.25, 0.0],
         [0.9523809523809523, 2.5, 0.9, 1.0666666666666667, 1.7857142857142856, 2.561108653987911, 0.0, 0.25, 0.0]),
        (true, "both",
         [0.2272727272727273, 0.24509803921568626, 0.20491803278688522, 0.2777777777777778, 0.2358490566037736, 0.19230769230769232, 0.03125, 0.03125, 0.0],
         [0.36363636363636365, 0.39215686274509803, 0.32786885245901637, 0.4444444444444444, 0.37735849056603776, 0.3076923076923077, 0.25, 0.25, 0.0],
         [3.4605263157894735, 3.4210084033613444, 1.9605263157894735, 2.6380952380952376, 3.1190476190476186, 2.561108653987911, 0.25, 0.25, 0.0]),
    ];
    for (weighted, direction, scaled, unscaled, harmonic) in cases {
        let weight = if weighted { "w" } else { "NULL" };
        let args = format!("weight => {weight}, direction => '{direction}'");
        for (call, want) in [
            (format!("closeness(g, {args})"), scaled),
            (
                format!("closeness(g, {args}, wf_improved => false)"),
                unscaled,
            ),
            (format!("harmonic(g, {args})"), harmonic),
        ] {
            let sql = format!("SELECT * FROM {call} ORDER BY id");
            let batches = ctx.sql(&sql).await.unwrap().collect().await.unwrap();
            let (mut ids, mut got) = (Vec::new(), Vec::new());
            for b in &batches {
                let id = b.column(0).as_any().downcast_ref::<Int64Array>().unwrap();
                let v = b.column(1).as_any().downcast_ref::<Float64Array>().unwrap();
                ids.extend((0..id.len()).map(|i| id.value(i)));
                got.extend((0..v.len()).map(|i| v.value(i)));
            }
            assert_eq!(ids, (0..9).collect::<Vec<i64>>(), "{sql}");
            for (g, w) in got.iter().zip(&want) {
                assert!((g - w).abs() < 1e-12, "{sql}: {got:?} vs {want:?}");
            }
        }
    }
    // The default is the scaled score, as NetworkX's is.
    assert_eq!(
        table(
            &ctx,
            "SELECT * FROM closeness(g, wf_improved => true) ORDER BY id"
        )
        .await
        .unwrap(),
        table(&ctx, "SELECT * FROM closeness(g) ORDER BY id")
            .await
            .unwrap()
    );
}
