//! The reach of a set in SQL (URSA-180): `hop(per_seed => false)` and
//! `distances(source => [...])`, many nodes read as one source.
//!
//! Expected values are literals from NetworkX 3.7 on the same rows:
//! `G = nx.DiGraph(rows)`, `U = nx.Graph(rows)`, with `weight` attributes
//! for the weighted graph. `hop`'s are
//! `nx.multi_source_dijkstra_path_length(G, seeds, cutoff=steps,
//! weight=None)` without the seeds, `distances`'
//! `nx.multi_source_dijkstra(G, sources)`. The per-set rows are also held to
//! the `GROUP BY` over the per-seed rows that they replace.

use std::path::Path;

use datafusion::arrow::array::{Array, AsArray};
use datafusion::arrow::compute::cast;
use datafusion::arrow::datatypes::DataType;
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
    let karate = Path::new(env!("CARGO_MANIFEST_DIR")).join("../datasets/karate_edges.csv");
    define(
        &ctx,
        "karate",
        "ties",
        &format!("SELECT * FROM '{}'", karate.display()),
    )
    .await;
    // A weighted directed graph with string ids: a cycle A, B, C that
    // reaches D, E and F; X and Y, which reach E and F; and P -> Q apart.
    define(
        &ctx,
        "roads",
        "road",
        "SELECT * FROM (VALUES ('A', 'B', 1.0), ('B', 'C', 2.0), ('C', 'A', 1.0), \
         ('A', 'D', 7.0), ('C', 'D', 3.0), ('D', 'E', 0.0), ('E', 'F', 2.5), ('X', 'E', 1.0), \
         ('X', 'Y', 1.0), ('Y', 'F', 1.0), ('P', 'Q', 4.0)) AS t(src, dst, weight)",
    )
    .await;
    // 2,000 nodes, directed, sparse enough to have several levels, with
    // nodes nothing reaches.
    define(
        &ctx,
        "sparse",
        "links",
        "SELECT (i * 7919) % 2003 AS src, (i * i + 13 * i) % 1009 AS dst \
         FROM generate_series(1, 2600) AS t(i)",
    )
    .await;
    ctx
}

