//! `coloring` and `independent_set` in SQL (URSA-200), against NetworkX.
//!
//! Expected colours are literals from NetworkX 3.7's `nx.greedy_color(U,
//! strategy=s)`, over the `nx.Graph` of the rows without self-loops, its nodes
//! added in the node table's order: `largest_first`, and
//! `saturation_largest_first` for `'dsatur'`, which break ties as Ursa does.
//! NetworkX's `smallest_last` pops nodes of equal degree off a Python set, so
//! only its number of colours is compared. No NetworkX function takes the
//! nodes fewest neighbours first: the expected independent sets are that rule
//! in four lines of Python over `sorted(U, key=U.degree)`. What makes a
//! colouring or a maximal independent set is checked in SQL on every graph.

use std::path::Path;

use datafusion::arrow::util::display::{ArrayFormatter, FormatOptions};
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{create_graph, EdgeTable, GraphDef, VertexTable};
use ursa_engine::{new_session, user_message};

const STRATEGIES: [&str; 3] = ["largest_first", "smallest_last", "dsatur"];

/// The graphs, each its edges in `<name>_rows`, and its nodes in
/// `<name>_nodes` but for `random`, which has none.
const GRAPHS: [&str; 6] = ["karate", "crown", "complete", "cycle", "mess", "random"];

async fn define(ctx: &SessionContext, graph: &str, rows: &str, nodes: Option<&str>) {
    let edges = format!("{graph}_rows");
    ctx.sql(&format!("CREATE VIEW {edges} AS {rows}"))
        .await
        .unwrap();
    let vertices = format!("{graph}_nodes");
    if let Some(sql) = nodes {
        ctx.sql(&format!("CREATE VIEW {vertices} AS {sql}"))
            .await
            .unwrap();
    }
    let def = GraphDef {
        name: graph.into(),
        edges: EdgeTable::new(TableReference::bare(edges), "src", "dst"),
        vertices: nodes.map(|_| VertexTable::new(TableReference::bare(vertices), "id")),
    };
    create_graph(ctx, def, false, false).await.unwrap();
}

/// - `karate`: 34 nodes, each friendship one row.
/// - `crown`: bipartite, 2i and 2j + 1 joined when i <> j, for i, j < 6.
/// - `complete`: 7 nodes, all joined; `cycle`: 9 nodes in a ring.
/// - `mess`: a -> b twice and b -> a; self-loops on c and on i, which has no
///   other edge; d -> e and the rows after it are month 2.
/// - `random`: 4000 nodes, 30000 edges, no node table.
async fn session() -> SessionContext {
    let ctx = new_session();
    let file = |name: &str| {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../datasets")
            .join(name);
        path.display().to_string()
    };
    let n = |n: usize| {
        format!(
            "SELECT value AS id FROM generate_series(0, {}) ORDER BY id",
            n - 1
        )
    };
    define(
        &ctx,
        "karate",
        &format!("SELECT src, dst FROM '{}'", file("karate_edges.csv")),
        Some(&format!("SELECT id FROM '{}'", file("karate_nodes.csv"))),
    )
    .await;
    define(
        &ctx,
        "crown",
        "SELECT 2 * a.value AS src, 2 * b.value + 1 AS dst FROM generate_series(0, 5) a \
         CROSS JOIN generate_series(0, 5) b WHERE a.value <> b.value",
        Some(&n(12)),
    )
    .await;
    define(
        &ctx,
        "complete",
        "SELECT a.value AS src, b.value AS dst FROM generate_series(0, 6) a \
         CROSS JOIN generate_series(0, 6) b WHERE a.value > b.value",
        Some(&n(7)),
    )
    .await;
    define(
        &ctx,
        "cycle",
        "SELECT value AS src, (value + 1) % 9 AS dst FROM generate_series(0, 8)",
        Some(&n(9)),
    )
    .await;
    define(
        &ctx,
        "mess",
        "SELECT * FROM (VALUES ('a', 'b', 1), ('b', 'a', 1), ('a', 'b', 1), ('b', 'c', 1), \
         ('c', 'a', 1), ('c', 'c', 1), ('d', 'c', 1), ('d', 'e', 2), ('e', 'f', 2), \
         ('f', 'g', 2), ('g', 'd', 2), ('h', 'a', 2), ('b', 'h', 2), ('d', 'b', 2), \
         ('i', 'i', 2)) AS t(src, dst, month)",
        Some(
            "SELECT * FROM (VALUES ('a'), ('b'), ('c'), ('d'), ('e'), ('f'), ('g'), ('h'), \
             ('i')) AS t(id)",
        ),
    )
    .await;
    define(
        &ctx,
        "random",
        "SELECT src, dst FROM erdos_renyi(n => 4000, m => 30000, seed => 7)",
        None,
    )
    .await;
    ctx
}

