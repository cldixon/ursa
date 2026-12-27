//! Graph functions in a LATERAL join (URSA-131): one call per row of the
//! tables before it, its arguments reading that row.

use std::path::Path;

use datafusion::arrow::util::pretty::pretty_format_batches;
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::index_builds;
use ursa_engine::graph::{registry_of, EdgeTable, GraphDef};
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
    ctx.sql("CREATE VIEW hubs AS SELECT * FROM (VALUES (0, 'zero'), (33, 'last'), (2, 'two')) t(id, name)")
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
    let frame = ctx
        .sql(sql)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {}", user_message(&e)));
    let batches = frame
        .collect()
        .await
        .unwrap_or_else(|e| panic!("{sql}: {}", user_message(&e)));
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

/// Close each hub in turn: one call per row, each leaving that row's node
/// out. nx.number_connected_components(U - v) is 3 for 0 (its largest
/// piece 27 nodes) and 1 for 33 and 2.
#[tokio::test]
async fn close_each_hub_in_turn() {
    let ctx = karate().await;
    assert_eq!(
        table(
            &ctx,
            "SELECT h.id, h.name, count(*) AS nodes, \
             count(DISTINCT c.connected_components) AS pieces \
             FROM hubs h, LATERAL connected_components(karate, exclude => h.id) c \
             GROUP BY h.id, h.name ORDER BY h.id"
        )
        .await,
        "\
+----+------+-------+--------+
| id | name | nodes | pieces |
+----+------+-------+--------+
| 0  | zero | 33    | 3      |
| 2  | two  | 33    | 1      |
| 33 | last | 33    | 1      |
+----+------+-------+--------+"
    );
    // The same as a lateral subquery, and with JOIN LATERAL ... ON TRUE.
    let sizes = "+----+---------+\n| id | largest |\n+----+---------+\n| 0  | 27      |\n\
                 | 2  | 33      |\n| 33 | 33      |\n+----+---------+";
    for sql in [
        "SELECT h.id, s.largest FROM hubs h, LATERAL (SELECT max(n) AS largest FROM \
         (SELECT count(*) AS n FROM connected_components(karate, exclude => h.id) \
         GROUP BY connected_components)) s ORDER BY h.id",
        "SELECT h.id, max(n) AS largest FROM hubs h JOIN LATERAL (SELECT count(*) AS n \
         FROM connected_components(karate, exclude => h.id) GROUP BY connected_components) s \
         ON TRUE GROUP BY h.id ORDER BY h.id",
    ] {
        assert_eq!(table(&ctx, sql).await, sizes, "{sql}");
    }
    // Each row's call is the call with that row's value written in.
    for id in [0, 2, 33] {
        let one = table(
            &ctx,
            &format!(
                "SELECT id, round(pagerank, 9) AS p FROM pagerank(karate, exclude => [{id}]) \
                 ORDER BY id"
            ),
        )
        .await;
        let each = table(
            &ctx,
            &format!(
                "SELECT c.id, round(c.pagerank, 9) AS p FROM hubs h, \
                 LATERAL pagerank(karate, exclude => h.id) c WHERE h.id = {id} ORDER BY c.id"
            ),
        )
        .await;
        assert_eq!(one, each, "{id}");
    }
}

/// Traversals too, with several outer columns and a filter; a left join
/// keeps a row whose call gives none, with NULLs.
#[tokio::test]
async fn traversals_filters_and_left_joins() {
    let ctx = karate().await;
    ctx.sql(
        "CREATE VIEW trips AS SELECT * FROM (VALUES (16, 33, 6), (16, 33, NULL), \
         (0, 33, 2), (16, 5, 6)) t(a, b, closed)",
    )
    .await
    .unwrap();
    // U.remove_node(6): 16 -> 5 -> 0 -> 8 -> 33 is 4 steps; without 5 and 6
    // closed, 16 reaches nothing (the left join's NULL row).
    assert_eq!(
        table(
            &ctx,
            "SELECT t.a, t.b, t.closed, count(p.step) AS steps FROM trips t \
             LEFT JOIN LATERAL shortest_path(karate, source => t.a, target => t.b, \
             direction => 'both', exclude => t.closed) p ON TRUE \
             GROUP BY t.a, t.b, t.closed ORDER BY t.a, t.b, t.closed NULLS FIRST"
        )
        .await,
        "\
+----+----+--------+-------+
| a  | b  | closed | steps |
+----+----+--------+-------+
| 0  | 33 | 2      | 2     |
| 16 | 5  | 6      | 1     |
| 16 | 33 |        | 4     |
| 16 | 33 | 6      | 4     |
+----+----+--------+-------+"
    );
    assert_eq!(
        table(
            &ctx,
            "SELECT t.a, p.src, p.dst FROM (VALUES (16)) t(a) \
             LEFT JOIN LATERAL shortest_path(karate, source => t.a, target => 33, \
             direction => 'both', exclude => [5, 6]) p ON TRUE"
        )
        .await,
        "\
+----+-----+-----+
| a  | src | dst |
+----+-----+-----+
| 16 |     |     |
+----+-----+-----+"
    );
    // The ON condition filters each row's rows.
    assert_eq!(
        table(
            &ctx,
            "SELECT h.id, count(*) AS near FROM hubs h JOIN LATERAL hop(karate, \
             seeds => h.id, steps => 2, direction => 'both') r ON r.distance = 1 \
             GROUP BY h.id ORDER BY h.id"
        )
        .await,
        "\
+----+------+
| id | near |
+----+------+
| 0  | 16   |
| 2  | 10   |
| 33 | 17   |
+----+------+"
    );
    // EXPLAIN shows the call, and a call's error is the call's.
    let plan = table(
        &ctx,
        "EXPLAIN SELECT * FROM hubs h, LATERAL degree(karate, exclude => h.id) d",
    )
    .await;
    assert!(plan.contains("GraphApply"), "{plan}");
    assert!(plan.contains("exclude=h.id"), "{plan}");
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM hubs h, LATERAL max_flow(karate, source => h.id, target => 33)"
        )
        .await,
        "max_flow(): the source and the target are the same node"
    );
}