/// Every row of a query, its values as strings joined by spaces.
async fn rows(ctx: &SessionContext, sql: &str) -> Vec<String> {
    let frame = ctx.sql(sql).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
    let batches = frame
        .collect()
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    let mut out = Vec::new();
    for b in batches {
        let columns: Vec<_> = b
            .columns()
            .iter()
            .map(|c| cast(c, &DataType::Utf8).unwrap())
            .collect();
        for i in 0..b.num_rows() {
            let row: Vec<&str> = columns
                .iter()
                .map(|c| {
                    let c = c.as_string::<i32>();
                    if c.is_valid(i) {
                        c.value(i)
                    } else {
                        "NULL"
                    }
                })
                .collect();
            out.push(row.join(" "));
        }
    }
    out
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
async fn hop_from_a_set_is_networkx_multi_source() {
    let ctx = session().await;
    let reach = |graph: &'static str, args: &'static str| {
        let ctx = &ctx;
        async move {
            rows(
                ctx,
                &format!(
                    "SELECT id, distance FROM hop({graph}, {args}, per_seed => false) ORDER BY id"
                ),
            )
            .await
            .join(", ")
        }
    };
    assert_eq!(
        reach(
            "karate",
            "seeds => [16, 26], steps => 1000, direction => 'both'"
        )
        .await,
        "0 2, 1 3, 2 3, 3 3, 4 2, 5 1, 6 1, 7 3, 8 2, 9 2, 10 2, 11 3, 12 3, 13 2, 14 2, 15 2, \
         17 3, 18 2, 19 2, 20 2, 21 3, 22 2, 23 2, 24 3, 25 3, 27 2, 28 2, 29 1, 30 2, 31 2, \
         32 2, 33 1"
    );
    // cutoff=2.
    assert_eq!(
        reach(
            "karate",
            "seeds => [16, 26, 24], steps => 2, direction => 'both'"
        )
        .await,
        "0 2, 2 2, 4 2, 5 1, 6 1, 8 2, 9 2, 10 2, 13 2, 14 2, 15 2, 18 2, 19 2, 20 2, 22 2, \
         23 2, 25 1, 27 1, 28 2, 29 1, 30 2, 31 1, 32 2, 33 1"
    );
    // On the rows as directed edges, and on G.reverse(). 1 reaches the seed
    // 2, and 30 the seed 32: neither is a row.
    assert_eq!(
        reach("karate", "seeds => [1, 2], steps => 1000").await,
        "3 1, 7 1, 8 1, 9 1, 12 2, 13 1, 17 1, 19 1, 21 1, 27 1, 28 1, 30 1, 31 2, 32 1, 33 2"
    );
    assert_eq!(
        reach(
            "karate",
            "seeds => [30, 32], steps => 1000, direction => 'in'"
        )
        .await,
        "0 2, 1 1, 2 1, 8 1, 14 1, 15 1, 18 1, 20 1, 22 1, 23 1, 24 2, 25 2, 26 2, 28 2, 29 1, \
         31 1"
    );
    // P -> Q is another piece: no rows for it.
    assert_eq!(
        reach("roads", "seeds => ['A', 'X'], steps => 1000").await,
        "B 1, C 2, D 1, E 1, F 2, Y 1"
    );
    assert_eq!(
        reach(
            "roads",
            "seeds => ['F', 'B'], steps => 1000, direction => 'in'"
        )
        .await,
        "A 1, C 2, D 2, E 1, X 2, Y 1"
    );
}

/// The call answers what the `GROUP BY` over the per-seed rows answers, the
/// seeds left out, and names the first in node order of the nearest seeds.
#[tokio::test]
async fn hop_from_a_set_is_the_group_by_over_its_seeds() {
    let ctx = session().await;
    for (graph, seeds) in [
        ("karate", "SELECT unnest([33, 5, 16, 0])"),
        ("karate", "SELECT id FROM degree(karate) WHERE id % 5 = 2"),
        ("sparse", "SELECT unnest([700, 3, 41])"),
        // Every seventh node, and each of them twice.
        (
            "sparse",
            "SELECT id FROM degree(sparse), (VALUES (1), (2)) WHERE id % 7 = 3",
        ),
    ] {
        for direction in ["out", "in", "both"] {
            for steps in [1, 2, 1000] {
                let hop = format!(
                    "hop({graph}, seeds => ({seeds}), steps => {steps}, direction => '{direction}'"
                );
                // degree gives the nodes in node order.
                let grouped = rows(
                    &ctx,
                    &format!(
                        "WITH place AS (SELECT id, row_number() OVER () AS place \
                                        FROM degree({graph})), \
                         near AS (SELECT h.id, h.seed, h.distance, \
                                         row_number() OVER (PARTITION BY h.id \
                                             ORDER BY h.distance, p.place) AS nth \
                                  FROM {hop}) h JOIN place p ON p.id = h.seed) \
                         SELECT id, seed, distance FROM near \
                         WHERE nth = 1 AND id NOT IN ({seeds}) ORDER BY id"
                    ),
                )
                .await;
                let set = rows(
                    &ctx,
                    &format!(
                        "SELECT id, seed, distance FROM {hop}, per_seed => false) ORDER BY id"
                    ),
                )
                .await;
                assert!(!set.is_empty(), "{hop}");
                assert_eq!(set, grouped, "{hop}");
                let least = rows(
                    &ctx,
                    &format!(
                        "SELECT id, min(distance) FROM {hop}) WHERE id NOT IN ({seeds}) \
                         GROUP BY id ORDER BY id"
                    ),
                )
                .await;
                // Without the seed column, which is then not computed.
                let distances = rows(
                    &ctx,
                    &format!("SELECT id, distance FROM {hop}, per_seed => false) ORDER BY id"),
                )
                .await;
                assert_eq!(distances, least, "{hop}");
            }
        }
    }
}

#[tokio::test]
async fn hop_from_a_set_at_the_edges() {
    let ctx = session().await;
    // The default is per seed, as is per_seed => true.
    for args in ["", ", per_seed => true"] {
        assert_eq!(
            rows(
                &ctx,
                &format!(
                    "SELECT * FROM hop(roads, seeds => ['A', 'B'], steps => 1{args}) \
                     ORDER BY seed, id"
                )
            )
            .await,
            ["A B 1", "A D 1", "B C 1"]
        );
    }
    let set = |args: &str| format!("SELECT * FROM hop(roads, {args}, per_seed => false)");
    // Every node a seed, no step, no seed: nothing.
    for args in [
        "seeds => (SELECT id FROM degree(roads)), steps => 9",
        "seeds => ['A'], steps => 0",
        "seeds => []",
        "seeds => (SELECT 'nobody')",
        "seeds => ['A'], exclude => ['A']",
    ] {
        assert!(rows(&ctx, &set(args)).await.is_empty(), "{args}");
    }
    // Without E, X reaches F through Y only; without the edge A -> D, C is
    // the way to D.
    assert_eq!(
        rows(
            &ctx,
            &format!(
                "{} ORDER BY id",
                set("seeds => ['X', 'A'], steps => 9, exclude => ['E'], \
                     exclude_edges => (SELECT 'A', 'D')")
            )
        )
        .await,
        ["A B 1", "A C 2", "A D 3", "X F 2", "X Y 1"]
    );
    assert_eq!(
        error(&ctx, &set("seeds => ['A', 'nobody']")).await,
        "hop(seeds =>): 'nobody' is not a node of graph 'roads'"
    );
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM hop(roads, seeds => ['A'], per_seed => 'no')"
        )
        .await,
        "hop(per_seed =>) must be a boolean; got 'no'"
    );
}

