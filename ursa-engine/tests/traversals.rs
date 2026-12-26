//! Traversals as table functions: `hop`, `shortest_path`, `distances` and
//! `random_walk`, their node-id arguments (a list, a subquery, one id), plans
//! and errors. Their values against the reference fixture are in
//! `parity.rs`; `distances`, which the fixture does not have, is held to
//! NetworkX's values here.

use std::path::{Path, PathBuf};

use datafusion::arrow::util::pretty::pretty_format_batches;
use datafusion::common::TableReference;
use datafusion::error::Result;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{create_graph, index_builds, EdgeTable, GraphDef, VertexTable};
use ursa_engine::{new_session, user_message};

fn data(file: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../datasets")
        .join(file)
}

fn def(name: &str, edges: &str, vertices: Option<(&str, &str)>) -> GraphDef {
    GraphDef {
        name: name.into(),
        edges: EdgeTable::new(TableReference::bare(edges), "src", "dst"),
        vertices: vertices.map(|(table, key)| VertexTable::new(TableReference::bare(table), key)),
    }
}

async fn view(ctx: &SessionContext, name: &str, path: &Path) {
    ctx.sql(&format!(
        "CREATE OR REPLACE VIEW {name} AS SELECT * FROM '{}'",
        path.display()
    ))
    .await
    .unwrap();
}

/// Getting Started's `karate`, with its `members` vertex table.
async fn karate() -> SessionContext {
    let ctx = new_session();
    view(&ctx, "members", &data("karate_nodes.csv")).await;
    view(&ctx, "ties", &data("karate_edges.csv")).await;
    create_graph(
        &ctx,
        def("karate", "ties", Some(("members", "id"))),
        false,
        false,
    )
    .await
    .unwrap();
    ctx
}

/// `karate` and Les Misérables (string ids, a weight column).
async fn karate_and_lesmis() -> SessionContext {
    let ctx = karate().await;
    view(&ctx, "lesmis_edges", &data("lesmis_edges.csv")).await;
    create_graph(&ctx, def("lesmis", "lesmis_edges", None), false, false)
        .await
        .unwrap();
    ctx
}

async fn table(ctx: &SessionContext, sql: &str) -> Result<String> {
    let batches = ctx.sql(sql).await?.collect().await?;
    Ok(pretty_format_batches(&batches)?.to_string())
}

async fn rows(ctx: &SessionContext, sql: &str) -> usize {
    let batches = ctx
        .sql(sql)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
        .collect()
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    batches.iter().map(|b| b.num_rows()).sum()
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

/// A traversal's rows come in batches of the session's batch size, not as
/// one batch (URSA-76): together they are the one batch's rows in its order.
#[tokio::test]
async fn a_traversal_gives_its_rows_in_batches_of_the_batch_size() {
    use datafusion::arrow::compute::concat_batches;

    let (whole, small) = (karate_and_lesmis().await, karate_and_lesmis().await);
    small
        .sql("SET datafusion.execution.batch_size = 8")
        .await
        .unwrap();
    for sql in [
        "SELECT * FROM hop(karate, seeds => [0], steps => 3, direction => 'both')",
        "SELECT * FROM hop(lesmis, seeds => ['Valjean', 'Marius'], direction => 'both')",
        "SELECT * FROM hop(karate, seeds => [])",
        "SELECT * FROM distances(lesmis, source => 'Valjean', direction => 'both')",
    ] {
        let one = whole.sql(sql).await.unwrap().collect().await.unwrap();
        let many = small.sql(sql).await.unwrap().collect().await.unwrap();
        let rows: usize = one.iter().map(|b| b.num_rows()).sum();
        if rows > 8 {
            assert_eq!(one.len(), 1, "{sql}");
            assert_eq!(many.len(), rows.div_ceil(8), "{sql}");
        }
        assert!(many.iter().all(|b| b.num_rows() <= 8), "{sql}");
        let schema = whole.sql(sql).await.unwrap().schema().inner().clone();
        assert_eq!(
            concat_batches(&schema, &many).unwrap(),
            concat_batches(&schema, &one).unwrap(),
            "{sql}"
        );
    }
}

/// Getting Started, "Traversals".
#[tokio::test]
async fn traversals_match_getting_started() {
    let ctx = karate().await;
    // "Member 0 has 16 friends, so this returns 16 rows."
    let sql = "SELECT * FROM hop(karate, seeds => [0], steps => 1, direction => 'both')";
    assert_eq!(rows(&ctx, sql).await, 16);
    let out = table(
        &ctx,
        "SELECT * FROM hop(karate,
                           seeds => (SELECT id FROM karate.nodes WHERE club = 'Officer'),
                           steps => 2)",
    )
    .await
    .unwrap();
    assert_eq!(
        out,
        "\
+------+----+----------+
| seed | id | distance |
+------+----+----------+
| 9    | 33 | 1        |
| 14   | 32 | 1        |
| 14   | 33 | 1        |
| 15   | 32 | 1        |
| 15   | 33 | 1        |
| 18   | 32 | 1        |
| 18   | 33 | 1        |
| 20   | 32 | 1        |
| 20   | 33 | 1        |
| 22   | 32 | 1        |
| 22   | 33 | 1        |
| 23   | 25 | 1        |
| 23   | 27 | 1        |
| 23   | 29 | 1        |
| 23   | 32 | 1        |
| 23   | 33 | 1        |
| 23   | 31 | 2        |
| 24   | 25 | 1        |
| 24   | 27 | 1        |
| 24   | 31 | 1        |
| 24   | 33 | 2        |
| 24   | 32 | 2        |
| 25   | 31 | 1        |
| 25   | 32 | 2        |
| 25   | 33 | 2        |
| 26   | 29 | 1        |
| 26   | 33 | 1        |
| 26   | 32 | 2        |
| 27   | 33 | 1        |
| 28   | 31 | 1        |
| 28   | 33 | 1        |
| 28   | 32 | 2        |
| 29   | 32 | 1        |
| 29   | 33 | 1        |
| 30   | 32 | 1        |
| 30   | 33 | 1        |
| 31   | 32 | 1        |
| 31   | 33 | 1        |
| 32   | 33 | 1        |
+------+----+----------+"
    );
    let out = table(
        &ctx,
        "SELECT * FROM shortest_path(karate, source => 0, target => 33, direction => 'both')",
    )
    .await
    .unwrap();
    assert_eq!(
        out,
        "\
+-----+-----+------+------+
| src | dst | step | cost |
+-----+-----+------+------+
| 0   | 8   | 0    | 1.0  |
| 8   | 33  | 1    | 2.0  |
+-----+-----+------+------+"
    );
}