/// The rows `sql` returns, each its values as text with a space between.
async fn rows(ctx: &SessionContext, sql: &str) -> Vec<String> {
    let batches = match ctx.sql(sql).await {
        Ok(frame) => frame.collect().await,
        Err(e) => Err(e),
    }
    .unwrap_or_else(|e| panic!("{sql}: {}", user_message(&e)));
    let mut out = Vec::new();
    for b in batches {
        let options = FormatOptions::default().with_null("NULL");
        let columns: Vec<_> = b
            .columns()
            .iter()
            .map(|c| ArrayFormatter::try_new(c, &options).unwrap())
            .collect();
        for i in 0..b.num_rows() {
            let row: Vec<String> = columns.iter().map(|c| c.value(i).to_string()).collect();
            out.push(row.join(" "));
        }
    }
    out
}

async fn error(ctx: &SessionContext, sql: &str) -> String {
    let e = match ctx.sql(sql).await {
        Ok(frame) => frame.collect().await.expect_err(sql),
        Err(e) => e,
    };
    user_message(&e)
}

/// The colors by id, spaces between, of `coloring(args)`.
async fn colors(ctx: &SessionContext, args: &str) -> String {
    let sql = format!("SELECT color FROM coloring({args}) ORDER BY id");
    rows(ctx, &sql).await.join(" ")
}

/// The ids in the set, spaces between, of `independent_set(args)`.
async fn members(ctx: &SessionContext, args: &str) -> String {
    let sql = format!("SELECT id FROM independent_set({args}) WHERE independent_set ORDER BY id");
    rows(ctx, &sql).await.join(" ")
}

#[tokio::test]
async fn no_edge_joins_two_nodes_of_one_color() {
    let ctx = session().await;
    for graph in GRAPHS {
        for strategy in STRATEGIES {
            let sql = format!(
                "WITH c AS (SELECT * FROM coloring({graph}, strategy => '{strategy}')) \
                 SELECT count(*), count(*) FILTER (WHERE a.color = b.color) \
                 FROM {graph}_rows e JOIN c a ON a.id = e.src JOIN c b ON b.id = e.dst \
                 WHERE e.src <> e.dst"
            );
            let edges = format!("SELECT count(*), 0 FROM {graph}_rows WHERE src <> dst");
            assert_eq!(
                rows(&ctx, &sql).await,
                rows(&ctx, &edges).await,
                "{graph} {strategy}"
            );
            // Numbered from 0 without gaps.
            let gaps = format!(
                "SELECT min(color), max(color) + 1 - count(DISTINCT color) \
                 FROM coloring({graph}, strategy => '{strategy}')"
            );
            assert_eq!(rows(&ctx, &gaps).await, ["0 0"], "{graph} {strategy}");
        }
    }
}

