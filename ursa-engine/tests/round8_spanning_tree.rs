//! `spanning_tree` in SQL (URSA-185), against NetworkX.
//!
//! Expected values are literals from NetworkX 3.7 on the same rows, with
//! `M = nx.MultiGraph()` and `M.add_weighted_edges_from(rows)`:
//! `nx.minimum_spanning_edges(M)` and `nx.maximum_spanning_edges(M)`. Where
//! weights tie, NetworkX may choose other edges of the same total, so those
//! graphs are compared by total weight and number of edges.

use std::path::Path;

use datafusion::arrow::util::pretty::pretty_format_batches;
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{registry_of, EdgeTable, GraphDef, VertexTable};
use ursa_engine::{new_session, user_message};

async fn define(ctx: &SessionContext, graph: &str, sql: &str, vertices: Option<VertexTable>) {
    let table = format!("{graph}_edges");
    ctx.sql(&format!("CREATE VIEW {table} AS {sql}"))
        .await
        .unwrap();
    registry_of(ctx).put(GraphDef {
        name: graph.into(),
        edges: EdgeTable::new(TableReference::bare(table), "src", "dst"),
        vertices,
    });
}

/// Karate, Les Misérables (many tied weights), and `towns`: roads in two
/// pieces, C-D joined by a row each way and X-Y by two rows the same way,
/// each with its own length, a self-loop at D shorter than any road, and Q,
/// on no road, from the vertex table. No two lengths tie.
async fn session() -> SessionContext {
    let ctx = new_session();
    for graph in ["karate", "lesmis"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../datasets")
            .join(format!("{graph}_edges.csv"));
        let sql = format!("SELECT * FROM '{}'", path.display());
        define(&ctx, graph, &sql, None).await;
    }
    ctx.sql(
        "CREATE VIEW places AS SELECT * FROM (VALUES ('A'), ('B'), ('C'), ('D'), ('E'), ('X'), \
         ('Y'), ('Z'), ('Q')) AS t(id)",
    )
    .await
    .unwrap();
    define(
        &ctx,
        "towns",
        "SELECT * FROM (VALUES ('A', 'B', 4.0), ('B', 'C', 8.0), ('C', 'A', 11.0), \
         ('C', 'D', 7.0), ('D', 'C', 2.0), ('D', 'D', 0.5), ('D', 'E', 9.0), ('E', 'C', 14.0), \
         ('X', 'Y', 3.0), ('X', 'Y', 1.0), ('Y', 'Z', 6.0), ('Z', 'X', 5.0)) \
         AS t(src, dst, km)",
        Some(VertexTable::new(TableReference::bare("places"), "id")),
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

#[tokio::test]
async fn a_disconnected_multigraph_gives_networkxs_forest() {
    let ctx = session().await;
    // nx.minimum_spanning_edges(M): 29 km. Of C-D's rows the shorter, of
    // X-Y's the shorter, and no self-loop.
    assert_eq!(
        table(&ctx, "SELECT * FROM spanning_tree(towns, weight => km)").await,
        "\
+-----+-----+------+--------+
| src | dst | edge | weight |
+-----+-----+------+--------+
| A   | B   | 0    | 4.0    |
| B   | C   | 1    | 8.0    |
| D   | C   | 4    | 2.0    |
| D   | E   | 6    | 9.0    |
| X   | Y   | 9    | 1.0    |
| Z   | X   | 11   | 5.0    |
+-----+-----+------+--------+"
    );
    // nx.maximum_spanning_edges(M): 53 km.
    assert_eq!(
        table(
            &ctx,
            "SELECT * FROM spanning_tree(towns, weight => km, objective => 'max')"
        )
        .await,
        "\
+-----+-----+------+--------+
| src | dst | edge | weight |
+-----+-----+------+--------+
| B   | C   | 1    | 8.0    |
| C   | A   | 2    | 11.0   |
| D   | E   | 6    | 9.0    |
| E   | C   | 7    | 14.0   |
| Y   | Z   | 10   | 6.0    |
| Z   | X   | 11   | 5.0    |
+-----+-----+------+--------+"
    );
    // Unweighted: the first rows that join something new, each weighing 1,
    // whichever the objective.
    for objective in ["min", "max"] {
        assert_eq!(
            table(
                &ctx,
                &format!("SELECT * FROM spanning_tree(towns, objective => '{objective}')")
            )
            .await,
            "\
+-----+-----+------+--------+
| src | dst | edge | weight |
+-----+-----+------+--------+
| A   | B   | 0    | 1.0    |
| B   | C   | 1    | 1.0    |
| C   | D   | 3    | 1.0    |
| D   | E   | 6    | 1.0    |
| X   | Y   | 8    | 1.0    |
| Y   | Z   | 10   | 1.0    |
+-----+-----+------+--------+"
        );
    }
}

#[tokio::test]
async fn totals_match_networkx_where_weights_tie() {
    let ctx = session().await;
    // len and total weight of nx.minimum_spanning_edges(M) and
    // nx.maximum_spanning_edges(M): 34 nodes and 77, one component each.
    for (graph, weight, objective, n, total) in [
        ("karate", "", "min", 33, "33.0"),
        ("karate", "", "max", 33, "33.0"),
        ("karate", "weight => abs(src - dst), ", "min", 33, "236.0"),
        ("karate", "weight => abs(src - dst), ", "max", 33, "528.0"),
        ("lesmis", "weight => weight, ", "min", 76, "105.0"),
        ("lesmis", "weight => weight, ", "max", 76, "366.0"),
    ] {
        let call = format!("spanning_tree({graph}, {weight}objective => '{objective}')");
        assert_eq!(
            table(
                &ctx,
                &format!("SELECT count(*) = {n} AS n, sum(weight) = {total} AS total FROM {call}")
            )
            .await,
            "\
+------+-------+
| n    | total |
+------+-------+
| true | true  |
+------+-------+",
            "{call}"
        );
        // The same edges on every run.
        let edges = format!("SELECT * FROM {call}");
        assert_eq!(table(&ctx, &edges).await, table(&ctx, &edges).await);
    }
}

/// One tree per component: `n - c` edges, `Q`, a component by itself,
/// adding none, and the components of the tree those of the graph.
#[tokio::test]
async fn it_has_nodes_less_components_edges_and_spans_them() {
    let ctx = session().await;
    for graph in ["karate", "lesmis", "towns"] {
        assert_eq!(
            table(
                &ctx,
                &format!(
                    "SELECT (SELECT count(*) FROM spanning_tree({graph})) = count(*) - \
                     count(DISTINCT connected_components) AS ok \
                     FROM connected_components({graph})"
                )
            )
            .await,
            "\
+------+
| ok   |
+------+
| true |
+------+",
            "{graph}"
        );
    }
    define(
        &ctx,
        "backbone",
        "SELECT src, dst FROM spanning_tree(towns, weight => km)",
        Some(VertexTable::new(TableReference::bare("places"), "id")),
    )
    .await;
    assert_eq!(
        table(
            &ctx,
            "SELECT count(*) AS differ FROM connected_components(towns) a \
             JOIN connected_components(backbone) b ON a.id = b.id \
             WHERE a.connected_components <> b.connected_components"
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
async fn it_takes_exclusions_and_partitions() {
    let ctx = session().await;
    // Without B, A's only road is the 11 km one.
    assert_eq!(
        table(
            &ctx,
            "SELECT * FROM spanning_tree(towns, weight => km, exclude => ['B', 'X'])"
        )
        .await,
        "\
+-----+-----+------+--------+
| src | dst | edge | weight |
+-----+-----+------+--------+
| C   | A   | 2    | 11.0   |
| D   | C   | 4    | 2.0    |
| D   | E   | 6    | 9.0    |
| Y   | Z   | 10   | 6.0    |
+-----+-----+------+--------+"
    );
    assert_eq!(
        table(
            &ctx,
            "SELECT partition AS long, count(*) AS n, sum(weight) AS km \
             FROM spanning_tree(towns, weight => km, partition => km > 6.5) \
             GROUP BY partition ORDER BY partition"
        )
        .await,
        // nx.minimum_spanning_edges over each value's rows.
        "\
+-------+---+------+
| long  | n | km   |
+-------+---+------+
| false | 4 | 12.0 |
| true  | 4 | 35.0 |
+-------+---+------+"
    );
}

#[tokio::test]
async fn errors_say_what_is_wrong() {
    let ctx = session().await;
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM spanning_tree(towns, objective => 'most')"
        )
        .await,
        "spanning_tree(objective => 'most') is not supported; use one of 'min', 'max'"
    );
    assert_eq!(
        error(&ctx, "SELECT * FROM spanning_tree(towns, weight => km - 1)").await,
        "weight expression produced a negative value (-0.5); weights must be non-negative"
    );
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM spanning_tree(towns, weight => nullif(km, 4.0))"
        )
        .await,
        "weight expression produced a null value; weights must be non-null"
    );
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM algorithms(towns, degree(), spanning_tree())"
        )
        .await,
        "algorithms(): spanning_tree() returns one row per edge it finds, not one per node; \
         call it on its own: SELECT * FROM spanning_tree(<graph>)"
    );
}

#[tokio::test]
async fn ursa_functions_lists_it() {
    let ctx = new_session();
    assert_eq!(
        table(
            &ctx,
            "SELECT name, family, networkx LIKE 'nx.minimum_spanning_edges(%' AS nx, \
             o['name'] AS output, o['type'] AS type \
             FROM (SELECT name, family, networkx, unnest(outputs) AS o FROM ursa_functions() \
                   WHERE name = 'spanning_tree')"
        )
        .await,
        "\
+---------------+-----------+------+--------+---------------+
| name          | family    | nx   | output | type          |
+---------------+-----------+------+--------+---------------+
| spanning_tree | algorithm | true | src    | Int64 or Utf8 |
| spanning_tree | algorithm | true | dst    | Int64 or Utf8 |
| spanning_tree | algorithm | true | edge   | Int64         |
| spanning_tree | algorithm | true | weight | Float64       |
+---------------+-----------+------+--------+---------------+"
    );
}