/// `docs/guides/traversals.md`'s random walk: the walks of seed 7, each from
/// its own stream (URSA-44; they were other walks before it).
#[tokio::test]
async fn random_walk_matches_the_traversals_guide() {
    let ctx = karate().await;
    let out = table(
        &ctx,
        "SELECT * FROM random_walk(karate, seeds => [0, 1], steps => 4, walks_per_node => 2, \
         random_seed => 7) LIMIT 10",
    )
    .await
    .unwrap();
    assert_eq!(
        out,
        "\
+---------+------+----+-------+
| walk_id | step | id | start |
+---------+------+----+-------+
| 0       | 0    | 0  | 0     |
| 0       | 1    | 13 | 0     |
| 0       | 2    | 33 | 0     |
| 1       | 0    | 0  | 0     |
| 1       | 1    | 1  | 0     |
| 1       | 2    | 17 | 0     |
| 2       | 0    | 1  | 1     |
| 2       | 1    | 7  | 1     |
| 3       | 0    | 1  | 1     |
| 3       | 1    | 3  | 1     |
+---------+------+----+-------+"
    );
    let sql = "SELECT * FROM random_walk(karate, seeds => [0, 1], steps => 4, walks_per_node => \
               2, random_seed => 7)";
    assert_eq!(rows(&ctx, sql).await, 11);
    // A fixed seed gives the same walks every time.
    assert_eq!(
        table(&ctx, sql).await.unwrap(),
        table(&ctx, sql).await.unwrap()
    );
}

#[tokio::test]
async fn node_ids_three_ways() {
    let ctx = karate_and_lesmis().await;
    let list = table(&ctx, "SELECT * FROM hop(karate, seeds => [0])")
        .await
        .unwrap();
    for same in [
        "SELECT * FROM hop(karate, seeds => 0)",
        "SELECT * FROM hop(karate, seeds => (SELECT 0))",
        "SELECT * FROM hop(karate, seeds => (SELECT id FROM karate.nodes WHERE id = 0))",
        // Cast to the graph's id type.
        "SELECT * FROM hop(karate, seeds => ['0'])",
        "SELECT * FROM hop(karate, seeds => (SELECT CAST(0 AS TINYINT)))",
    ] {
        assert_eq!(table(&ctx, same).await.unwrap(), list, "{same}");
    }
    // The seeds' order is the rows' order.
    let out = table(&ctx, "SELECT * FROM hop(karate, seeds => [33, 32])")
        .await
        .unwrap();
    assert!(
        out.starts_with(
            "+------+----+----------+\n| seed | id | distance |\n+------+----+----------+\n| 32   | 33 | 1        |"
        ),
        "{out}"
    );
    let out = table(
        &ctx,
        "SELECT * FROM hop(lesmis, seeds => ['Valjean', 'Marius'], direction => 'both')",
    )
    .await
    .unwrap();
    assert!(out.contains("| Valjean | Labarre "), "{out}");
    assert!(out.contains("| Marius  | Cosette "), "{out}");
    let sql = "SELECT * FROM shortest_path(karate, source => (SELECT min(id) FROM karate.nodes), \
               target => (SELECT max(id) FROM karate.nodes), direction => 'both')";
    assert_eq!(rows(&ctx, sql).await, 2);
}

/// An id that is not in the graph reaches nothing (#225); so does a null, an empty list, or a subquery with no rows.
#[tokio::test]
async fn no_ids_reach_nothing() {
    let ctx = karate_and_lesmis().await;
    for sql in [
        "SELECT * FROM hop(karate, seeds => [])",
        "SELECT * FROM hop(karate, seeds => NULL)",
        "SELECT * FROM hop(karate, seeds => (SELECT id FROM karate.nodes WHERE id < 0))",
        "SELECT * FROM hop(karate, seeds => (SELECT 99))",
        "SELECT * FROM shortest_path(karate, source => 0, target => (SELECT 99))",
        "SELECT * FROM shortest_path(karate, source => NULL, target => 33)",
        // No path: 33 has no out-edge to 0.
        "SELECT * FROM shortest_path(karate, source => 33, target => 0)",
        // A path of no edges has no edge rows (#416, documented).
        "SELECT * FROM shortest_path(karate, source => 0, target => 0)",
        "SELECT * FROM random_walk(karate, seeds => (SELECT 99), steps => 3)",
        "SELECT * FROM hop(karate, seeds => [0], steps => 0)",
    ] {
        assert_eq!(rows(&ctx, sql).await, 0, "{sql}");
    }
    // A repeated seed has its rows once; an unknown one from a query adds
    // none.
    assert_eq!(
        rows(
            &ctx,
            "SELECT * FROM hop(karate, seeds => (SELECT unnest([0, 99, 0])))"
        )
        .await,
        16
    );
}

/// A repeated seed or source counts once in every function that takes them, as
/// a list or a query: the rows are those of the distinct ids. `hop` and
/// `random_walk` gave a repeated seed's rows again, which doubled the counts
/// over them.
#[tokio::test]
async fn a_repeated_seed_counts_once() {
    let ctx = karate_and_lesmis().await;
    for call in [
        "hop(karate, seeds => {0}, steps => 2)",
        "hop(karate, seeds => {0}, steps => 2, per_seed => false)",
        "random_walk(karate, seeds => {0}, steps => 4, walks_per_node => 3, direction => 'both')",
        "distances(karate, source => {0})",
        "induced_edges(karate, nodes => {0})",
        "personalized_pagerank(karate, seeds => {0}, direction => 'both')",
        "node_similarity(karate, seeds => {0}, direction => 'both')",
        "max_flow(karate, source => {0}, target => [33], direction => 'both')",
        "min_cut(karate, source => [33], target => {0}, direction => 'both')",
        "betweenness_subset(karate, source => {0}, target => [33], direction => 'both')",
        "edge_betweenness_subset(karate, source => {0}, target => [33], direction => 'both')",
        "group_betweenness(karate, nodes => {0}, direction => 'both')",
    ] {
        let mut answers = Vec::new();
        for seeds in [
            "[2, 0, 1]",
            "[2, 0, 2, 1, 0]",
            "(SELECT unnest([2, 0, 1]))",
            "(SELECT unnest([2, 2, 0, 1, 0]))",
        ] {
            let sql = format!("SELECT * FROM {}", call.replace("{0}", seeds));
            let batches = ctx.sql(&sql).await.unwrap().collect().await.unwrap();
            let text = pretty_format_batches(&batches).unwrap().to_string();
            let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
            lines.sort();
            answers.push(lines);
        }
        for other in &answers[1..] {
            assert_eq!(other, &answers[0], "{call}");
        }
    }
}

/// #416: a literal id that is not a node of the graph is an error naming it;
/// for a list, up to three of them and how many. `induced_edges`, over a node
/// set, skips them.
#[tokio::test]
async fn literal_ids_not_in_the_graph_are_errors() {
    let ctx = karate_and_lesmis().await;
    for (sql, message) in [
        (
            "SELECT * FROM hop(karate, seeds => [99])",
            "hop(seeds =>): 99 is not a node of graph 'karate'",
        ),
        (
            "SELECT * FROM hop(karate, seeds => 99)",
            "hop(seeds =>): 99 is not a node of graph 'karate'",
        ),
        (
            "SELECT * FROM hop(karate, seeds => [0, 99, 0, 99])",
            "hop(seeds =>): 99 is not a node of graph 'karate'",
        ),
        (
            "SELECT * FROM hop(karate, seeds => [0, 97, 98])",
            "hop(seeds =>): 2 ids are not nodes of graph 'karate': 97, 98",
        ),
        (
            "SELECT * FROM hop(karate, seeds => [95, 96, 0, 97, 98, 99])",
            "hop(seeds =>): 5 ids are not nodes of graph 'karate': 95, 96, 97 and 2 more",
        ),
        (
            "SELECT * FROM hop(lesmis, seeds => [0])",
            "hop(seeds =>): '0' is not a node of graph 'lesmis'",
        ),
        (
            "SELECT * FROM hop(lesmis, seeds => ['Valjean', 'Javert2'])",
            "hop(seeds =>): 'Javert2' is not a node of graph 'lesmis'",
        ),
        (
            "SELECT * FROM shortest_path(karate, source => 0, target => 99)",
            "shortest_path(target =>): 99 is not a node of graph 'karate'",
        ),
        (
            "SELECT * FROM shortest_path(karate, source => 99, target => 98)",
            "shortest_path(source =>): 99 is not a node of graph 'karate'",
        ),
        (
            "SELECT * FROM random_walk(karate, seeds => [99], steps => 3)",
            "random_walk(seeds =>): 99 is not a node of graph 'karate'",
        ),
    ] {
        assert_eq!(error(&ctx, sql).await, message, "{sql}");
    }
    assert_eq!(
        rows(
            &ctx,
            "SELECT * FROM induced_edges(karate, nodes => [0, 1, 99])"
        )
        .await,
        1
    );
}

