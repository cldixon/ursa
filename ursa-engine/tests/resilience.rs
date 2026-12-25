//! Network resilience in SQL (URSA-129): `articulation_points`, `bridges`
//! and `core_number`, against NetworkX.
//!
//! Every expected value is a literal produced by NetworkX 3 on the same
//! rows, as its comment says: `U = nx.Graph(nx.DiGraph(rows))` with
//! self-loops removed for the articulation points and core numbers, and
//! `nx.MultiDiGraph(rows).to_undirected()` for the bridges (a row each way
//! is one edge, two rows the same way two). `pieces` is the number of
//! `nx.biconnected_components(U)` holding the node, and `stranded` the
//! nodes of its component outside the largest piece of
//! `U.subgraph(component - {v})`.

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
    // sorted(nx.articulation_points(U)) == [0]; removing 0 leaves 3 pieces,
    // 6 nodes outside the largest.
    assert_eq!(
        table(
            &ctx,
            "SELECT id, pieces, stranded FROM articulation_points(karate) \
             WHERE articulation_point ORDER BY id"
        )
        .await,
        "\
+----+--------+----------+
| id | pieces | stranded |
+----+--------+----------+
| 0  | 3      | 6        |
+----+--------+----------+"
    );
    // Every other node is one piece without it (nx.biconnected_components).
    assert_eq!(
        table(
            &ctx,
            "SELECT count(*) AS n FROM articulation_points(karate) \
             WHERE NOT articulation_point AND pieces = 1 AND stranded = 0"
        )
        .await,
        "\
+----+
| n  |
+----+
| 33 |
+----+"
    );
    // list(nx.bridges(U)) == [(0, 11)], the edge table's row 9.
    assert_eq!(
        table(&ctx, "SELECT * FROM bridges(karate)").await,
        "\
+-----+-----+------+
| src | dst | edge |
+-----+-----+------+
| 0   | 11  | 9    |
+-----+-----+------+"
    );
    // [nx.core_number(U)[i] for i in range(34)]
    assert_eq!(
        table(
            &ctx,
            "SELECT array_agg(core_number ORDER BY id) AS cores FROM core_number(karate)"
        )
        .await,
        "\
+--------------------------------------------------------------------------------------------------------+
| cores                                                                                                  |
+--------------------------------------------------------------------------------------------------------+
| [4, 4, 4, 4, 3, 3, 3, 4, 4, 2, 3, 1, 2, 4, 2, 2, 2, 2, 2, 3, 2, 2, 2, 3, 3, 3, 2, 3, 3, 3, 4, 3, 4, 4] |
+--------------------------------------------------------------------------------------------------------+"
    );
}

#[tokio::test]
async fn string_ids_parallel_rows_self_loops_and_isolated_nodes() {
    let ctx = airports().await;
    // NetworkX on the same rows (see the module docs). CDG is a cut vertex
    // although two rows join it to NCE: articulation points read the simple
    // view. XYZ is on no edge: no piece.
    assert_eq!(
        table(
            &ctx,
            "SELECT a.id, articulation_point, pieces, stranded, core_number \
             FROM articulation_points(air) a JOIN core_number(air) c ON a.id = c.id \
             ORDER BY a.id"
        )
        .await,
        "\
+-----+--------------------+--------+----------+-------------+
| id  | articulation_point | pieces | stranded | core_number |
+-----+--------------------+--------+----------+-------------+
| ADL | false              | 1      | 0        | 1           |
| CDG | true               | 2      | 1        | 2           |
| DUB | true               | 2      | 1        | 1           |
| JFK | false              | 1      | 0        | 2           |
| LHR | true               | 2      | 2        | 2           |
| MEL | true               | 2      | 1        | 1           |
| NCE | false              | 1      | 0        | 1           |
| SNN | false              | 1      | 0        | 1           |
| SYD | false              | 1      | 0        | 1           |
| XYZ | false              | 0      | 0        | 0           |
+-----+--------------------+--------+----------+-------------+"
    );
    // nx.bridges(nx.MultiDiGraph(rows).to_undirected()): LHR-DUB (a row
    // each way, one edge, named by its first row, 5), DUB-SNN, SYD-MEL and
    // MEL-ADL. CDG-NCE is two edges, so not a bridge; the self-loop never.
    assert_eq!(
        table(&ctx, "SELECT * FROM bridges(air)").await,
        "\
+-----+-----+------+
| src | dst | edge |
+-----+-----+------+
| LHR | DUB | 5    |
| DUB | SNN | 7    |
| SYD | MEL | 11   |
| MEL | ADL | 13   |
+-----+-----+------+"
    );
}