#[tokio::test]
async fn independent_sets_are_independent_and_maximal() {
    let ctx = session().await;
    for graph in GRAPHS {
        for seed in ["NULL", "0", "1", "42"] {
            let call = format!("independent_set({graph}, seed => {seed})");
            // Per node, whether it is in the set and whether a neighbour is.
            let sql = format!(
                "WITH s AS (SELECT * FROM {call}), \
                 ends AS (SELECT src AS id, dst AS other FROM {graph}_rows WHERE src <> dst \
                          UNION ALL SELECT dst, src FROM {graph}_rows WHERE src <> dst), \
                 near AS (SELECT ends.id, bool_or(s.independent_set) AS chosen \
                          FROM ends JOIN s ON s.id = ends.other GROUP BY ends.id) \
                 SELECT count(*) FILTER (WHERE s.independent_set AND n.chosen) AS joined, \
                        count(*) FILTER (WHERE NOT s.independent_set \
                                         AND NOT coalesce(n.chosen, false)) AS missing \
                 FROM s LEFT JOIN near n ON n.id = s.id"
            );
            assert_eq!(rows(&ctx, &sql).await, ["0 0"], "{call}");
            // The complement covers every edge.
            let cover = format!(
                "WITH cover AS (SELECT id FROM {call} WHERE NOT independent_set) \
                 SELECT count(*) FROM {graph}_rows WHERE src <> dst \
                 AND src NOT IN (SELECT id FROM cover) AND dst NOT IN (SELECT id FROM cover)"
            );
            assert_eq!(rows(&ctx, &cover).await, ["0"], "{call}");
        }
    }
}

#[tokio::test]
async fn colors_are_networkxs() {
    let ctx = session().await;
    for (graph, largest_first, dsatur) in [
        (
            "karate",
            "0 1 2 3 1 1 2 4 3 1 2 1 1 4 2 2 0 2 2 2 2 2 2 2 0 1 1 1 1 3 2 2 1 0",
            "1 2 0 3 0 0 2 4 2 1 2 0 0 4 2 2 1 0 2 3 2 0 2 2 0 1 1 1 1 3 3 2 1 0",
        ),
        (
            "crown",
            "0 0 1 1 2 2 3 3 4 4 5 5",
            "0 1 0 1 0 1 0 1 0 1 0 1",
        ),
        ("complete", "0 1 2 3 4 5 6", "0 1 2 3 4 5 6"),
        ("cycle", "0 1 0 1 0 1 0 1 2", "0 1 0 1 0 1 0 1 2"),
        ("mess", "1 0 2 1 0 1 0 2 0", "1 0 2 1 0 1 0 2 0"),
    ] {
        assert_eq!(colors(&ctx, graph).await, largest_first, "{graph}");
        for (strategy, want) in [("largest_first", largest_first), ("dsatur", dsatur)] {
            let args = format!("{graph}, strategy => '{strategy}'");
            assert_eq!(colors(&ctx, &args).await, want, "{args}");
        }
    }
    // smallest_last: NetworkX's number of colors, and at most the largest
    // core number + 1.
    for (graph, networkx) in [
        ("karate", 5),
        ("crown", 2),
        ("complete", 7),
        ("cycle", 3),
        ("mess", 3),
    ] {
        let sql = format!(
            "SELECT max(color) + 1 <= {networkx}, \
             max(color) <= (SELECT max(core_number) FROM core_number({graph})) \
             FROM coloring({graph}, strategy => 'smallest_last')"
        );
        assert_eq!(rows(&ctx, &sql).await, ["true true"], "{graph}");
    }
}

#[tokio::test]
async fn independent_sets_take_fewest_neighbours_first() {
    let ctx = session().await;
    for (graph, want) in [
        // 20 is the most any independent set of the club has.
        (
            "karate",
            "4 7 9 11 12 13 14 15 16 17 18 19 20 21 22 23 24 26 28 30",
        ),
        // Maximal, but far from the largest, one side's 6.
        ("crown", "0 1"),
        ("complete", "0"),
        ("cycle", "0 2 4 6"),
        ("mess", "c e g h i"),
    ] {
        assert_eq!(members(&ctx, graph).await, want, "{graph}");
    }
    // A seed gives one of the others.
    let one = members(&ctx, "random, seed => 1").await;
    assert_eq!(one, members(&ctx, "random, seed => 1").await);
    assert_ne!(one, members(&ctx, "random, seed => 2").await);
    assert_ne!(one, members(&ctx, "random").await);
    // The columns, and a boolean that is never NULL.
    assert_eq!(
        rows(
            &ctx,
            "SELECT arrow_typeof(id), arrow_typeof(independent_set), arrow_typeof(color) \
             FROM independent_set(karate) JOIN coloring(karate) USING (id) LIMIT 1"
        )
        .await,
        ["Int64 Boolean UInt32"]
    );
}

