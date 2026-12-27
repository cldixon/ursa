//! The functions of two-mode graphs over an edge table between two vertex
//! tables (URSA-243): `bipartite_projection`, `bipartite_sets` and
//! `max_matching` on `customer -> product`, whose sides are the two tables.
//!
//! Expected values are literals from NetworkX 3.7 on the same rows, each node
//! named by its table and key (`nx.Graph([(('c', 1), ('p', 1)), ...])`), or
//! the same call over the same edges in a graph without vertex tables, whose
//! ids are made different by a letter in front.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

use datafusion::arrow::array::AsArray;
use datafusion::arrow::compute::cast;
use datafusion::arrow::datatypes::DataType;
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::database::{self, Database, OpenOptions};
use ursa_engine::graph::{
    index_builds, index_loads, registry_of, EdgeTable, Label, PropertyGraph, VertexTable,
};
use ursa_engine::{new_session, user_message};

/// An edge table `edges (c, p)` of the graph `graph`, from `customer (id)` to
/// `product (id)`.
fn between(graph: &str, edges: &str, customer: &str, product: &str) -> PropertyGraph {
    PropertyGraph {
        name: graph.into(),
        vertex_tables: vec![
            VertexTable::new(TableReference::bare(customer), "id"),
            VertexTable::new(TableReference::bare(product), "id"),
        ],
        edge_tables: vec![EdgeTable {
            source_vertex: Some(customer.into()),
            destination_vertex: Some(product.into()),
            ..EdgeTable::new(TableReference::bare(edges), "c", "p")
        }],
        spellings: Default::default(),
    }
}

async fn view(ctx: &SessionContext, name: &str, sql: &str) {
    ctx.sql(&format!("CREATE VIEW {name} AS {sql}"))
        .await
        .unwrap_or_else(|e| panic!("{name}: {e}"));
}

/// `shop`: customers and products numbered alike, neither in the order of
/// their ids. Customer 6 and product 5 have no edge. Three rows are no edge:
/// from a product's id, to a customer's, and to NULL.
async fn session() -> SessionContext {
    let ctx = new_session();
    for (name, ids) in [
        ("customer", "(4), (2), (1), (3), (5), (6)"),
        ("product", "(1), (2), (3), (4), (5), (7)"),
    ] {
        view(
            &ctx,
            name,
            &format!("SELECT * FROM (VALUES {ids}) AS t(id)"),
        )
        .await;
    }
    let bought = "SELECT * FROM (VALUES (1, 1), (1, 2), (7, 1), (2, 1), (2, 2), (2, 3), (2, 6), \
                  (3, 1), (3, 4), (4, 4), (5, 3), (5, 3), (4, 7), (5, NULL), (3, 7)) AS t(c, p)";
    view(&ctx, "bought", bought).await;
    registry_of(&ctx).put(between("shop", "bought", "customer", "product"));
    ctx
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

/// Every row of a query, its values with a space between.
async fn lines(ctx: &SessionContext, sql: &str) -> Vec<String> {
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
                .map(|c| c.as_string::<i32>().value(i))
                .collect();
            out.push(row.join(" "));
        }
    }
    out
}

/// NetworkX's projections onto the customers and the products, one edge as
/// `a b count jaccard overlap newman`, `a` before `b` in its table.
const CUSTOMERS: &[&str] = &[
    "4 3 2 0.6666666666666666 1.0 2.0",
    "2 1 2 0.6666666666666666 1.0 1.5",
    "2 3 1 0.2 0.3333333333333333 0.5",
    "2 5 1 0.3333333333333333 1.0 1.0",
    "1 3 1 0.25 0.5 0.5",
];
const PRODUCTS: &[&str] = &[
    "1 2 2 0.6666666666666666 1.0 1.5",
    "1 3 1 0.25 0.5 0.5",
    "1 4 1 0.25 0.5 0.5",
    "1 7 1 0.25 0.5 0.5",
    "2 3 1 0.3333333333333333 0.5 0.5",
    "4 7 2 1.0 1.0 1.5",
];

