//! Edge betweenness in SQL (URSA-129), against NetworkX.
//!
//! Every expected value is a literal produced by NetworkX 3.7 on the same
//! rows, as its comment says: `G = nx.DiGraph(rows)`, `U = nx.Graph(rows)`,
//! and `nx.MultiDiGraph(rows)` where rows repeat, each with
//! `nx.edge_betweenness_centrality(..., normalized=False)`.

use std::path::Path;

use datafusion::arrow::util::pretty::pretty_format_batches;
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{registry_of, EdgeTable, GraphDef, VertexTable};
use ursa_engine::{new_session, user_message};

/// A graph `name` over the rows `edges` (a `VALUES` list of `(src, dst)`),
/// with the vertex table `nodes` (a `VALUES` list of ids) if given.
async fn graph(ctx: &SessionContext, name: &str, edges: &str, nodes: Option<&str>) {
    let view = format!("{name}_edges");
    ctx.sql(&format!(
        "CREATE VIEW {view} AS SELECT * FROM (VALUES {edges}) AS t(src, dst)"
    ))
    .await
    .unwrap();
    let vertices = match nodes {
        Some(nodes) => {
            let table = format!("{name}_nodes");
            ctx.sql(&format!(
                "CREATE VIEW {table} AS SELECT * FROM (VALUES {nodes}) AS t(id)"
            ))
            .await
            .unwrap();
            Some(VertexTable::new(TableReference::bare(table), "id"))
        }
        None => None,
    };
    registry_of(ctx).put(GraphDef {
        name: name.into(),
        edges: EdgeTable::new(TableReference::bare(view), "src", "dst"),
        vertices,
    });
}

