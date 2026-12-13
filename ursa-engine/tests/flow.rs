//! Maximum flow and minimum cut in SQL (URSA-130), against NetworkX.
//!
//! Every expected value is a literal produced by NetworkX 3.7 on the same
//! rows, as its comment says: `nx.maximum_flow_value` and `nx.minimum_cut`
//! over `G = nx.DiGraph(rows)` or `U = nx.Graph(rows)`, with `capacity` 1 on
//! every edge where the call gives none. The cut rows are the edges from
//! `minimum_cut`'s first set to its second.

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
    // nx.maximum_flow_value(U, 0, 33) == 10 with capacity 1 per edge: ten
    // paths with no edge in common.
    assert_eq!(
        table(
            &ctx,
            "SELECT * FROM max_flow(karate, source => 0, target => 33, direction => 'both')"
        )
        .await,
        "\
+----------+
| max_flow |
+----------+
| 10.0     |
+----------+"
    );
    assert_eq!(
        table(
            &ctx,
            "SELECT src, dst, edge FROM min_cut(karate, source => 0, target => 33, \
             direction => 'both')"
        )
        .await,
        "\
+-----+-----+------+
| src | dst | edge |
+-----+-----+------+
| 0   | 8   | 7    |
| 0   | 31  | 15   |
| 1   | 30  | 23   |
| 2   | 8   | 26   |
| 2   | 27  | 29   |
| 2   | 28  | 30   |
| 2   | 32  | 31   |
| 9   | 33  | 44   |
| 13  | 33  | 45   |
| 19  | 33  | 52   |
+-----+-----+------+"
    );
    // Along the stored rows only, nx.maximum_flow_value(G, 0, 33) == 6.
    assert_eq!(
        table(
            &ctx,
            "SELECT m.max_flow, c.n, c.total FROM max_flow(karate, source => 0, target => 33) m, \
             (SELECT count(*) AS n, sum(capacity) AS total \
              FROM min_cut(karate, source => 0, target => 33)) c"
        )
        .await,
        "\
+----------+---+-------+
| max_flow | n | total |
+----------+---+-------+
| 6.0      | 6 | 6.0   |
+----------+---+-------+"
    );
    // nx.minimum_cut(G, 0, 33): rows 0, 1, 7, 15, 45 and 52 cross it.
    assert_eq!(
        table(
            &ctx,
            "SELECT string_agg(CAST(edge AS VARCHAR), ', ' ORDER BY edge) AS edges \
             FROM min_cut(karate, source => 0, target => 33)"
        )
        .await,
        "\
+---------------------+
| edges               |
+---------------------+
| 0, 1, 7, 15, 45, 52 |
+---------------------+"
    );
}

/// CLRS figure 26.1: s=0, t=5, max flow 23, cut {0, 1, 2, 4} | {3, 5}.
async fn clrs() -> SessionContext {
    let ctx = new_session();
    ctx.sql(
        "CREATE VIEW net AS SELECT * FROM (VALUES (0, 1, 16), (0, 2, 13), (1, 3, 12), \
         (2, 1, 4), (2, 4, 14), (3, 2, 9), (3, 5, 20), (4, 3, 7), (4, 5, 4)) AS t(src, dst, seats)",
    )
    .await
    .unwrap();
    registry_of(&ctx).put(GraphDef {
        name: "net".into(),
        edges: EdgeTable::new(TableReference::bare("net"), "src", "dst"),
        vertices: None,
    });
    ctx
}

#[tokio::test]
async fn capacities_from_an_expression() {
    let ctx = clrs().await;
    // nx.minimum_cut(G, 0, 5, capacity='seats') == (23, ({0, 1, 2, 4}, {3, 5})).
    assert_eq!(
        table(
            &ctx,
            "SELECT * FROM max_flow(net, source => 0, target => 5, capacity => seats)"
        )
        .await,
        "\
+----------+
| max_flow |
+----------+
| 23.0     |
+----------+"
    );
    assert_eq!(
        table(
            &ctx,
            "SELECT * FROM min_cut(net, source => 0, target => 5, capacity => seats)"
        )
        .await,
        "\
+-----+-----+------+----------+
| src | dst | edge | capacity |
+-----+-----+------+----------+
| 1   | 3   | 2    | 12.0     |
| 4   | 3   | 7    | 7.0      |
| 4   | 5   | 8    | 4.0      |
+-----+-----+------+----------+"
    );
    // Halving every capacity halves the flow; 'in' sends it back from 5 to 0.
    assert_eq!(
        table(
            &ctx,
            "SELECT a.max_flow AS half, b.max_flow AS back \
             FROM max_flow(net, source => 0, target => 5, capacity => seats / 2.0) a, \
             max_flow(net, source => 5, target => 0, capacity => seats, direction => 'in') b"
        )
        .await,
        "\
+------+------+
| half | back |
+------+------+
| 11.5 | 23.0 |
+------+------+"
    );
}

#[tokio::test]
async fn unit_capacities_parallel_rows_and_missing_ids() {
    let ctx = airports().await;
    // Two CDG -> NCE rows are two paths; LHR has one row to CDG.
    assert_eq!(
        table(
            &ctx,
            "SELECT a.max_flow AS cdg_nce, b.max_flow AS lhr_nce, c.max_flow AS syd_jfk \
             FROM max_flow(air, source => 'CDG', target => 'NCE') a, \
             max_flow(air, source => 'LHR', target => 'NCE') b, \
             max_flow(air, source => 'SYD', target => 'JFK') c"
        )
        .await,
        "\
+---------+---------+---------+
| cdg_nce | lhr_nce | syd_jfk |
+---------+---------+---------+
| 2.0     | 1.0     | 0.0     |
+---------+---------+---------+"
    );
    // An id from a query that is not a node: no row.
    assert_eq!(
        table(
            &ctx,
            "SELECT count(*) AS n FROM max_flow(air, source => (SELECT 'ZZZ'), target => 'NCE')"
        )
        .await,
        "\
+---+
| n |
+---+
| 0 |
+---+"
    );
}

#[tokio::test]
async fn errors_say_what_is_wrong() {
    let ctx = airports().await;
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM max_flow(air, source => 'JFK', target => 'JFK')"
        )
        .await,
        "max_flow(): the source and the target are the same node"
    );
    assert_eq!(
        error(&ctx, "SELECT * FROM min_cut(air, source => 'JFK')").await,
        "min_cut() needs 'target': min_cut(<graph>, source => <id>, target => <id>, \
         capacity => NULL, direction => 'out')"
    );
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM max_flow(air, source => 'JFK', target => 'XXX')"
        )
        .await,
        "max_flow(target =>): 'XXX' is not a node of graph 'air'"
    );
}