/// Direction is ignored: the reversed rows give the same answers, and a
/// directed path is a path.
#[tokio::test]
async fn edges_are_read_as_undirected() {
    let ctx = new_session();
    graph(&ctx, "fwd", "(0, 1), (1, 2), (2, 3)", None).await;
    graph(&ctx, "rev", "(1, 0), (2, 1), (3, 2)", None).await;
    for g in ["fwd", "rev"] {
        assert_eq!(
            table(
                &ctx,
                &format!(
                    "SELECT a.id, articulation_point, pieces, stranded, core_number \
                     FROM articulation_points({g}) a JOIN core_number({g}) c USING (id) \
                     ORDER BY a.id"
                )
            )
            .await,
            "\
+----+--------------------+--------+----------+-------------+
| id | articulation_point | pieces | stranded | core_number |
+----+--------------------+--------+----------+-------------+
| 0  | false              | 1      | 0        | 1           |
| 1  | true               | 2      | 1        | 1           |
| 2  | true               | 2      | 1        | 1           |
| 3  | false              | 1      | 0        | 1           |
+----+--------------------+--------+----------+-------------+",
            "{g}"
        );
        // The rows' own direction, in edge order.
        let edges = table(&ctx, &format!("SELECT * FROM bridges({g})")).await;
        let want = if g == "fwd" {
            "\
+-----+-----+------+
| src | dst | edge |
+-----+-----+------+
| 0   | 1   | 0    |
| 1   | 2   | 1    |
| 2   | 3   | 2    |
+-----+-----+------+"
        } else {
            "\
+-----+-----+------+
| src | dst | edge |
+-----+-----+------+
| 1   | 0   | 0    |
| 2   | 1   | 1    |
| 3   | 2   | 2    |
+-----+-----+------+"
        };
        assert_eq!(edges, want, "{g}");
    }
    // A cycle has no cut vertex and no bridge; a cycle is a 2-core.
    graph(&ctx, "ring", "(0, 1), (1, 2), (2, 3), (3, 0)", None).await;
    assert_eq!(
        table(
            &ctx,
            "SELECT count(*) FILTER (WHERE articulation_point) AS cut, min(core_number) AS k \
             FROM articulation_points(ring) JOIN core_number(ring) USING (id)"
        )
        .await,
        "\
+-----+---+
| cut | k |
+-----+---+
| 0   | 2 |
+-----+---+"
    );
    assert_eq!(
        table(&ctx, "SELECT count(*) AS n FROM bridges(ring)").await,
        "\
+---+
| n |
+---+
| 0 |
+---+"
    );
}

/// The edge column is the row of the edge table, so a bridge joins back to
/// its row: here with a vertex table that drops a row (its end is not a
/// node), so the index's edge ids and the table's rows differ.
#[tokio::test]
async fn the_edge_column_is_the_edge_tables_row() {
    let ctx = new_session();
    // Row 0 names node 9, which is not in the vertex table: dropped.
    graph(
        &ctx,
        "g",
        "(9, 1), (1, 2), (2, 3), (3, 1), (3, 4)",
        Some("(1), (2), (3), (4)"),
    )
    .await;
    assert_eq!(
        table(
            &ctx,
            "SELECT b.src, b.dst, b.edge, e.src AS row_src, e.dst AS row_dst FROM bridges(g) b \
             JOIN (SELECT row_number() OVER () - 1 AS edge, src, dst FROM g_edges) e \
             USING (edge)"
        )
        .await,
        "\
+-----+-----+------+---------+---------+
| src | dst | edge | row_src | row_dst |
+-----+-----+------+---------+---------+
| 3   | 4   | 4    | 3       | 4       |
+-----+-----+------+---------+---------+"
    );
}

/// The two per-node functions compose in `algorithms`; `bridges`, whose rows
/// are edges, runs on its own.
#[tokio::test]
async fn per_node_functions_compose_and_bridges_does_not() {
    let ctx = airports().await;
    assert_eq!(
        table(
            &ctx,
            "SELECT id, cut_articulation_point, cut_stranded, core_number \
             FROM algorithms(air, cut => articulation_points(), core_number()) \
             WHERE cut_articulation_point ORDER BY cut_stranded DESC, id LIMIT 2"
        )
        .await,
        "\
+-----+------------------------+--------------+-------------+
| id  | cut_articulation_point | cut_stranded | core_number |
+-----+------------------------+--------------+-------------+
| LHR | true                   | 2            | 2           |
| CDG | true                   | 1            | 2           |
+-----+------------------------+--------------+-------------+"
    );
    assert_eq!(
        error(&ctx, "SELECT * FROM algorithms(air, degree(), bridges())").await,
        "algorithms(): bridges() returns one row per edge it finds, not one per node; call it \
         on its own: SELECT * FROM bridges(<graph>)"
    );
    assert_eq!(
        error(&ctx, "SELECT * FROM bridges(air, direction => 'both')").await,
        "bridges() has no parameter 'direction'. Its parameters are: exclude, exclude_edges, \
         partition"
    );
}

/// `ursa_functions()` lists the three, `bridges` with its edge keys.
#[tokio::test]
async fn the_catalog_lists_them() {
    let ctx = new_session();
    assert_eq!(
        table(
            &ctx,
            "SELECT name, family, o['name'] AS output, o['type'] AS type \
             FROM (SELECT name, family, unnest(outputs) AS o FROM ursa_functions() \
             WHERE name IN ('articulation_points', 'bridges', 'core_number'))"
        )
        .await,
        "\
+---------------------+-----------+--------------------+---------------+
| name                | family    | output             | type          |
+---------------------+-----------+--------------------+---------------+
| articulation_points | algorithm | articulation_point | Boolean       |
| articulation_points | algorithm | pieces             | UInt32        |
| articulation_points | algorithm | stranded           | UInt32        |
| articulation_points | algorithm | stranded_weight    | Float64       |
| bridges             | algorithm | src                | Int64 or Utf8 |
| bridges             | algorithm | dst                | Int64 or Utf8 |
| bridges             | algorithm | edge               | Int64         |
| core_number         | algorithm | core_number        | UInt32        |
+---------------------+-----------+--------------------+---------------+"
    );
}