/// An outer column read inside a query argument, and a repeated value,
/// which runs one call for its rows.
#[tokio::test]
async fn outer_columns_inside_query_arguments() {
    let ctx = karate().await;
    assert_eq!(
        table(
            &ctx,
            "SELECT n.name, count(DISTINCT c.connected_components) AS pieces \
             FROM (VALUES ('zero'), ('last'), ('zero')) n(name), \
             LATERAL connected_components(karate, \
             exclude => (SELECT id FROM hubs WHERE hubs.name = n.name)) c \
             GROUP BY n.name ORDER BY n.name"
        )
        .await,
        "\
+------+--------+
| name | pieces |
+------+--------+
| last | 1      |
| zero | 3      |
+------+--------+"
    );
}

/// Calls run several at a time, over inputs planned once (URSA-231), give the
/// rows of calls made one after another, in the same order, and the first
/// error. (At `ursa.notices = 'all'` they are made one after another.)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn calls_at_once_are_the_calls_in_turn() {
    let ctx = karate().await;
    let run = |sql: &'static str| async {
        ctx.sql(sql).await.unwrap().collect().await.unwrap();
    };
    run("SET datafusion.execution.target_partitions = 4").await;
    run(
        "CREATE VIEW timed AS SELECT src, dst, (src * 7 + dst * 5) % 11 AS at, \
         1.0 + (src + dst) % 3 AS cost FROM ties",
    )
    .await;
    // One partition of rows, so that they have an order.
    run(
        "CREATE VIEW people AS SELECT * FROM (VALUES (0), (1), (2), (3), (4), (5), (6), (8), \
         (13), (21), (27), (31), (32), (33)) t(id)",
    )
    .await;
    registry_of(&ctx).put(GraphDef {
        name: "meetings".into(),
        edges: EdgeTable::new(TableReference::bare("timed"), "src", "dst"),
        vertices: None,
    });
    let queries = [
        "SELECT * FROM people p, LATERAL temporal_reach(meetings, seeds => p.id, time => at) r",
        "SELECT * FROM people p, LATERAL temporal_reach(meetings, seeds => p.id, time => at, \
         start => p.id % 5, direction => 'both') r",
        "SELECT * FROM people p, LATERAL distances(meetings, source => p.id, weight => cost) r",
        "SELECT * FROM people p LEFT JOIN LATERAL hop(karate, seeds => p.id, steps => 2) r \
         ON r.id > p.id + 20",
        "SELECT p.id, r.* FROM people p, LATERAL (SELECT count(*) AS n, max(distance) AS far \
         FROM distances(karate, source => p.id, direction => 'both') WHERE id <> p.id) r",
        "SELECT * FROM people p, LATERAL connected_components(karate, exclude => p.id) c",
        "SELECT p.id, c.* FROM people p, LATERAL pagerank(meetings, weight => cost, \
         exclude => (SELECT id FROM hubs WHERE hubs.id = p.id)) c",
        // A value in two rows together, and one in two rows apart.
        "SELECT * FROM (VALUES (3, 1), (3, 2), (5, 3), (8, 4)) p(id, n), \
         LATERAL hop(karate, seeds => p.id) r",
        "SELECT * FROM (VALUES (3, 1), (5, 2), (3, 3), (8, 4)) p(id, n), \
         LATERAL hop(karate, seeds => p.id) r",
    ];
    for sql in queries {
        let at_once = table(&ctx, sql).await;
        let builds = index_builds(&ctx);
        assert_eq!(at_once, table(&ctx, sql).await, "{sql}");
        run("SET ursa.notices = 'all'").await;
        assert_eq!(at_once, table(&ctx, sql).await, "{sql}");
        run("SET ursa.notices = 'on'").await;
        // The calls and the other statements share an index.
        assert_eq!(index_builds(&ctx), builds, "{sql}");
    }
    let sql = "SELECT * FROM (VALUES (1), (2), (3), (4), (98), (5), (99)) p(id), \
               LATERAL distances(karate, source => p.id) r";
    let found = error(&ctx, sql).await;
    assert!(found.contains("98 is not a node"), "{found}");
}
