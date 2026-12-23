//! Algorithms round 8 in SQL, dependency graphs (URSA-183):
//! `topological_sort`, `find_cycle` and `longest_path`.
//!
//! Expected values are literals from NetworkX 3.7 on the same rows: `G =
//! nx.DiGraph(rows)` (`nx.MultiDiGraph` where rows repeat), layers from
//! `nx.topological_generations(G)`, lengths from
//! `nx.dag_longest_path_length(G)`, and `G.reverse()` for `direction =>
//! 'in'`. Orders and cycles, where several are right, are also checked for
//! what makes them right.

use datafusion::arrow::util::pretty::pretty_format_batches;
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{registry_of, EdgeTable, GraphDef};
use ursa_engine::{new_session, user_message};

async fn define(ctx: &SessionContext, graph: &str, table: &str, sql: &str) {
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
    // What each package depends on, and the minutes to build that.
    define(
        &ctx,
        "packages",
        "needs",
        "SELECT * FROM (VALUES ('app', 'web', 4.0), ('app', 'db', 9.0), ('web', 'http', 2.0), \
         ('web', 'json', 1.0), ('db', 'json', 1.0), ('http', 'tls', 3.0), \
         ('tls', 'crypto', 2.0)) AS t(src, dst, minutes)",
    )
    .await;
    // 145 edges over 59 nodes, ids that do not follow the order.
    define(
        &ctx,
        "dag",
        "dag_edges",
        "SELECT (i * 37) % 61 AS src, (j * 37) % 61 AS dst, ((i * 7 + j * 3) % 13) / 4.0 AS w \
         FROM (SELECT value AS i FROM generate_series(0, 59)) \
         CROSS JOIN (SELECT value AS j FROM generate_series(0, 59)) \
         WHERE i < j AND (i * 31 + j * 17 + i * j) % 11 = 0 ORDER BY i, j",
    )
    .await;
    // 1 -> 2 -> 3 -> 1 with the shortcut 2 -> 1 stored twice, 0 before the
    // cycles, 4 after them, and 5 -> 6 apart.
    define(
        &ctx,
        "loops",
        "loop_edges",
        "SELECT * FROM (VALUES (0, 1), (1, 2), (2, 3), (3, 1), (2, 1), (2, 1), (3, 4), (5, 6)) \
         AS t(src, dst)",
    )
    .await;
    define(
        &ctx,
        "selfish",
        "selfish_edges",
        "SELECT * FROM (VALUES (0, 1), (1, 1), (1, 2)) AS t(src, dst)",
    )
    .await;
    define(
        &ctx,
        "parallel",
        "parallel_edges",
        "SELECT * FROM (VALUES ('a', 'b', 1.0), ('a', 'b', 5.0), ('b', 'c', 1.0), \
         ('a', 'c', 5.5)) AS t(src, dst, w)",
    )
    .await;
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

/// Every row of a query as strings, numbers in full.
async fn rows(ctx: &SessionContext, sql: &str) -> Vec<Vec<String>> {
    use datafusion::arrow::array::AsArray;
    use datafusion::arrow::datatypes::DataType;
    let batches = ctx.sql(sql).await.unwrap().collect().await.unwrap();
    let mut out = Vec::new();
    for b in batches {
        let columns: Vec<_> = b
            .columns()
            .iter()
            .map(|c| datafusion::arrow::compute::cast(c, &DataType::Utf8).unwrap())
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

#[tokio::test]
async fn an_order_with_its_layers() {
    let ctx = session().await;
    // nx.topological_generations(G.reverse()): [crypto, json], [db, tls],
    // [http], [web], [app]. Within a layer, the order the ids first appear.
    let built = rows(
        &ctx,
        "SELECT * FROM topological_sort(packages, direction => 'in')",
    )
    .await;
    let want = [
        ("json", "0", "0"),
        ("crypto", "1", "0"),
        ("db", "2", "1"),
        ("tls", "3", "1"),
        ("http", "4", "2"),
        ("web", "5", "3"),
        ("app", "6", "4"),
    ];
    assert_eq!(built, want.map(|(a, b, c)| [a, b, c]).to_vec());
    // nx.topological_generations(G): [app], [db, web], [http, json], [tls],
    // [crypto].
    assert_eq!(
        table(
            &ctx,
            "SELECT layer, string_agg(id, ' ' ORDER BY id) AS ids \
             FROM topological_sort(packages) GROUP BY layer ORDER BY layer"
        )
        .await,
        "\
+-------+-----------+
| layer | ids       |
+-------+-----------+
| 0     | app       |
| 1     | db web    |
| 2     | http json |
| 3     | tls       |
| 4     | crypto    |
+-------+-----------+"
    );
}

#[tokio::test]
async fn layers_match_networkx() {
    let ctx = session().await;
    // (layer, nodes, sum of ids) of nx.topological_generations.
    let out = [
        (0, 10, 298),
        (1, 10, 359),
        (2, 9, 307),
        (3, 8, 142),
        (4, 4, 150),
        (5, 3, 79),
        (6, 2, 63),
        (7, 2, 102),
        (8, 2, 54),
        (9, 2, 32),
        (10, 2, 38),
        (11, 2, 44),
        (12, 1, 9),
        (13, 1, 46),
        (14, 1, 48),
    ];
    let reversed = [
        (0, 10, 312),
        (1, 10, 299),
        (2, 9, 264),
        (3, 8, 254),
        (4, 4, 140),
        (5, 3, 78),
        (6, 2, 72),
        (7, 2, 94),
        (8, 2, 20),
        (9, 2, 42),
        (10, 2, 36),
        (11, 2, 30),
        (12, 1, 28),
        (13, 1, 52),
        (14, 1, 50),
    ];
    for (direction, want, wrong) in [
        ("out", out, "a.position >= b.position"),
        ("in", reversed, "a.position <= b.position"),
    ] {
        let sort = format!("topological_sort(dag, direction => '{direction}')");
        assert_eq!(
            rows(
                &ctx,
                &format!(
                    "SELECT layer, count(*), sum(id) FROM {sort} GROUP BY layer ORDER BY layer"
                )
            )
            .await,
            want.map(|(a, b, c)| [a, b, c].map(|x: i64| x.to_string()))
                .to_vec()
        );
        // Every edge runs the right way, and positions are 0 to 58.
        assert_eq!(
            rows(
                &ctx,
                &format!(
                    "SELECT count(*) FILTER (WHERE {wrong}), count(*), \
                     (SELECT count(DISTINCT position) FROM {sort}), \
                     (SELECT max(position) FROM {sort}) \
                     FROM dag_edges e JOIN {sort} a ON a.id = e.src JOIN {sort} b ON b.id = e.dst"
                )
            )
            .await,
            [["0", "145", "59", "58"]]
        );
    }
}

#[tokio::test]
async fn a_cycle_is_an_error_that_names_find_cycle() {
    let ctx = session().await;
    assert_eq!(
        error(&ctx, "SELECT * FROM topological_sort(loops)").await,
        "topological_sort(): the graph has a cycle through 1, so it has no topological order; \
         find_cycle() returns the edges of one"
    );
    assert_eq!(
        error(&ctx, "SELECT * FROM longest_path(loops, direction => 'in')").await,
        "longest_path(): the graph has a cycle through 1, so it has no longest path; \
         find_cycle() returns the edges of one"
    );
    // A self-loop is a cycle, as nx.is_directed_acyclic_graph has it.
    assert_eq!(
        error(&ctx, "SELECT * FROM topological_sort(selfish)").await,
        "topological_sort(): the graph has a cycle through 1, so it has no topological order; \
         find_cycle() returns the edges of one"
    );
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM topological_sort(packages, direction => 'both')"
        )
        .await,
        "topological_sort(direction => 'both') is not supported; use one of 'out', 'in'"
    );
    // Leaving the cycle's edges or a node out makes it acyclic; an excluded
    // node has no row and takes no position.
    assert_eq!(
        rows(&ctx, "SELECT * FROM topological_sort(loops, exclude => 2)").await,
        [
            ["0", "0", "0"],
            ["3", "1", "0"],
            ["5", "2", "0"],
            ["1", "3", "1"],
            ["4", "4", "1"],
            ["6", "5", "1"]
        ]
    );
    assert_eq!(
        rows(
            &ctx,
            "SELECT count(*), max(layer) FROM topological_sort(loops, \
             exclude_edges => (SELECT src, dst FROM loop_edges WHERE dst = 1 AND src > 1))"
        )
        .await,
        [["7", "4"]]
    );
}

#[tokio::test]
async fn one_cycle_as_edges() {
    let ctx = session().await;
    let cycle = |args: &str| format!("SELECT * FROM find_cycle({args})");
    // The shortest through 1, its parallel edge once, by its first row.
    let short = [["1", "2", "1", "0"], ["2", "1", "4", "1"]];
    assert_eq!(rows(&ctx, &cycle("loops")).await, short);
    assert_eq!(rows(&ctx, &cycle("loops, source => NULL")).await, short);
    assert_eq!(rows(&ctx, &cycle("loops, source => 0")).await, short);
    // From 3, the one 3 is on.
    assert_eq!(
        rows(&ctx, &cycle("loops, source => 3")).await,
        [
            ["3", "1", "3", "0"],
            ["1", "2", "1", "1"],
            ["2", "3", "2", "2"]
        ]
    );
    // None that 4 or 5 reaches, none without node 1, none in a DAG.
    for args in [
        "loops, source => 4",
        "loops, source => 5",
        "loops, exclude => 1",
        "loops, source => 1, exclude => 1",
        "dag",
        "packages",
        // An id from a query that is not a node, or no id, reaches nothing.
        "loops, source => (SELECT 99)",
        "loops, source => (SELECT src FROM loop_edges WHERE src = 99)",
    ] {
        assert!(rows(&ctx, &cycle(args)).await.is_empty(), "{args}");
    }
    assert_eq!(rows(&ctx, &cycle("selfish")).await, [["1", "1", "1", "0"]]);
    assert_eq!(
        error(&ctx, &cycle("loops, source => 99")).await,
        "find_cycle(source =>): 99 is not a node of graph 'loops'"
    );
    // The idiom for "is it acyclic?".
    assert_eq!(
        rows(&ctx, "SELECT count(*) = 0 FROM find_cycle(dag)").await,
        [["true"]]
    );
}

#[tokio::test]
async fn longest_paths_match_networkx() {
    let ctx = session().await;
    // nx.dag_longest_path_length: 14 edges, 20.5 weighted, either way.
    for direction in ["out", "in"] {
        assert_eq!(
            rows(
                &ctx,
                &format!(
                    "SELECT (SELECT max(cost) FROM longest_path(dag, direction => '{direction}')) \
                     AS edges, \
                     (SELECT max(cost) FROM longest_path(dag, weight => w, \
                      direction => '{direction}')) AS weighted"
                )
            )
            .await,
            [["14.0", "20.5"]]
        );
    }
    // The path NetworkX finds, each step an edge of the graph, its costs
    // adding up.
    assert_eq!(
        rows(
            &ctx,
            "SELECT string_agg(p.dst, ' ' ORDER BY p.step), sum(e.w), count(*) \
             FROM longest_path(dag, weight => w) p \
             JOIN dag_edges e ON e.src = p.src AND e.dst = p.dst"
        )
        .await,
        [["30 32 8 45 47 51 53 29 5 48", "20.5", "10"]]
    );
    // The critical path to app: what is built first comes first.
    assert_eq!(
        table(
            &ctx,
            "SELECT * FROM longest_path(packages, weight => minutes, direction => 'in')"
        )
        .await,
        "\
+--------+------+------+------+
| src    | dst  | step | cost |
+--------+------+------+------+
| crypto | tls  | 0    | 2.0  |
| tls    | http | 1    | 5.0  |
| http   | web  | 2    | 7.0  |
| web    | app  | 3    | 11.0 |
+--------+------+------+------+"
    );
    // The heavier of two parallel edges: 5 + 1 beats 5.5
    // (nx.MultiDiGraph: a, b, c, length 6).
    assert_eq!(
        rows(&ctx, "SELECT * FROM longest_path(parallel, weight => w)").await,
        [["a", "b", "0", "5.0"], ["b", "c", "1", "6.0"]]
    );
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM longest_path(parallel, weight => w - 2)"
        )
        .await,
        "weight expression produced a negative value (-1); weights must be non-negative"
    );
    // No edges, no rows.
    assert!(rows(
        &ctx,
        "SELECT * FROM longest_path(parallel, exclude_edges => (SELECT src, dst FROM \
         parallel_edges))"
    )
    .await
    .is_empty());
}