#[tokio::test]
async fn projections_match_networkx_where_ids_collide() {
    let ctx = session().await;
    for (calls, expected) in [
        (
            [
                "shop",
                "shop, customer, bought",
                "'shop', 'customer', 'bought', direction => 'out'",
            ],
            CUSTOMERS,
        ),
        (
            [
                "shop, direction => 'in'",
                "shop, product, bought",
                "'shop', 'product', 'bought', direction => 'in'",
            ],
            PRODUCTS,
        ),
    ] {
        for call in calls {
            for (i, metric) in ["count", "jaccard", "overlap", "newman"].iter().enumerate() {
                let want: Vec<String> = expected
                    .iter()
                    .map(|row| {
                        let f: Vec<&str> = row.split(' ').collect();
                        let weight: f64 = f[2 + i].parse().unwrap();
                        format!("{} {} {weight:?} {}", f[0], f[1], f[2])
                    })
                    .collect();
                let sql =
                    format!("SELECT * FROM bipartite_projection({call}, metric => '{metric}')");
                assert_eq!(lines(&ctx, &sql).await, want, "{sql}");
            }
        }
    }
    // The other options work as they do on any graph.
    let sql = "SELECT src, dst FROM bipartite_projection(shop, product, bought, min_shared => 2)";
    assert_eq!(lines(&ctx, sql).await, ["1 2", "4 7"]);
    // Product 1, of three customers, is a hub.
    let sql = "SELECT src, dst FROM bipartite_projection(shop, degree_cutoff => 2)";
    assert_eq!(lines(&ctx, sql).await, ["4 3", "2 1", "2 5"]);
}

#[tokio::test]
async fn the_sides_are_the_two_tables() {
    let ctx = session().await;
    // Every row of each table, those without an edge too, in its order.
    let sets = [
        "4 0", "2 0", "1 0", "3 0", "5 0", "6 0", "1 1", "2 1", "3 1", "4 1", "5 1", "7 1",
    ];
    for call in ["shop", "shop, customer, bought", "shop, product, bought"] {
        let sql = format!("SELECT * FROM bipartite_sets({call})");
        assert_eq!(lines(&ctx, &sql).await, sets, "{sql}");
    }
    // NetworkX's hopcroft_karp_matching has 5 pairs: every customer with an
    // edge. `edge` is the row of the edge table, the rows left out counted.
    let rows = lines(&ctx, "SELECT * FROM max_matching(shop)").await;
    assert_eq!(rows.len(), 5);
    let table = lines(&ctx, "SELECT c, coalesce(p, 0) FROM bought").await;
    let (mut customers, mut products) = (BTreeSet::new(), BTreeSet::new());
    for row in &rows {
        let f: Vec<&str> = row.split(' ').collect();
        assert_eq!(
            table[f[2].parse::<usize>().unwrap()],
            format!("{} {}", f[0], f[1])
        );
        assert!(customers.insert(f[0]) && products.insert(f[1]), "{rows:?}");
    }
}

/// The columns say which vertex table their ids are of.
#[tokio::test]
async fn columns_carry_their_vertex_table() {
    let ctx = session().await;
    for (sql, expected) in [
        (
            "SELECT src, dst FROM bipartite_projection(shop)",
            [("src", Some("customer")), ("dst", Some("customer"))],
        ),
        (
            "SELECT src, dst FROM bipartite_projection(shop, product, bought)",
            [("src", Some("product")), ("dst", Some("product"))],
        ),
        (
            "SELECT src, dst FROM max_matching(shop)",
            [("src", Some("customer")), ("dst", Some("product"))],
        ),
        // Ids of both.
        (
            "SELECT id, side FROM bipartite_sets(shop)",
            [("node", None), ("category", None)],
        ),
    ] {
        let frame = ctx.sql(sql).await.unwrap();
        for (field, (role, label)) in frame.schema().fields().iter().zip(expected) {
            let of = |key: &str| field.metadata().get(key).map(String::as_str);
            assert_eq!(
                (of("ursa.role"), of("ursa.graph"), of("ursa.label")),
                (Some(role), Some("shop"), label),
                "{sql}: {}",
                field.name()
            );
        }
    }
}