/// #416: ids from a query that are not nodes are skipped, and a notice on
/// the session's sink says how many.
#[tokio::test]
async fn ids_from_a_query_are_skipped_with_a_notice() {
    let ctx = karate_and_lesmis().await;
    let said = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let sink = std::sync::Arc::clone(&said);
    ursa_engine::notices::set_sink(
        &ctx.state(),
        Some(std::sync::Arc::new(move |line: &str| {
            sink.lock().unwrap().push(line.to_string())
        })),
    );
    assert_eq!(
        rows(
            &ctx,
            "SELECT * FROM hop(karate, seeds => (SELECT unnest([0, 97, 98, 97])))"
        )
        .await,
        16
    );
    assert_eq!(
        rows(
            &ctx,
            "SELECT * FROM shortest_path(karate, source => (SELECT 99), target => 33)"
        )
        .await,
        0
    );
    assert_eq!(
        *said.lock().unwrap(),
        [
            "hop(seeds =>): skipped 2 ids from the query that are not nodes of graph 'karate'",
            "shortest_path(source =>): skipped 1 id from the query that is not a node of graph \
             'karate'"
        ]
    );
}

#[tokio::test]
async fn schemas() {
    let ctx = karate_and_lesmis().await;
    let describe = |sql: &str| format!("DESCRIBE {sql}");
    let out = table(&ctx, &describe("SELECT * FROM hop(karate, seeds => [0])"))
        .await
        .unwrap();
    for column in [
        "| seed        | Int64     | NO          |",
        "| id          | Int64     | NO          |",
        "| distance    | Int64     | NO          |",
    ] {
        assert!(out.contains(column), "{out}");
    }
    let out = table(
        &ctx,
        &describe("SELECT * FROM shortest_path(lesmis, source => 'a', target => 'b')"),
    )
    .await
    .unwrap();
    assert!(
        out.contains("| src         | Utf8      | NO          |"),
        "{out}"
    );
    assert!(
        out.contains("| step        | Int64     | NO          |"),
        "{out}"
    );
    assert!(
        out.contains("| cost        | Float64   | NO          |"),
        "{out}"
    );
    let out = table(
        &ctx,
        &describe("SELECT * FROM random_walk(lesmis, seeds => ['Valjean'], steps => 2)"),
    )
    .await
    .unwrap();
    assert!(
        out.contains("| walk_id     | Int64     | NO          |"),
        "{out}"
    );
    assert!(
        out.contains("| step        | Int64     | NO          |"),
        "{out}"
    );
    assert!(
        out.contains("| id          | Utf8      | NO          |"),
        "{out}"
    );
    assert!(
        out.contains("| start       | Utf8      | NO          |"),
        "{out}"
    );
}

/// The node ids are a child plan of the traversal node, read when it runs;
/// the edge scan reads only what the traversal needs.
#[tokio::test]
async fn node_ids_are_a_child_plan() {
    let ctx = karate_and_lesmis().await;
    let plan = table(
        &ctx,
        "EXPLAIN SELECT * FROM hop(karate,
                                   seeds => (SELECT id FROM karate.nodes WHERE club = 'Officer'),
                                   steps => 2)",
    )
    .await
    .unwrap();
    assert!(
        plan.contains(
            "GraphTraversal: graph=karate, edges=(ties.src, ties.dst), call=hop(seeds => \
             (SELECT id FROM karate.nodes WHERE club = 'Officer'), steps => 2, direction => 'out', \
             per_seed => true)"
        ),
        "{plan}"
    );
    assert!(plan.contains("GraphTraversalExec: graph=karate"), "{plan}");
    assert!(plan.contains("FilterExec: club@1 = Officer"), "{plan}");
    assert!(
        plan.contains("karate_nodes.csv]]}, projection=[id, club]"),
        "{plan}"
    );

    // The weight is read only by a weighted path.
    let plan = table(
        &ctx,
        "EXPLAIN SELECT * FROM shortest_path(lesmis, source => 'Valjean', target => 'Marius')",
    )
    .await
    .unwrap();
    assert!(plan.contains("projection=[src, dst]"), "{plan}");
    assert!(!plan.contains("weight"), "{plan}");
    let plan = table(
        &ctx,
        "EXPLAIN SELECT * FROM shortest_path(lesmis, source => 'Valjean', target => 'Marius', \
         weight => weight)",
    )
    .await
    .unwrap();
    assert!(
        plan.contains(
            "call=shortest_path(source => 'Valjean', target => 'Marius', weight => \
             weight, direction => 'out')"
        ),
        "{plan}"
    );
    assert!(plan.contains("projection=[src, dst, weight]"), "{plan}");

    // A list is a VALUES plan.
    let plan = table(&ctx, "EXPLAIN SELECT * FROM hop(karate, seeds => [0, 33])")
        .await
        .unwrap();
    assert!(plan.contains("Values: (Int64(0)), (Int64(33))"), "{plan}");
}

/// A seed subquery runs when the query runs, not when it is planned: a file it
/// reads that changes in between gives the new seeds.
#[tokio::test]
async fn seed_subqueries_run_with_the_query() {
    let dir = tempfile::tempdir().unwrap();
    let members = dir.path().join("members.csv");
    std::fs::write(&members, "id,club\n0,Officer\n33,Mr. Hi\n").unwrap();
    let ctx = karate().await;
    view(&ctx, "flags", &members).await;
    let frame = ctx
        .sql("SELECT * FROM hop(karate, seeds => (SELECT id FROM flags WHERE club = 'Officer'))")
        .await
        .unwrap();
    assert_eq!(index_builds(&ctx), 0);
    std::fs::write(&members, "id,club\n0,Mr. Hi\n1,Officer\n").unwrap();
    let batches = frame.collect().await.unwrap();
    let out = pretty_format_batches(&batches).unwrap().to_string();
    // Member 1's friends, not member 0's.
    assert!(out.contains("| 1    | 2  | 1        |"), "{out}");
    assert!(!out.contains("| 0    |"), "{out}");
}