#[tokio::test]
async fn distances_from_several_sources_are_networkx_multi_source() {
    let ctx = session().await;
    let from = |args: &'static str| {
        let ctx = &ctx;
        async move {
            rows(
                ctx,
                &format!(
                    "SELECT id, distance, predecessor FROM distances(roads, {args}) ORDER BY id"
                ),
            )
            .await
            .join(", ")
        }
    };
    assert_eq!(
        from("source => ['A', 'X'], weight => weight").await,
        "A 0.0 NULL, B 1.0 A, C 3.0 B, D 6.0 C, E 1.0 X, F 2.0 Y, X 0.0 NULL, Y 1.0 X"
    );
    // A query, on G.reverse().
    assert_eq!(
        from("source => (SELECT unnest(['F', 'B'])), weight => weight, direction => 'in'").await,
        "A 1.0 B, B 0.0 NULL, C 2.0 A, D 2.5 E, E 2.5 F, F 0.0 NULL, X 2.0 Y, Y 1.0 F"
    );
    // cutoff=3.
    assert_eq!(
        from("source => ['A', 'X'], weight => weight, max_distance => 3").await,
        "A 0.0 NULL, B 1.0 A, C 3.0 B, E 1.0 X, F 2.0 Y, X 0.0 NULL, Y 1.0 X"
    );
    // Without a weight: the edges from the nearest.
    let unweighted = rows(
        &ctx,
        "SELECT id, distance FROM distances(roads, source => ['A', 'X']) ORDER BY id",
    )
    .await;
    assert_eq!(
        unweighted.join(", "),
        "A 0.0, B 1.0, C 2.0, D 1.0, E 1.0, F 2.0, X 0.0, Y 1.0"
    );
}

/// From several sources, the distance is the least over the sources one at a
/// time; and unweighted it is `hop`'s, with the sources at 0.
#[tokio::test]
async fn distances_from_several_sources_are_the_least_over_them() {
    let ctx = session().await;
    for direction in ["out", "in", "both"] {
        let one = |s: i64| {
            format!(
                "SELECT id, distance FROM distances(karate, source => {s}, weight => \
                 1 + (src * dst) % 4, direction => '{direction}')"
            )
        };
        let least = rows(
            &ctx,
            &format!(
                "SELECT id, min(distance) FROM ({} UNION ALL {} UNION ALL {}) GROUP BY id \
                 ORDER BY id",
                one(5),
                one(24),
                one(33)
            ),
        )
        .await;
        let set = rows(
            &ctx,
            &format!(
                "SELECT id, distance FROM distances(karate, source => [33, 5, 24, 5], \
                 weight => 1 + (src * dst) % 4, direction => '{direction}') ORDER BY id"
            ),
        )
        .await;
        assert_eq!(set, least, "{direction}");

        let seeds = "SELECT id FROM degree(sparse) WHERE id % 50 = 7";
        let hops = rows(
            &ctx,
            &format!(
                "SELECT id, distance FROM hop(sparse, seeds => ({seeds}), steps => 1000, \
                 direction => '{direction}', per_seed => false) \
                 UNION ALL SELECT id, 0 FROM ({seeds}) ORDER BY id"
            ),
        )
        .await;
        let distances = rows(
            &ctx,
            &format!(
                "SELECT id, hops FROM distances(sparse, source => ({seeds}), \
                 direction => '{direction}') ORDER BY id"
            ),
        )
        .await;
        assert_eq!(distances, hops, "{direction}");
    }
}