async fn karate() -> SessionContext {
    let ctx = new_session();
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../python/ursa/datasets/data/karate_edges.csv");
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

/// Airports with string ids: the triangle JFK-LHR-CDG (rows both ways but
/// one), DUB off LHR (a row each way) and SNN off DUB (one row), NCE off
/// CDG by two rows the same way (two airlines) and a self-loop, a second
/// component SYD-MEL-ADL, and XYZ, on no edge, from the vertex table.
const AIRPORTS: &str = "('JFK', 'LHR'), ('LHR', 'JFK'), ('LHR', 'CDG'), ('CDG', 'LHR'), \
     ('CDG', 'JFK'), ('LHR', 'DUB'), ('DUB', 'LHR'), ('DUB', 'SNN'), ('CDG', 'NCE'), \
     ('CDG', 'NCE'), ('NCE', 'NCE'), ('SYD', 'MEL'), ('MEL', 'SYD'), ('MEL', 'ADL')";
const AIRPORT_IDS: &str = "('JFK'), ('LHR'), ('CDG'), ('DUB'), ('SNN'), ('NCE'), ('SYD'), \
     ('MEL'), ('ADL'), ('XYZ')";

async fn airports() -> SessionContext {
    let ctx = new_session();
    graph(&ctx, "air", AIRPORTS, Some(AIRPORT_IDS)).await;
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
async fn karate_matches_networkx() {
    let ctx = karate().await;
    // nx.edge_betweenness_centrality(U, normalized=False), the five largest;
    // each pair is named by its row in the edge table.
    assert_eq!(
        table(
            &ctx,
            "SELECT src, dst, edge, round(edge_betweenness, 9) AS eb \
             FROM edge_betweenness(karate, direction => 'both') \
             ORDER BY edge_betweenness DESC, edge LIMIT 5"
        )
        .await,
        "\
+-----+-----+------+--------------+
| src | dst | edge | eb           |
+-----+-----+------+--------------+
| 0   | 31  | 15   | 71.392857143 |
| 0   | 6   | 5    | 43.833333333 |
| 0   | 5   | 4    | 43.833333333 |
| 0   | 2   | 1    | 43.638888889 |
| 0   | 8   | 7    | 41.648412698 |
+-----+-----+------+--------------+"
    );
    // Every row is a pair once; the scores sum to the pairs' distances.
    assert_eq!(
        table(
            &ctx,
            "SELECT count(*) AS n, round(sum(edge_betweenness), 6) AS total \
             FROM edge_betweenness(karate, direction => 'both')"
        )
        .await,
        "\
+----+--------+
| n  | total  |
+----+--------+
| 78 | 1351.0 |
+----+--------+"
    );
    // Directed: nx.edge_betweenness_centrality(G, normalized=False).
    assert_eq!(
        table(
            &ctx,
            "SELECT src, dst, edge, round(edge_betweenness, 9) AS eb \
             FROM edge_betweenness(karate) ORDER BY edge_betweenness DESC, edge LIMIT 3"
        )
        .await,
        "\
+-----+-----+------+-------------+
| src | dst | edge | eb          |
+-----+-----+------+-------------+
| 1   | 2   | 16   | 6.5         |
| 2   | 28  | 30   | 5.166666667 |
| 0   | 2   | 1    | 4.333333333 |
+-----+-----+------+-------------+"
    );
}

#[tokio::test]
async fn string_ids_parallel_rows_and_self_loops() {
    let ctx = airports().await;
    // nx.edge_betweenness_centrality(nx.MultiDiGraph(rows), normalized=False):
    // the two CDG -> NCE rows share the pairs that end at NCE, and the
    // self-loop is on no path.
    assert_eq!(
        table(&ctx, "SELECT * FROM edge_betweenness(air)").await,
        "\
+-----+-----+------+------------------+
| src | dst | edge | edge_betweenness |
+-----+-----+------+------------------+
| JFK | LHR | 0    | 5.0              |
| LHR | JFK | 1    | 2.0              |
| LHR | CDG | 2    | 6.0              |
| CDG | LHR | 3    | 3.0              |
| CDG | JFK | 4    | 1.0              |
| LHR | DUB | 5    | 6.0              |
| DUB | LHR | 6    | 4.0              |
| DUB | SNN | 7    | 4.0              |
| CDG | NCE | 8    | 2.0              |
| CDG | NCE | 9    | 2.0              |
| NCE | NCE | 10   | 0.0              |
| SYD | MEL | 11   | 2.0              |
| MEL | SYD | 12   | 1.0              |
| MEL | ADL | 13   | 2.0              |
+-----+-----+------+------------------+"
    );
    // nx.edge_betweenness_centrality(U, normalized=False), U without the
    // self-loop: a pair joined either way is one row, its first.
    assert_eq!(
        table(
            &ctx,
            "SELECT * FROM edge_betweenness(air, direction => 'both')"
        )
        .await,
        "\
+-----+-----+------+------------------+
| src | dst | edge | edge_betweenness |
+-----+-----+------+------------------+
| JFK | LHR | 0    | 3.0              |
| LHR | CDG | 2    | 6.0              |
| CDG | JFK | 4    | 2.0              |
| LHR | DUB | 5    | 8.0              |
| DUB | SNN | 7    | 5.0              |
| CDG | NCE | 8    | 5.0              |
| SYD | MEL | 11   | 2.0              |
| MEL | ADL | 13   | 2.0              |
+-----+-----+------+------------------+"
    );
}

#[tokio::test]
async fn in_reads_the_reversed_rows_and_weights_pick_the_cheap_route() {
    let ctx = new_session();
    // A diamond 0 -> 1 -> 3, 0 -> 2 -> 3 with the left route cheaper.
    ctx.sql(
        "CREATE VIEW d AS SELECT * FROM (VALUES (0, 1, 1.0), (0, 2, 5.0), (1, 3, 1.0), \
         (2, 3, 5.0)) AS t(src, dst, cost)",
    )
    .await
    .unwrap();
    registry_of(&ctx).put(GraphDef {
        name: "d".into(),
        edges: EdgeTable::new(TableReference::bare("d"), "src", "dst"),
        vertices: None,
    });
    // Unweighted, the pair (0, 3) splits: 1.5 on every row, in and out alike.
    for dir in ["out", "in"] {
        assert_eq!(
            table(
                &ctx,
                &format!(
                    "SELECT edge, edge_betweenness FROM edge_betweenness(d, direction => '{dir}')"
                )
            )
            .await,
            "\
+------+------------------+
| edge | edge_betweenness |
+------+------------------+
| 0    | 1.5              |
| 1    | 1.5              |
| 2    | 1.5              |
| 3    | 1.5              |
+------+------------------+",
            "{dir}"
        );
    }
    // Weighted, the left route carries (0, 3).
    assert_eq!(
        table(
            &ctx,
            "SELECT edge, edge_betweenness FROM edge_betweenness(d, weight => cost)"
        )
        .await,
        "\
+------+------------------+
| edge | edge_betweenness |
+------+------------------+
| 0    | 2.0              |
| 1    | 1.0              |
| 2    | 2.0              |
| 3    | 1.0              |
+------+------------------+"
    );
}

#[tokio::test]
async fn it_does_not_compose_with_per_node_functions() {
    let ctx = airports().await;
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM algorithms(air, degree(), edge_betweenness())"
        )
        .await,
        "algorithms(): edge_betweenness() returns one row per edge it finds, not one per \
         node; call it on its own: SELECT * FROM edge_betweenness(<graph>)"
    );
}