/// Traversals and algorithms over one graph share one index.
#[tokio::test]
async fn one_index_for_algorithms_and_traversals() {
    let ctx = karate_and_lesmis().await;
    for sql in [
        "SELECT * FROM degree(karate)",
        "SELECT * FROM hop(karate, seeds => [0])",
        "SELECT * FROM shortest_path(karate, source => 0, target => 33)",
        "SELECT * FROM random_walk(karate, seeds => [0], steps => 3)",
    ] {
        rows(&ctx, sql).await;
    }
    assert_eq!(index_builds(&ctx), 1);
    for sql in [
        "SELECT * FROM pagerank(lesmis, weight => weight)",
        "SELECT * FROM shortest_path(lesmis, source => 'Valjean', target => 'Marius', \
         weight => weight)",
        "SELECT * FROM shortest_path(lesmis, source => 'Valjean', target => 'Marius')",
    ] {
        rows(&ctx, sql).await;
    }
    assert_eq!(index_builds(&ctx), 2);
}

/// A traversal is a relation: filter, join, aggregate and alias it.
#[tokio::test]
async fn traversals_compose() {
    let ctx = karate().await;
    let out = table(
        &ctx,
        "SELECT n.club, count(*) AS reached
         FROM hop(karate, seeds => [0], steps => 2, direction => 'both') AS h
         JOIN karate.nodes AS n ON h.id = n.id
         GROUP BY n.club ORDER BY n.club",
    )
    .await
    .unwrap();
    assert_eq!(
        out,
        "\
+---------+---------+
| club    | reached |
+---------+---------+
| Mr. Hi  | 16      |
| Officer | 9       |
+---------+---------+"
    );
    // A filter on the output stays above the traversal.
    assert_eq!(
        rows(
            &ctx,
            "SELECT * FROM hop(karate, seeds => [0], direction => 'both') WHERE id > 10"
        )
        .await,
        7
    );
    let out = table(
        &ctx,
        "SELECT max(step) AS hops, max(cost) AS cost
         FROM shortest_path(karate, source => 0, target => 26, direction => 'both')",
    )
    .await
    .unwrap();
    assert!(out.contains("| 2    | 3.0  |"), "{out}");
    // Unaliased, the columns are qualified by the function's name.
    rows(
        &ctx,
        "SELECT hop.id FROM hop(karate, seeds => [0]) WHERE hop.seed = 0",
    )
    .await;
}

#[tokio::test]
async fn weighted_paths() {
    let ctx = karate_and_lesmis().await;
    let out = table(
        &ctx,
        "SELECT * FROM shortest_path(lesmis, source => 'Valjean', target => 'Marius', \
         weight => weight)",
    )
    .await
    .unwrap();
    assert_eq!(
        out,
        "\
+----------------+----------------+------+------+
| src            | dst            | step | cost |
+----------------+----------------+------+------+
| Valjean        | Gillenormand   | 0    | 2.0  |
| Gillenormand   | LtGillenormand | 1    | 3.0  |
| LtGillenormand | Marius         | 2    | 4.0  |
+----------------+----------------+------+------+"
    );
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM shortest_path(lesmis, source => 'Valjean', target => 'Marius', \
             weight => weight - 2)"
        )
        .await,
        "weight expression produced a negative value (-1); weights must be non-negative"
    );
}

#[tokio::test]
async fn errors_are_for_people() {
    let ctx = karate_and_lesmis().await;
    for (sql, expected) in [
        (
            "SELECT * FROM hop(karate)",
            "hop() needs 'seeds': hop(<graph>, seeds => [<id>, ...], steps => 1, direction => 'out', \
             per_seed => true)",
        ),
        (
            "SELECT * FROM hop(karate, [0])",
            "hop() takes its parameters by name, as name => value; got [0]. Write \
             hop(<graph>, seeds => [<id>, ...], steps => 1, direction => 'out', per_seed => true)",
        ),
        (
            "SELECT * FROM hop(karate, seed => [0])",
            "hop() has no parameter 'seed'; did you mean 'seeds'? Its parameters are: seeds, \
             steps, direction, per_seed, exclude, exclude_edges",
        ),
        (
            "SELECT * FROM hop(karate, seeds => [0], seeds => [1])",
            "hop() was given 'seeds' more than once",
        ),
        (
            "SELECT * FROM hop(karate, seeds => [0], steps => -1)",
            "hop(steps =>) must be a non-negative integer below 2^32; got -1",
        ),
        (
            "SELECT * FROM hop(karate, seeds => [0], direction => 'up')",
            "hop(direction => 'up') is not supported; use one of 'out', 'in', 'both'",
        ),
        (
            "SELECT * FROM hop(karate, seeds => [0], weight => weight)",
            "hop() has no parameter 'weight'. Its parameters are: seeds, steps, direction, \
             per_seed, exclude, exclude_edges",
        ),
        (
            "SELECT * FROM hop(karate, seeds => (SELECT id, club FROM karate.nodes))",
            "hop(seeds =>) must be a query of one column of node ids; it returns 2 columns",
        ),
        (
            "SELECT * FROM hop(lesmis, seeds => [Valjean])",
            "hop(seeds =>): Valjean is not a node id (a string id is quoted: 'Valjean'): \
             No field named valjean.",
        ),
        (
            "SELECT * FROM hop(karate, seeds => (SELECT id FROM nowhere))",
            "hop(seeds =>): table 'datafusion.public.nowhere' not found",
        ),
        (
            "SELECT * FROM shortest_path(karate, source => [0, 1], target => 33)",
            "shortest_path(source =>) takes one node id, not a list; got [0, 1]",
        ),
        (
            "SELECT * FROM shortest_path(karate, source => 0)",
            "shortest_path() needs 'target': shortest_path(<graph>, source => <id>, target => \
             <id>, weight => NULL, direction => 'out'). For the distance to every node, use \
             distances(<graph>, source => <id>, weight => NULL, direction => 'out', \
             max_distance => NULL)",
        ),
        (
            "SELECT * FROM shortest_path(lesmis, source => 'Valjean', target => 'Marius', \
             weight => src)",
            "shortest_path(weight => src): weight expression must be numeric; it produced a \
             column of type Utf8 (a string or other non-numeric column cannot be a weight)",
        ),
        (
            "SELECT * FROM random_walk(karate, seeds => [0])",
            "random_walk() needs 'steps': random_walk(<graph>, seeds => [<id>, ...], steps => \
             <integer>, walks_per_node => 1, random_seed => NULL, weight => NULL, direction => \
             'out', return_factor => 1.0, in_out_factor => 1.0, restart => 0.0)",
        ),
        (
            "SELECT * FROM random_walk(karate, seeds => [0], steps => 2, random_seed => -1)",
            "random_walk(random_seed =>) must be a non-negative integer or NULL; got -1",
        ),
        (
            "SELECT * FROM random_walk(karate, seeds => [0], steps => 2, mode => 'both')",
            "random_walk() has no parameter 'mode'. Its parameters are: seeds, steps, \
             walks_per_node, random_seed, weight, direction, return_factor, in_out_factor, \
             restart, exclude, exclude_edges",
        ),
        // #415: the old names and other systems' are refused, pointing to
        // Ursa's one name for the role, and only to a parameter that can take
        // the value given.
        (
            "SELECT * FROM hop(karate, seeds => [0], n => 2)",
            "hop() has no parameter 'n'; did you mean 'steps'? Its parameters are: seeds, \
             steps, direction, per_seed, exclude, exclude_edges",
        ),
        (
            "SELECT * FROM hop(karate, seeds => [0], max_hops => 2)",
            "hop() has no parameter 'max_hops'; did you mean 'steps'? Its parameters are: \
             seeds, steps, direction, per_seed, exclude, exclude_edges",
        ),
        (
            "SELECT * FROM hop(karate, seeds => [0], depth := 2)",
            "hop() has no parameter 'depth'; did you mean 'steps'? Its parameters are: seeds, \
             steps, direction, per_seed, exclude, exclude_edges",
        ),
        (
            "SELECT * FROM hop(karate, start => [0], k => 2)",
            "hop() has no parameter 'start'; did you mean 'seeds'? Its parameters are: seeds, \
             steps, direction, per_seed, exclude, exclude_edges",
        ),
        (
            "SELECT * FROM random_walk(karate, start => [0], steps => 2)",
            "random_walk() has no parameter 'start'; did you mean 'seeds'? Its parameters are: \
             seeds, steps, walks_per_node, random_seed, weight, direction, return_factor, \
             in_out_factor, restart, exclude, exclude_edges",
        ),
        (
            "SELECT * FROM random_walk(karate, seeds => [0], steps => 2, seed => 7)",
            "random_walk() has no parameter 'seed'; did you mean 'random_seed'? Its parameters \
             are: seeds, steps, walks_per_node, random_seed, weight, direction, return_factor, \
             in_out_factor, restart, exclude, exclude_edges",
        ),
        (
            "SELECT * FROM random_walk(karate, seed => [0], steps => 2)",
            "random_walk() has no parameter 'seed'; did you mean 'seeds'? Its parameters are: \
             seeds, steps, walks_per_node, random_seed, weight, direction, return_factor, \
             in_out_factor, restart, exclude, exclude_edges",
        ),
        (
            "SELECT * FROM random_walk(karate, seeds => [0], n = 2)",
            "random_walk() has no parameter 'n'; did you mean 'steps'? Its parameters are: \
             seeds, steps, walks_per_node, random_seed, weight, direction, return_factor, \
             in_out_factor, restart, exclude, exclude_edges",
        ),
        (
            "SELECT * FROM algorithms(karate, hop(seeds => [0]))",
            "algorithms(): hop() is a traversal, which returns rows of its own, not one per \
             node; call it on its own: SELECT * FROM hop(<graph>, seeds => [<id>, ...], steps => \
             1, direction => 'out', per_seed => true)",
        ),
        (
            "SELECT * FROM hops(karate, seeds => [0])",
            "there is no graph function 'hops'; did you mean 'hop'?",
        ),
        // The values must be ids of the graph's type (see
        // `node_id_type_errors_name_the_parameter`), and a path has one
        // source.
        (
            "SELECT * FROM hop(karate, seeds => ['Valjean'])",
            "hop(seeds =>) must be node ids of graph 'karate', which are integers; got \
             'Valjean'",
        ),
        // Each value of a list is cast on its own, not coerced to one type.
        (
            "SELECT * FROM hop(karate, seeds => [0, 'a'])",
            "hop(seeds =>) must be node ids of graph 'karate', which are integers; got 'a'",
        ),
        (
            "SELECT * FROM shortest_path(karate, source => (SELECT id FROM karate.nodes), \
             target => 33)",
            "shortest_path(source =>) must be one node id; its query returned 34 rows",
        ),
    ] {
        assert_eq!(error(&ctx, sql).await, expected, "{sql}");
    }
}