#[tokio::test]
async fn exclusions_name_a_node_by_its_table() {
    let ctx = session().await;
    // Edges: the first id is a customer, the second a product.
    let sql = "SELECT src, dst FROM bipartite_projection(shop, exclude_edges => \
               (SELECT * FROM (VALUES (2, 1), (2, 2)) AS t(c, p)))";
    assert_eq!(lines(&ctx, sql).await, ["4 3", "2 5", "1 3"]);
    // Only a product, and only a customer.
    let sql = "SELECT src, dst, shared FROM bipartite_projection(shop, exclude => 7)";
    assert_eq!(lines(&ctx, sql).await[0], "4 3 1");
    let sql = "SELECT count(*) FROM bipartite_sets(shop, exclude => [6, 7])";
    assert_eq!(lines(&ctx, sql).await, ["10"]);
    for ids in ["3", "[7, 3]", "(SELECT 3)"] {
        assert_eq!(
            error(
                &ctx,
                &format!("SELECT * FROM bipartite_projection(shop, exclude => {ids})")
            )
            .await,
            "bipartite_projection(exclude =>): 3 is a key of both vertex tables 'customer' and \
             'product' of graph 'shop', so it does not say which node to leave out; leave out \
             the node's edges with exclude_edges => (SELECT src, dst FROM ...), which names each \
             end by its table"
        );
    }
    let sql = "SELECT * FROM bipartite_sets(shop, exclude => 99)";
    let e = error(&ctx, sql).await;
    assert!(e.contains("99"), "{e}");
}

/// Text ids on one side and integers on the other: each output column has
/// its own table's type.
#[tokio::test]
async fn the_two_keys_may_be_of_two_types() {
    let ctx = new_session();
    view(
        &ctx,
        "ticket",
        "SELECT * FROM (VALUES ('T1'), ('1'), ('T3')) AS t(id)",
    )
    .await;
    view(&ctx, "flight", "SELECT * FROM (VALUES (2), (1)) AS t(id)").await;
    view(
        &ctx,
        "ticket_flights",
        "SELECT * FROM (VALUES ('T1', 1), ('1', 2), ('1', 1)) AS t(c, p)",
    )
    .await;
    registry_of(&ctx).put(between("air", "ticket_flights", "ticket", "flight"));
    for (sql, types, expected) in [
        (
            "SELECT src, dst FROM bipartite_projection(air)",
            [DataType::Utf8, DataType::Utf8],
            vec!["T1 1"],
        ),
        (
            "SELECT src, dst FROM bipartite_projection(air, flight, ticket_flights)",
            [DataType::Int64, DataType::Int64],
            vec!["2 1"],
        ),
        (
            "SELECT src, dst FROM max_matching(air)",
            [DataType::Utf8, DataType::Int64],
            vec!["T1 1", "1 2"],
        ),
        (
            "SELECT * FROM bipartite_sets(air)",
            [DataType::Utf8, DataType::Int64],
            vec!["T1 0", "1 0", "T3 0", "2 1", "1 1"],
        ),
    ] {
        let frame = ctx.sql(sql).await.unwrap();
        for (field, ty) in frame.schema().fields().iter().zip(types) {
            assert_eq!(field.data_type(), &ty, "{sql}");
        }
        assert_eq!(lines(&ctx, sql).await, expected, "{sql}");
    }
}