/// The same on 1 thread and 4: the graph built and the query run in each.
#[test]
fn the_thread_count_does_not_matter() {
    let on = |threads: usize| {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads);
        pool.build().unwrap().install(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async {
                let ctx = session().await;
                let mut found = Vec::new();
                for graph in ["karate", "random"] {
                    for strategy in STRATEGIES {
                        let args = format!("{graph}, strategy => '{strategy}'");
                        found.push(colors(&ctx, &args).await);
                    }
                    found.push(members(&ctx, graph).await);
                    found.push(members(&ctx, &format!("{graph}, seed => 3")).await);
                }
                found
            })
        })
    };
    assert_eq!(on(1), on(4));
}

/// `exclude`, `exclude_edges` and `partition` give what a graph of the rows
/// left gives, and `algorithms` what the calls give alone.
#[tokio::test]
async fn as_other_per_node_functions() {
    let ctx = session().await;
    define(
        &ctx,
        "without_b",
        "SELECT * FROM mess_rows WHERE src <> 'b' AND dst <> 'b'",
        Some("SELECT * FROM mess_nodes WHERE id <> 'b'"),
    )
    .await;
    define(
        &ctx,
        "first_month",
        "SELECT * FROM mess_rows WHERE month = 1",
        Some("SELECT * FROM mess_nodes"),
    )
    .await;
    for month in [1, 2] {
        define(
            &ctx,
            &format!("month_{month}"),
            &format!("SELECT * FROM mess_rows WHERE month = {month}"),
            None,
        )
        .await;
    }
    let mut calls = vec![("independent_set", "*", String::new())];
    calls.extend(STRATEGIES.map(|s| ("coloring", "*", format!(", strategy => '{s}'"))));
    for (function, columns, args) in calls {
        let select = |args: &str| format!("SELECT {columns} FROM {function}({args}) ORDER BY id");
        for (what, graph) in [
            ("exclude => 'b'", "without_b"),
            (
                "exclude_edges => (SELECT src, dst FROM mess_rows WHERE month = 2)",
                "first_month",
            ),
        ] {
            assert_eq!(
                rows(&ctx, &select(&format!("mess, {what}{args}"))).await,
                rows(&ctx, &select(&format!("{graph}{args}"))).await,
                "{function}(mess, {what}{args})"
            );
        }
        let by_month =
            format!("SELECT * FROM {function}(mess, partition => month{args}) ORDER BY month, id");
        let mut want = Vec::new();
        for month in [1, 2] {
            let sql = select(&format!("month_{month}{args}"));
            let found = rows(&ctx, &sql).await;
            want.extend(found.into_iter().map(|row| format!("{month} {row}")));
        }
        assert_eq!(rows(&ctx, &by_month).await, want, "{by_month}");
    }
    assert_eq!(
        rows(
            &ctx,
            "SELECT count(*) FROM algorithms(karate, coloring(), \
             d => coloring(strategy => 'dsatur'), independent_set(), degree()) x \
             JOIN coloring(karate) c ON c.id = x.id \
             JOIN coloring(karate, strategy => 'dsatur') d ON d.id = x.id \
             JOIN independent_set(karate) s ON s.id = x.id \
             WHERE x.color = c.color AND x.d = d.color \
             AND x.independent_set = s.independent_set"
        )
        .await,
        ["34"]
    );
}

#[tokio::test]
async fn listed_and_with_plain_errors() {
    let ctx = session().await;
    assert_eq!(
        rows(
            &ctx,
            "SELECT name FROM ursa_functions() WHERE networkx LIKE '%greedy_color%' \
             OR networkx LIKE '%maximal_independent_set%' ORDER BY name"
        )
        .await,
        ["coloring", "independent_set"]
    );
    for (sql, want) in [
        (
            "SELECT * FROM colouring(karate)",
            "did you mean 'coloring'?",
        ),
        (
            "SELECT * FROM coloring(karate, method => 'dsatur')",
            "did you mean 'strategy'?",
        ),
        (
            "SELECT * FROM coloring(karate, strategy => 'saturation_largest_first')",
            "use one of 'largest_first', 'smallest_last', 'dsatur'",
        ),
    ] {
        let got = error(&ctx, sql).await;
        assert!(got.contains(want), "{sql}: {got}");
    }
}