/// Node ids not of the graph's id type, and not castable to it, name the
/// function, the parameter, the id type and the offending value or type: at
/// plan time for a list or a single value, and for a subquery's type; when
/// the node runs for a subquery's values.
#[tokio::test]
async fn node_id_type_errors_name_the_parameter() {
    let ctx = karate_and_lesmis().await;
    let at_plan_time = [
        // Mixed lists: each value is cast on its own.
        (
            "SELECT * FROM hop(karate, seeds => [0, 'a'])",
            "hop(seeds =>) must be node ids of graph 'karate', which are integers; got 'a'",
        ),
        (
            "SELECT * FROM hop(karate, seeds => ['a', 0])",
            "hop(seeds =>) must be node ids of graph 'karate', which are integers; got 'a'",
        ),
        (
            "SELECT * FROM random_walk(karate, seeds => [1, 2, 'three'], steps => 2)",
            "random_walk(seeds =>) must be node ids of graph 'karate', which are integers; got \
             'three'",
        ),
        // One value.
        (
            "SELECT * FROM hop(karate, seeds => 'Valjean')",
            "hop(seeds =>) must be node ids of graph 'karate', which are integers; got \
             'Valjean'",
        ),
        (
            "SELECT * FROM shortest_path(karate, source => 'a', target => 33)",
            "shortest_path(source =>) must be a node id of graph 'karate', which is an \
             integer; got 'a'",
        ),
        (
            "SELECT * FROM shortest_path(karate, source => 0, target => 'b')",
            "shortest_path(target =>) must be a node id of graph 'karate', which is an \
             integer; got 'b'",
        ),
        // A type that does not cast to the id type.
        (
            "SELECT * FROM hop(karate, seeds => [[0, 1]])",
            "hop(seeds =>) must be node ids of graph 'karate', which are integers; got [0, 1], \
             of type List(Int64)",
        ),
        (
            "SELECT * FROM hop(lesmis, seeds => ['Valjean', {'a': 1}])",
            "hop(seeds =>) must be node ids of graph 'lesmis', which are strings; got {'a': 1}, \
             of type Struct(\"a\": Int64)",
        ),
        (
            "SELECT * FROM hop(karate, seeds => (SELECT [0, 1]))",
            "hop(seeds =>) must be node ids of graph 'karate', which are integers; got a query \
             of type List(Int64)",
        ),
        (
            "SELECT * FROM random_walk(lesmis, seeds => (SELECT {'a': 1}), steps => 2)",
            "random_walk(seeds =>) must be node ids of graph 'lesmis', which are strings; got \
             a query of type Struct(\"a\": Int64)",
        ),
        // Floats, booleans and dates would cast, but are refused (#271).
        (
            "SELECT * FROM hop(karate, seeds => [1.5])",
            "hop(seeds =>) must be node ids of graph 'karate', which are integers; got 1.5",
        ),
        (
            "SELECT * FROM hop(karate, seeds => [0, 2.0])",
            "hop(seeds =>) must be node ids of graph 'karate', which are integers; got 2.0",
        ),
        (
            "SELECT * FROM hop(karate, seeds => true)",
            "hop(seeds =>) must be node ids of graph 'karate', which are integers; got true",
        ),
        (
            "SELECT * FROM shortest_path(karate, source => 0, target => DATE '2020-01-01')",
            "shortest_path(target =>) must be a node id of graph 'karate', which is an \
             integer; got DATE '2020-01-01'",
        ),
        (
            "SELECT * FROM random_walk(karate, seeds => [CAST(1 AS DOUBLE)], steps => 2)",
            "random_walk(seeds =>) must be node ids of graph 'karate', which are integers; got \
             CAST(1 AS DOUBLE)",
        ),
        (
            "SELECT * FROM hop(karate, seeds => [random()])",
            "hop(seeds =>) must be node ids of graph 'karate', which are integers; got \
             random()",
        ),
        (
            "SELECT * FROM hop(karate, seeds => (SELECT 1.0))",
            "hop(seeds =>) must be node ids of graph 'karate', which are integers; got a query \
             of type Float64",
        ),
        (
            "SELECT * FROM hop(karate, seeds => (SELECT id = 0 FROM karate.nodes))",
            "hop(seeds =>) must be node ids of graph 'karate', which are integers; got a query \
             of type Boolean",
        ),
        (
            "SELECT * FROM hop(karate, seeds => ['1.5'])",
            "hop(seeds =>) must be node ids of graph 'karate', which are integers; got '1.5'",
        ),
        (
            "SELECT * FROM shortest_path(karate, source => ' 0', target => 33)",
            "shortest_path(source =>) must be a node id of graph 'karate', which is an \
             integer; got ' 0'",
        ),
        // On a graph with string ids too: an integer or a string.
        (
            "SELECT * FROM hop(lesmis, seeds => ['Valjean', 1.5])",
            "hop(seeds =>) must be node ids of graph 'lesmis', which are strings; got 1.5",
        ),
        (
            "SELECT * FROM hop(lesmis, seeds => [false])",
            "hop(seeds =>) must be node ids of graph 'lesmis', which are strings; got false",
        ),
    ];
    for (sql, expected) in at_plan_time {
        let e = ctx
            .sql(sql)
            .await
            .err()
            .unwrap_or_else(|| panic!("{sql} should fail at plan time"));
        assert_eq!(user_message(&e), expected, "{sql}");
    }

    // A subquery's values are known when the node runs.
    for (sql, expected) in [
        (
            "SELECT * FROM hop(karate, seeds => (SELECT 'Valjean'))",
            "hop(seeds =>) must be node ids of graph 'karate', which are integers; got \
             'Valjean'",
        ),
        (
            "SELECT * FROM hop(karate, seeds => (SELECT * FROM (VALUES ('0'), ('1'), ('x'))))",
            "hop(seeds =>) must be node ids of graph 'karate', which are integers; got 'x'",
        ),
        (
            "SELECT * FROM shortest_path(karate, source => 0, target => (SELECT 'end'))",
            "shortest_path(target =>) must be a node id of graph 'karate', which is an \
             integer; got 'end'",
        ),
        // A string must parse exactly as an integer (#271).
        (
            "SELECT * FROM hop(karate, seeds => (SELECT '1.5'))",
            "hop(seeds =>) must be node ids of graph 'karate', which are integers; got '1.5'",
        ),
        (
            "SELECT * FROM hop(karate, seeds => (SELECT * FROM (VALUES ('0'), ('2.0'))))",
            "hop(seeds =>) must be node ids of graph 'karate', which are integers; got '2.0'",
        ),
        (
            "SELECT * FROM hop(karate, seeds => (SELECT ' 1'))",
            "hop(seeds =>) must be node ids of graph 'karate', which are integers; got ' 1'",
        ),
    ] {
        let frame = ctx.sql(sql).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
        let e = frame.collect().await.expect_err(sql);
        assert_eq!(user_message(&e), expected, "{sql}");
    }

    // What still works: an integer of any width, a string that is an
    // integer, an integer for a string graph, NULL, and a mixed list whose
    // values are all ids.
    for (sql, n) in [
        ("SELECT * FROM hop(karate, seeds => ['0'])", 16),
        // A repeated seed counts once.
        ("SELECT * FROM hop(karate, seeds => [0, '0'])", 16),
        ("SELECT * FROM hop(karate, seeds => [NULL, 0])", 16),
        ("SELECT * FROM hop(karate, seeds => [-1 + 1])", 16),
        (
            "SELECT * FROM hop(lesmis, seeds => (SELECT unnest([1])))",
            0,
        ),
        ("SELECT * FROM hop(lesmis, seeds => (SELECT 1))", 0),
        (
            "SELECT * FROM hop(karate, seeds => [CAST(0 AS TINYINT)])",
            16,
        ),
        (
            "SELECT * FROM hop(karate, seeds => (SELECT CAST(0 AS INT UNSIGNED)))",
            16,
        ),
        ("SELECT * FROM hop(karate, seeds => (SELECT '0'))", 16),
        (
            "SELECT * FROM shortest_path(karate, source => '0', target => 33)",
            2,
        ),
    ] {
        assert_eq!(rows(&ctx, sql).await, n, "{sql}");
    }
}

