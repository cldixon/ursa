//! `edge_support`, `truss_number` and `maximal_cliques` in SQL (URSA-187),
//! against NetworkX.
//!
//! Expected values are literals from NetworkX 3.7 over `U`, the `nx.Graph` of
//! the edge rows without self-loops: `len(set(U[u]) & set(U[v]))` for the
//! support, the largest `k` whose `nx.k_truss(U, k)` holds the edge for the
//! truss number, and `nx.find_cliques(U)`, each clique and then the list
//! sorted. python-igraph 1.0.0's `maximal_cliques(min=3)` finds as many (it
//! has no truss numbers). A row's `edge` is the first row joining its two
//! nodes.

use std::path::Path;

use datafusion::arrow::util::display::{ArrayFormatter, FormatOptions};
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{create_graph, EdgeTable, GraphDef, VertexTable};
use ursa_engine::{new_session, user_message};

/// - `karate`: 34 nodes, each friendship one row.
/// - `team`: a-b three times, one of them reversed and first; c-d both ways;
///   self-loops on c and f; i with no edge.
async fn session() -> SessionContext {
    let ctx = new_session();
    let file = |name: &str| {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../datasets")
            .join(name);
        path.display().to_string()
    };
    for (view, sql) in [
        (
            "ties",
            format!("SELECT src, dst FROM '{}'", file("karate_edges.csv")),
        ),
        (
            "members",
            format!("SELECT id FROM '{}'", file("karate_nodes.csv")),
        ),
        (
            "calls",
            "SELECT * FROM (VALUES ('b', 'a', 1), ('a', 'b', 1), ('a', 'b', 1), ('a', 'c', 1), \
             ('b', 'c', 1), ('c', 'c', 1), ('d', 'a', 1), ('d', 'b', 1), ('c', 'd', 1), \
             ('d', 'c', 2), ('d', 'e', 2), ('e', 'c', 2), ('f', 'e', 2), ('f', 'g', 2), \
             ('g', 'h', 2), ('h', 'f', 2), ('f', 'f', 2)) AS t(src, dst, month)"
                .to_string(),
        ),
        (
            "people",
            "SELECT * FROM (VALUES ('a'), ('b'), ('c'), ('d'), ('e'), ('f'), ('g'), ('h'), \
             ('i')) AS t(id)"
                .to_string(),
        ),
    ] {
        ctx.sql(&format!("CREATE VIEW {view} AS {sql}"))
            .await
            .unwrap();
    }
    for (graph, edges, vertices) in [("karate", "ties", "members"), ("team", "calls", "people")] {
        let def = GraphDef {
            name: graph.into(),
            edges: EdgeTable::new(TableReference::bare(edges), "src", "dst"),
            vertices: Some(VertexTable::new(TableReference::bare(vertices), "id")),
        };
        create_graph(&ctx, def, false, false).await.unwrap();
    }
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

/// Each clique `call` returns as its members, checking `clique` counts up from
/// 0 and `size` is right.
async fn cliques(ctx: &SessionContext, call: &str) -> Vec<String> {
    let sql = format!("SELECT * FROM {call}");
    let mut out: Vec<(usize, Vec<String>)> = Vec::new();
    for row in rows(ctx, &sql).await {
        let [clique, size, id] = row.split(' ').collect::<Vec<_>>()[..] else {
            panic!("{row}")
        };
        if clique.parse::<usize>().unwrap() == out.len() {
            out.push((size.parse().unwrap(), Vec::new()));
        }
        assert_eq!(clique.parse::<usize>().unwrap(), out.len() - 1, "{row}");
        out.last_mut().unwrap().1.push(id.to_string());
    }
    out.into_iter()
        .map(|(size, members)| {
            assert_eq!(size, members.len(), "{members:?}");
            members.join(" ")
        })
        .collect()
}

#[tokio::test]
async fn karate_support_and_trusses_are_networkxs() {
    let ctx = session().await;
    const SUPPORT: [u32; 78] = [
        7, 5, 5, 2, 2, 2, 3, 1, 2, 0, 1, 3, 1, 1, 1, 0, 4, 4, 3, 3, 1, 1, 1, 0, 4, 3, 2, 0, 3, 0,
        0, 1, 3, 1, 3, 1, 1, 2, 1, 1, 1, 2, 3, 2, 0, 0, 1, 1, 1, 1, 1, 1, 0, 1, 1, 1, 1, 0, 1, 2,
        2, 3, 1, 0, 1, 1, 1, 1, 1, 1, 1, 2, 3, 2, 2, 1, 2, 10,
    ];
    const TRUSS: [u32; 78] = [
        5, 5, 5, 3, 3, 3, 5, 3, 3, 2, 3, 5, 3, 3, 3, 2, 5, 5, 5, 5, 3, 3, 3, 2, 5, 5, 3, 2, 5, 2,
        2, 3, 5, 3, 5, 3, 3, 3, 3, 3, 3, 4, 4, 4, 2, 2, 3, 3, 3, 3, 3, 3, 2, 3, 3, 3, 3, 2, 3, 4,
        4, 4, 3, 2, 3, 3, 3, 3, 3, 3, 3, 4, 4, 4, 4, 3, 3, 4,
    ];
    // Every friendship is one row, so the rows are the edge table's.
    let ties = rows(&ctx, "SELECT src, dst FROM ties").await;
    for (function, column, values) in [
        ("edge_support", "support", SUPPORT),
        ("truss_number", "truss_number", TRUSS),
    ] {
        let sql = format!("SELECT src, dst, edge, {column} FROM {function}(karate)");
        let want: Vec<String> = ties
            .iter()
            .zip(values)
            .enumerate()
            .map(|(e, (ends, x))| format!("{ends} {e} {x}"))
            .collect();
        assert_eq!(rows(&ctx, &sql).await, want, "{function}");
    }
    // An edge's support adds up to three times the triangles.
    assert_eq!(
        rows(
            &ctx,
            "SELECT (SELECT sum(support) FROM edge_support(karate)) = \
             (SELECT sum(triangle_count) FROM triangle_count(karate))"
        )
        .await,
        ["true"]
    );
}

#[tokio::test]
async fn an_edge_is_a_pair_named_by_its_first_row() {
    let ctx = session().await;
    assert_eq!(
        rows(
            &ctx,
            "SELECT s.src, s.dst, s.edge, support, truss_number \
             FROM edge_support(team) s JOIN truss_number(team) t USING (edge) ORDER BY edge"
        )
        .await,
        [
            "b a 0 2 4",
            "a c 3 2 4",
            "b c 4 2 4",
            "d a 6 2 4",
            "d b 7 2 4",
            "c d 8 3 4",
            "d e 10 1 3",
            "e c 11 1 3",
            "f e 12 0 2",
            "f g 13 1 3",
            "g h 14 1 3",
            "h f 15 1 3",
        ]
    );
}

#[tokio::test]
async fn cliques_are_networkxs() {
    let ctx = session().await;
    assert_eq!(
        cliques(&ctx, "maximal_cliques(karate)").await,
        [
            "0 1 2 3 7",
            "0 1 2 3 13",
            "0 1 17",
            "0 1 19",
            "0 1 21",
            "0 2 8",
            "0 3 12",
            "0 4 6",
            "0 4 10",
            "0 5 6",
            "0 5 10",
            "2 8 32",
            "5 6 16",
            "8 30 32 33",
            "14 32 33",
            "15 32 33",
            "18 32 33",
            "20 32 33",
            "22 32 33",
            "23 27 33",
            "23 29 32 33",
            "24 25 31",
            "26 29 33",
            "28 31 33",
            "31 32 33",
        ]
    );
    // By size: [(2, 11), (3, 21), (4, 2), (5, 2)].
    assert_eq!(
        rows(
            &ctx,
            "SELECT size, count(DISTINCT clique) FROM maximal_cliques(karate, min_size => 1) \
             GROUP BY size ORDER BY size"
        )
        .await,
        ["2 11", "3 21", "4 2", "5 2"]
    );
    for (min_size, want) in [
        (1, &["a b c d", "c d e", "e f", "f g h", "i"][..]),
        (2, &["a b c d", "c d e", "e f", "f g h"]),
        (3, &["a b c d", "c d e", "f g h"]),
        (4, &["a b c d"]),
        (5, &[]),
    ] {
        let call = format!("maximal_cliques(team, min_size => {min_size})");
        assert_eq!(cliques(&ctx, &call).await, want, "{call}");
    }
}

#[tokio::test]
async fn excluded_nodes_and_edges_are_not_there() {
    let ctx = session().await;
    assert_eq!(
        rows(
            &ctx,
            "SELECT s.src, s.dst, s.edge, support, truss_number \
             FROM edge_support(team, exclude => 'b') s \
             JOIN truss_number(team, exclude => ['b']) t USING (edge) ORDER BY edge"
        )
        .await,
        [
            "a c 3 1 3",
            "d a 6 1 3",
            "c d 8 2 3",
            "d e 10 1 3",
            "e c 11 1 3",
            "f e 12 0 2",
            "f g 13 1 3",
            "g h 14 1 3",
            "h f 15 1 3",
        ]
    );
    // An excluded node is no clique of its own; i is.
    assert_eq!(
        cliques(
            &ctx,
            "maximal_cliques(team, min_size => 1, exclude => ['b'])"
        )
        .await,
        ["a c d", "c d e", "e f", "f g h", "i"]
    );
    // Both rows between c and d go, one each way.
    let closed = "exclude_edges => (SELECT src, dst FROM calls WHERE src IN ('c', 'd') AND dst \
                  IN ('c', 'd'))";
    assert_eq!(
        cliques(&ctx, &format!("maximal_cliques(team, {closed})")).await,
        ["a b c", "a b d", "f g h"]
    );
    // With only c -> d gone, d -> c still joins them, and names the edge.
    assert_eq!(
        rows(
            &ctx,
            "SELECT * FROM edge_support(team, exclude_edges => (SELECT 'c', 'd')) \
             WHERE edge BETWEEN 7 AND 10"
        )
        .await,
        ["d b 7 2", "d c 9 3", "d e 10 1"]
    );
    // Karate without node 0.
    assert_eq!(
        rows(
            &ctx,
            "SELECT truss_number, count(*) FROM truss_number(karate, exclude => 0) \
             GROUP BY truss_number ORDER BY truss_number"
        )
        .await,
        ["2 16", "3 26", "4 20"]
    );
    assert_eq!(
        rows(
            &ctx,
            "SELECT (SELECT sum(support) FROM edge_support(karate, exclude => 0)), \
             count(DISTINCT clique), max(size) FROM maximal_cliques(karate, exclude => 0)"
        )
        .await,
        ["81 16 4"]
    );
}

#[tokio::test]
async fn one_run_per_month() {
    let ctx = session().await;
    // Month 1 is a, b, c and d, all joined; in month 2 c, d and e are.
    assert_eq!(
        rows(
            &ctx,
            "SELECT month, min(truss_number), max(truss_number), count(*) \
             FROM truss_number(team, partition => month) GROUP BY month ORDER BY month"
        )
        .await,
        ["1 4 4 6", "2 2 3 7"]
    );
}

#[tokio::test]
async fn a_cap_reached_is_an_error() {
    let ctx = session().await;
    assert_eq!(
        cliques(&ctx, "maximal_cliques(karate, max_cliques => 25)")
            .await
            .len(),
        25
    );
    assert_eq!(
        error(
            &ctx,
            "SELECT * FROM maximal_cliques(karate, max_cliques => 24)"
        )
        .await,
        "maximal_cliques() found more than 24 cliques of 3 nodes or more, its limit \
         (max_cliques => 24); pass a larger min_size for fewer, such as min_size => 4, or a \
         larger max_cliques for them all"
    );
    for (args, want) in [
        (
            "min_size => 0",
            "maximal_cliques(min_size =>) must be at least 1; got 0",
        ),
        (
            "max_cliques => 0",
            "maximal_cliques(max_cliques =>) must be at least 1; got 0",
        ),
        ("min => 4", "did you mean 'min_size'?"),
        (
            "direction => 'both'",
            "maximal_cliques() has no parameter 'direction'",
        ),
    ] {
        let sql = format!("SELECT * FROM maximal_cliques(karate, {args})");
        let e = error(&ctx, &sql).await;
        assert!(e.contains(want), "{args}: {e}");
    }
}

#[tokio::test]
async fn are_listed_with_their_networkx_equivalents() {
    let ctx = session().await;
    assert_eq!(
        rows(
            &ctx,
            "SELECT name, family, networkx FROM ursa_functions() \
             WHERE name IN ('edge_support', 'truss_number', 'maximal_cliques')"
        )
        .await,
        [
            "edge_support algorithm len(set(U[u]) & set(U[v])) for each edge (u, v), with \
             self-loops removed",
            "truss_number algorithm the largest k with the edge in nx.k_truss(U, k), self-loops \
             removed",
            "maximal_cliques traversal nx.find_cliques(U) (igraph: \
             U.maximal_cliques(min=min_size))",
        ]
    );
}