#[tokio::test]
async fn refusals_say_what_to_write() {
    let ctx = session().await;
    let mut graph = between("several", "bought", "customer", "product");
    graph
        .vertex_tables
        .push(VertexTable::new(TableReference::bare("shop"), "id"));
    for v in &mut graph.vertex_tables[..2] {
        v.labels = vec![Label::default_for("thing")];
    }
    graph.edge_tables.push(EdgeTable {
        name: "liked".into(),
        source_vertex: Some("customer".into()),
        destination_vertex: Some("customer".into()),
        ..EdgeTable::new(TableReference::bare("bought"), "c", "p")
    });
    registry_of(&ctx).put(graph);
    // A label of both tables names neither side: direction does.
    let sql = "SELECT src, dst FROM bipartite_projection(several, thing, bought, \
               direction => 'in', min_shared => 2)";
    assert_eq!(lines(&ctx, sql).await, ["1 2", "4 7"]);
    for (call, expected) in [
        (
            "bipartite_projection(shop, product, bought, direction => 'out')",
            "bipartite_projection(shop, product, bought) projects onto 'product', the \
             destination's vertex table of 'bought', which is direction => 'in'; got direction \
             => 'out'. Leave direction out, or name the other side: bipartite_projection(shop, \
             customer, bought)",
        ),
        (
            "bipartite_projection(shop, customer, bought, direction => 'in')",
            "name the other side: bipartite_projection(shop, product, bought)",
        ),
        (
            "bipartite_projection(several)",
            "graph 'several' has 2 edge tables (bought, liked); name the vertex and edge table",
        ),
        (
            "bipartite_sets(several, shop, bought)",
            "edge table 'bought' of graph 'several' connects vertex tables 'customer' and \
             'product', not 'shop'",
        ),
        (
            "max_matching(shop, clerk, bought)",
            "graph 'shop' has no vertex table 'clerk'; its vertex tables are customer, product",
        ),
        // Every other function still runs within one vertex table.
        (
            "degree(shop)",
            "edge table 'bought' of graph 'shop' goes from vertex table 'customer' to 'product'; \
             an algorithm runs on edges between one vertex table. The functions of two-mode \
             graphs (bipartite_projection, bipartite_sets, max_matching) run on this one; for any \
             other, define a graph over 'bought' without vertex tables",
        ),
    ] {
        let e = error(&ctx, &format!("SELECT * FROM {call}")).await;
        assert!(e.contains(expected), "{call}: {e}");
    }
    // A key names one row of its own table (#411).
    for (ids, expected) in [
        (
            "(1), (2), (2), (1)",
            "graph 'bad': vertex table 'twice' has 2 rows with a duplicate key (id = 1)",
        ),
        (
            "(1), (NULL)",
            "graph 'bad': vertex table 'twice' has 1 row with a NULL key",
        ),
    ] {
        ctx.sql("DROP VIEW IF EXISTS twice").await.unwrap();
        view(
            &ctx,
            "twice",
            &format!("SELECT * FROM (VALUES {ids}) AS t(id)"),
        )
        .await;
        registry_of(&ctx).put(between("bad", "bought", "customer", "twice"));
        let e = error(&ctx, "SELECT * FROM bipartite_projection(bad)").await;
        assert!(e.contains(expected), "{e}");
    }
}