/// A traversal builds only the columns the query reads (URSA-76): its
/// operator says which, and nothing when the query reads them all; the rows
/// are those of the whole result.
#[tokio::test]
async fn a_traversal_builds_only_the_columns_the_query_reads() {
    use datafusion::arrow::compute::concat_batches;

    let ctx = karate_and_lesmis().await;
    let operator = |sql: String| {
        let ctx = ctx.clone();
        async move {
            let plan = table(&ctx, &format!("EXPLAIN {sql}")).await.unwrap();
            let line = plan
                .lines()
                .find(|line| line.contains("GraphTraversalExec: "))
                .unwrap_or_else(|| panic!("no traversal in {plan}"));
            let line = &line[line.find("GraphTraversalExec: ").expect("found above")..];
            line.trim_end_matches(|c: char| c == '|' || c.is_whitespace())
                .to_string()
        }
    };
    let hop = "hop(karate, seeds => [0, 33], steps => 2)";
    let call = "GraphTraversalExec: graph=karate, call=hop(seeds => [0, 33], steps => 2, \
                direction => 'out', per_seed => true)";
    for (sql, projection) in [
        (format!("SELECT count(*) FROM {hop}"), ", projection=[]"),
        (
            format!("SELECT distance, count(*) FROM {hop} GROUP BY distance"),
            ", projection=[distance]",
        ),
        (
            format!("SELECT distance, seed FROM {hop}"),
            ", projection=[seed, distance]",
        ),
        (format!("SELECT * FROM {hop}"), ""),
        (format!("SELECT id FROM {hop} ORDER BY seed, distance"), ""),
    ] {
        assert_eq!(
            operator(sql.clone()).await,
            format!("{call}{projection}"),
            "{sql}"
        );
    }

    let collect = |sql: String| {
        let ctx = ctx.clone();
        async move {
            let frame = ctx.sql(&sql).await.unwrap();
            let schema = std::sync::Arc::new(frame.schema().as_arrow().clone());
            concat_batches(&schema, &frame.collect().await.unwrap()).unwrap()
        }
    };
    for function in [
        hop,
        "hop(lesmis, seeds => ['Valjean'], steps => 1, direction => 'both')",
        "shortest_path(lesmis, source => 'Valjean', target => 'Marius')",
        "distances(lesmis, source => 'Valjean', weight => weight, direction => 'both')",
        "random_walk(karate, seeds => [0, 5], steps => 4, walks_per_node => 2, random_seed => 7)",
        "induced_edges(lesmis, nodes => ['Valjean', 'Javert', 'Cosette', 'Marius'])",
    ] {
        let whole = collect(format!("SELECT * FROM {function}")).await;
        assert!(whole.num_rows() > 0, "{function}");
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
        assert_eq!(
            rows(&ctx, &format!("SELECT count(*) FROM {function}")).await,
            1
        );
        let count = table(&ctx, &format!("SELECT count(*) AS n FROM {function}"))
            .await
            .unwrap();
        assert!(
            count.contains(&format!("| {} ", whole.num_rows())),
            "{function}: {count}"
        );
    }
}

/// The classic Dijkstra example as roads between towns (`km`), directed,
/// with 7 leading into it and 10 -> 11 -> 12 apart from it. Its towns are
/// first seen in the order 1, 2, 3, 6, 4, 5, 7, 10, 11, 12.
async fn roads() -> SessionContext {
    let ctx = new_session();
    ctx.sql(
        "CREATE VIEW roads AS SELECT * FROM (VALUES \
         (1, 2, 7.0), (1, 3, 9.0), (1, 6, 14.0), (2, 3, 10.0), (2, 4, 15.0), (3, 4, 11.0), \
         (3, 6, 2.0), (6, 5, 9.0), (4, 5, 6.0), (7, 1, 3.0), (10, 11, 1.0), (11, 12, 1.0)) \
         AS t(src, dst, km)",
    )
    .await
    .unwrap();
    create_graph(&ctx, def("roads", "roads", None), false, false)
        .await
        .unwrap();
    ctx
}

/// URSA-128: `distances` against NetworkX 3.7 on `roads`. Each expected
/// table is `nx.single_source_dijkstra(G, source, cutoff=, weight='km')`
/// (unweighted: `single_source_shortest_path_length` and
/// `single_source_shortest_path`) on `G = nx.DiGraph(edges)`, `G.reverse()`
/// for `in` and `G.to_undirected()` for `both`: the distance, then the
/// length and the next-to-last node of NetworkX's path. Where a node has two
/// shortest paths, the rule (fewest edges, then the predecessor first in
/// node order) picks the one NetworkX returns.
#[tokio::test]
async fn distances_match_networkx() {
    let ctx = roads().await;
    for (call, expected) in [
        (
            "distances(roads, source => 1, weight => km)",
            "\
+----+----------+------+-------------+
| id | distance | hops | predecessor |
+----+----------+------+-------------+
| 1  | 0.0      | 0    |             |
| 2  | 7.0      | 1    | 1           |
| 3  | 9.0      | 1    | 1           |
| 6  | 11.0     | 2    | 3           |
| 4  | 20.0     | 2    | 3           |
| 5  | 20.0     | 3    | 6           |
+----+----------+------+-------------+",
        ),
        // Unweighted: the number of edges. 4 is two edges away through 2
        // or 3: 2, first seen.
        (
            "distances(roads, source => 1)",
            "\
+----+----------+------+-------------+
| id | distance | hops | predecessor |
+----+----------+------+-------------+
| 1  | 0.0      | 0    |             |
| 2  | 1.0      | 1    | 1           |
| 3  | 1.0      | 1    | 1           |
| 6  | 1.0      | 1    | 1           |
| 4  | 2.0      | 2    | 2           |
| 5  | 2.0      | 2    | 6           |
+----+----------+------+-------------+",
        ),
        // Against the edges: 2 is 21 from 5 by 2 -> 4 -> 5 and by
        // 2 -> 3 -> 6 -> 5; the one of fewer edges.
        (
            "distances(roads, source => 5, weight => km, direction => 'in')",
            "\
+----+----------+------+-------------+
| id | distance | hops | predecessor |
+----+----------+------+-------------+
| 5  | 0.0      | 0    |             |
| 4  | 6.0      | 1    | 5           |
| 6  | 9.0      | 1    | 5           |
| 3  | 11.0     | 2    | 6           |
| 1  | 20.0     | 3    | 3           |
| 2  | 21.0     | 2    | 4           |
| 7  | 23.0     | 4    | 1           |
+----+----------+------+-------------+",
        ),
        // Both ways, up to 11 km inclusive: 6 is at exactly 11.
        (
            "distances(roads, source => 1, weight => km, direction => 'both', max_distance => 11)",
            "\
+----+----------+------+-------------+
| id | distance | hops | predecessor |
+----+----------+------+-------------+
| 1  | 0.0      | 0    |             |
| 7  | 3.0      | 1    | 1           |
| 2  | 7.0      | 1    | 1           |
| 3  | 9.0      | 1    | 1           |
| 6  | 11.0     | 2    | 3           |
+----+----------+------+-------------+",
        ),
        // A disconnected graph: only the source's own component.
        (
            "distances(roads, source => 10, direction => 'both')",
            "\
+----+----------+------+-------------+
| id | distance | hops | predecessor |
+----+----------+------+-------------+
| 10 | 0.0      | 0    |             |
| 11 | 1.0      | 1    | 10          |
| 12 | 2.0      | 2    | 11          |
+----+----------+------+-------------+",
        ),
        (
            "distances(roads, source => 7, max_distance => 2)",
            "\
+----+----------+------+-------------+
| id | distance | hops | predecessor |
+----+----------+------+-------------+
| 7  | 0.0      | 0    |             |
| 1  | 1.0      | 1    | 7           |
| 2  | 2.0      | 2    | 1           |
| 3  | 2.0      | 2    | 1           |
| 6  | 2.0      | 2    | 1           |
+----+----------+------+-------------+",
        ),
        // A cut-off of 0 is the source alone; so is a node with no edge out.
        (
            "distances(roads, source => 1, weight => km, max_distance => 0)",
            "\
+----+----------+------+-------------+
| id | distance | hops | predecessor |
+----+----------+------+-------------+
| 1  | 0.0      | 0    |             |
+----+----------+------+-------------+",
        ),
        (
            "distances(roads, source => 12)",
            "\
+----+----------+------+-------------+
| id | distance | hops | predecessor |
+----+----------+------+-------------+
| 12 | 0.0      | 0    |             |
+----+----------+------+-------------+",
        ),
    ] {
        let out = table(&ctx, &format!("SELECT * FROM {call}")).await.unwrap();
        assert_eq!(out, expected, "{call}");
    }
}