/// 70,000 edges (so the index is relabelled) from Parquet files, the ids of
/// the two tables all alike, half alike or all different, as integers and as
/// strings: the rows of the same edges in a graph without vertex tables. The
/// index is stored, and a later session reads it and not the edges.
#[tokio::test]
async fn a_large_graph_gives_the_rows_of_one_without_vertex_tables() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name).display().to_string();
    let source = new_session();
    let mut cases = Vec::new();
    for (shift, strings) in [(0, false), (15_000, false), (60_000, false), (15_000, true)] {
        let id = |id: &str| match strings {
            true => format!("'n' || CAST({id} AS VARCHAR)"),
            false => id.to_string(),
        };
        let name = format!("g{shift}_{strings}");
        // Ends outside both tables' ids are dropped, wherever they fall.
        let edges = format!(
            "SELECT {} AS c, {} AS p FROM (SELECT (value * 7919 + value * value % 31) % 30011 \
             AS a, {shift} + (value * 104729 + value % 13) % 30013 AS b \
             FROM generate_series(1, 70000))",
            id("a"),
            id("b")
        );
        let tables = [
            (format!("{name}_edges"), edges),
            (
                format!("{name}_c"),
                format!(
                    "SELECT {} AS id FROM generate_series(0, 29999)",
                    id("29999 - value")
                ),
            ),
            (
                format!("{name}_p"),
                format!(
                    "SELECT {} AS id FROM generate_series(0, 29999)",
                    id(&format!("{shift} + (value * 7) % 30000"))
                ),
            ),
        ];
        for (table, sql) in &tables {
            source
                .sql(&format!(
                    "COPY ({sql}) TO '{}' STORED AS PARQUET",
                    path(&format!("{table}.parquet"))
                ))
                .await
                .unwrap()
                .collect()
                .await
                .unwrap();
        }
        cases.push(name);
    }
    let db = dir.path().join("two.ursa");
    let session = || async {
        let ctx = new_session();
        let opened = Database::open(Path::new(&db), &OpenOptions::default()).unwrap();
        database::slot(&ctx.state()).set(Arc::new(opened)).unwrap();
        for name in &cases {
            for table in ["edges", "c", "p"] {
                let file = path(&format!("{name}_{table}.parquet"));
                let sql = format!("SELECT * FROM '{file}'");
                view(&ctx, &format!("{name}_{table}"), &sql).await;
            }
            let [edges, c, p] = ["edges", "c", "p"].map(|t| format!("{name}_{t}"));
            registry_of(&ctx).put(between(name, &edges, &c, &p));
        }
        ctx
    };
    let calls = |name: &str| {
        [
            format!("bipartite_projection({name}, metric => 'newman')"),
            format!("bipartite_projection({name}, direction => 'in', metric => 'jaccard')"),
        ]
    };
    let summed = |call: &str| {
        format!(
            "SELECT count(*), sum(shared), round(sum(weight), 6), min(least(src, dst)), \
             max(greatest(src, dst)), sum(CAST(regexp_replace(least(src, dst), '[^0-9]', '', 'g') \
             AS BIGINT) * shared) FROM (SELECT replace(replace(CAST(src AS VARCHAR), 'c', ''), \
             'p', '') AS src, replace(replace(CAST(dst AS VARCHAR), 'c', ''), 'p', '') AS dst, \
             weight, shared FROM {call})"
        )
    };
    let ctx = session().await;
    let mut answers = Vec::new();
    for name in &cases {
        // The oracle: the edges both of whose ends are rows, the two sides'
        // ids made different.
        view(
            &ctx,
            &format!("{name}_plain"),
            &format!(
                "SELECT 'c' || CAST(c AS VARCHAR) AS c, 'p' || CAST(p AS VARCHAR) AS p \
                 FROM {name}_edges WHERE c IN (SELECT id FROM {name}_c) \
                 AND p IN (SELECT id FROM {name}_p)"
            ),
        )
        .await;
        let plain = format!("{name}_apart");
        registry_of(&ctx).put(PropertyGraph {
            name: plain.clone(),
            vertex_tables: vec![],
            edge_tables: vec![EdgeTable::new(
                TableReference::bare(format!("{name}_plain")),
                "c",
                "p",
            )],
            spellings: Default::default(),
        });
        for (call, plain) in calls(name).iter().zip(calls(&plain)) {
            let got = lines(&ctx, &summed(call)).await;
            assert_eq!(got, lines(&ctx, &summed(&plain)).await, "{call}");
            answers.push(got);
        }
        let matched = |g: &str| format!("SELECT count(*) FROM max_matching({g})");
        assert_eq!(
            lines(&ctx, &matched(name)).await,
            lines(&ctx, &matched(&plain)).await
        );
        let sets = format!(
            "SELECT side, count(*) FROM bipartite_sets({name}) GROUP BY side ORDER BY side"
        );
        assert_eq!(lines(&ctx, &sets).await, ["0 30000", "1 30000"]);
    }
    drop(ctx);
    let ctx = session().await;
    let mut again = Vec::new();
    for name in &cases {
        for call in calls(name) {
            again.push(lines(&ctx, &summed(&call)).await);
        }
    }
    assert_eq!(answers, again);
    assert_eq!((index_builds(&ctx), index_loads(&ctx)), (0, 4));
}