/// URSA-128 on the datasets: string ids, weights, and a graph over a
/// filtered view. The expected values are NetworkX 3.7's on
/// `nx.MultiGraph` / `nx.MultiDiGraph` of the same CSV files:
/// `single_source_dijkstra_path_length(G, 'Valjean', cutoff=3,
/// weight='weight')` and so on, counted by distance.
#[tokio::test]
async fn distances_on_the_datasets_match_networkx() {
    let ctx = karate_and_lesmis().await;
    let by_distance = |sql: &str| {
        let ctx = ctx.clone();
        let sql = format!(
            "SELECT distance, count(*) AS n FROM {sql} GROUP BY distance ORDER BY distance"
        );
        async move { table(&ctx, &sql).await.unwrap() }
    };
    // nx.single_source_shortest_path_length(U, 0): 1, 16, 9 and 8 nodes at
    // 0, 1, 2 and 3; every member is reached.
    assert_eq!(
        by_distance("distances(karate, source => 0, direction => 'both')").await,
        "\
+----------+----+
| distance | n  |
+----------+----+
| 0.0      | 1  |
| 1.0      | 16 |
| 2.0      | 9  |
| 3.0      | 8  |
+----------+----+"
    );
    // Along the stored direction 0 reaches 23 members; against it, none.
    assert_eq!(
        rows(&ctx, "SELECT * FROM distances(karate, source => 0)").await,
        24
    );
    assert_eq!(
        rows(
            &ctx,
            "SELECT * FROM distances(karate, source => 0, direction => 'in')"
        )
        .await,
        1
    );
    assert_eq!(
        by_distance(
            "distances(lesmis, source => 'Valjean', weight => weight, direction => 'both', \
             max_distance => 3)"
        )
        .await,
        "\
+----------+----+
| distance | n  |
+----------+----+
| 0.0      | 1  |
| 1.0      | 14 |
| 2.0      | 17 |
| 3.0      | 26 |
+----------+----+"
    );
    // Nodes with one shortest path: NetworkX's path, its length and the
    // node before the last.
    let out = table(
        &ctx,
        "SELECT id, distance, hops, predecessor \
         FROM distances(lesmis, source => 'Valjean', weight => weight, direction => 'both', \
                        max_distance => 3) \
         WHERE id IN ('Valjean', 'Gavroche', 'Enjolras', 'LtGillenormand', 'Combeferre') \
         ORDER BY id",
    )
    .await
    .unwrap();
    assert_eq!(
        out,
        "\
+----------------+----------+------+--------------+
| id             | distance | hops | predecessor  |
+----------------+----------+------+--------------+
| Combeferre     | 3.0      | 3    | Grantaire    |
| Enjolras       | 2.0      | 2    | Claquesous   |
| Gavroche       | 1.0      | 1    | Valjean      |
| LtGillenormand | 3.0      | 2    | Gillenormand |
| Valjean        | 0.0      | 0    |              |
+----------------+----------+------+--------------+"
    );
    // The whole graph both ways: 77 nodes, at most 7 away, 235 in all.
    let out = table(
        &ctx,
        "SELECT count(*) AS n, max(distance) AS far, sum(distance) AS total \
         FROM distances(lesmis, source => 'Valjean', weight => weight, direction => 'both')",
    )
    .await
    .unwrap();
    assert!(out.contains("| 77 | 7.0 | 235.0 |"), "{out}");
    // Along the stored direction: 58 nodes, at most 9 away, 167 in all;
    // against it, 5 nodes, 17 in all.
    let out = table(
        &ctx,
        "SELECT count(*) AS n, max(distance) AS far, sum(distance) AS total \
         FROM distances(lesmis, source => 'Valjean', weight => weight)",
    )
    .await
    .unwrap();
    assert!(out.contains("| 58 | 9.0 | 167.0 |"), "{out}");
    let out = table(
        &ctx,
        "SELECT count(*) AS n, sum(distance) AS total \
         FROM distances(lesmis, source => 'Valjean', weight => weight, direction => 'in')",
    )
    .await
    .unwrap();
    assert!(out.contains("| 5 | 17.0  |"), "{out}");
    // A graph over a filtered view, the edges of weight 2 or more:
    // nx.single_source_shortest_path_length of that graph.
    ctx.sql("CREATE VIEW strong AS SELECT * FROM lesmis_edges WHERE weight >= 2")
        .await
        .unwrap();
    create_graph(&ctx, def("strong", "strong", None), false, false)
        .await
        .unwrap();
    assert_eq!(
        by_distance("distances(strong, source => 'Valjean', direction => 'both')").await,
        "\
+----------+----+
| distance | n  |
+----------+----+
| 0.0      | 1  |
| 1.0      | 22 |
| 2.0      | 29 |
| 3.0      | 5  |
| 4.0      | 1  |
+----------+----+"
    );
}

/// URSA-128: the source as a query, its columns and their types, and the
/// errors.
#[tokio::test]
async fn distances_takes_a_source_and_explains_its_errors() {
    let ctx = karate_and_lesmis().await;
    // One source from a query; none, or one not in the graph, reaches
    // nothing.
    assert_eq!(
        rows(
            &ctx,
            "SELECT * FROM distances(karate, source => (SELECT 33), direction => 'both')"
        )
        .await,
        34
    );
    for sql in [
        "SELECT * FROM distances(karate, source => NULL)",
        "SELECT * FROM distances(karate, source => (SELECT 99))",
        "SELECT * FROM distances(karate, source => (SELECT id FROM karate.nodes WHERE id < 0))",
    ] {
        assert_eq!(rows(&ctx, sql).await, 0, "{sql}");
    }
    let out = table(
        &ctx,
        "DESCRIBE SELECT * FROM distances(lesmis, source => 'Valjean')",
    )
    .await
    .unwrap();
    for column in [
        "| id          | Utf8      | NO          |",
        "| distance    | Float64   | NO          |",
        "| hops        | Int64     | NO          |",
        "| predecessor | Utf8      | YES         |",
    ] {
        assert!(out.contains(column), "{out}");
    }
    for (sql, expected) in [
        (
            "SELECT * FROM distances(karate)",
            "distances() needs 'source': distances(<graph>, source => <id>, weight => NULL, \
             direction => 'out', max_distance => NULL)",
        ),
        (
            "SELECT * FROM distances(karate, source => 99)",
            "distances(source =>): 99 is not a node of graph 'karate'",
        ),
        (
            "SELECT * FROM distances(karate, source => 'a')",
            "distances(source =>) must be node ids of graph 'karate', which are integers; got \
             'a'",
        ),
        (
            "SELECT * FROM distances(karate, source => 0, max_distance => -1)",
            "distances(max_distance =>) must be at least 0; got -1",
        ),
        (
            "SELECT * FROM distances(karate, source => 0, max_distance => 'far')",
            "distances(max_distance =>) must be a number or NULL; got 'far'",
        ),
        (
            "SELECT * FROM distances(karate, source => 0, cutoff => 2)",
            "distances() has no parameter 'cutoff'; did you mean 'max_distance'? Its parameters \
             are: source, weight, direction, max_distance, exclude, exclude_edges",
        ),
        // `seeds` is no other name of `source`, though both take a list.
        (
            "SELECT * FROM distances(karate, seeds => [0])",
            "distances() has no parameter 'seeds'. Its parameters are: source, weight, \
             direction, max_distance, exclude, exclude_edges",
        ),
        (
            "SELECT * FROM distances(karate, source => 0, direction => 'up')",
            "distances(direction => 'up') is not supported; use one of 'out', 'in', 'both'",
        ),
        (
            "SELECT * FROM distances(lesmis, source => 'Valjean', weight => weight - 2)",
            "weight expression produced a negative value (-1); weights must be non-negative",
        ),
        // A shortest path without a target points here.
        (
            "SELECT * FROM shortest_path(lesmis, source => 'Valjean', weight => weight)",
            "shortest_path() needs 'target': shortest_path(<graph>, source => <id>, target => \
             <id>, weight => NULL, direction => 'out'). For the distance to every node, use \
             distances(<graph>, source => <id>, weight => NULL, direction => 'out', \
             max_distance => NULL)",
        ),
    ] {
        assert_eq!(error(&ctx, sql).await, expected, "{sql}");
    }
}
