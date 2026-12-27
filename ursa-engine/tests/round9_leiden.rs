//! `leiden`, `modularity` and `community_stats` in SQL (URSA-182), against
//! NetworkX and igraph.
//!
//! Expected scores are literals from NetworkX 3.7 over `M = nx.MultiGraph()`
//! with `M.add_weighted_edges_from(rows)`, on the same communities (for an
//! algorithm's, the labels Ursa gives for the seed):
//! `nx.community.modularity(M, communities, weight=, resolution=)`,
//! `M.subgraph(c).size(weight=)`, `nx.cut_size(M, c, weight=)` and
//! `nx.conductance(M, c, weight=)`. The best partitions known are
//! python-igraph 1.0.0's `community_leiden` (`objective_function` 'modularity'
//! and 'CPM', `n_iterations=10`, best of 20 runs).

use std::collections::HashMap;
use std::path::Path;

use datafusion::arrow::array::AsArray;
use datafusion::arrow::compute::cast;
use datafusion::arrow::datatypes::{DataType, Float64Type, Int64Type};
use datafusion::arrow::record_batch::RecordBatch;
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

/// - `karate`, weighted `1 + src * dst % 4`, and `lesmis`;
/// - `planted`: 4,000 edges over 1,000 nodes, three in four inside a group of
///   25, with parallel rows and 120 self-loops;
/// - `tree`: 14 nodes on which Louvain (seed 7) leaves 4-8 and 9-10 in one
///   community, though only nodes of another join them;
/// - `towns`: two pieces, rows both ways (C-D), parallel rows (X-Y) and a
///   self-loop (D), and Q, on no road, from the vertex table.
async fn session() -> SessionContext {
    let ctx = new_session();
    let file = |graph: &str| {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../datasets")
            .join(format!("{graph}_edges.csv"));
        path.display().to_string()
    };
    let karate = format!(
        "SELECT src, dst, 1 + (src * dst) % 4 AS weight FROM '{}'",
        file("karate")
    );
    define(&ctx, "karate", &karate, None).await;
    let lesmis = format!("SELECT * FROM '{}'", file("lesmis"));
    define(&ctx, "lesmis", &lesmis, None).await;
    define(
        &ctx,
        "planted",
        "SELECT src, dst, 1 + (src * 7 + dst * 13) % 5 AS weight FROM (SELECT (i * 7919) % 1000 \
         AS src, CASE WHEN i % 4 = 0 THEN (i * 104729 + 17) % 1000 ELSE ((i * 7919) % 1000) / 25 \
         * 25 + (i * 31 + i / 1000 * 11) % 25 END AS dst FROM generate_series(0, 3999) AS t(i))",
        None,
    )
    .await;
    define(
        &ctx,
        "tree",
        "SELECT * FROM (VALUES (0, 1, 3), (0, 2, 2), (2, 3, 4), (3, 4, 2), (0, 5, 4), (3, 6, 4), \
         (1, 7, 2), (4, 8, 2), (2, 9, 1), (9, 10, 1), (3, 11, 1), (6, 12, 4), (11, 13, 2)) \
         AS t(src, dst, weight)",
        None,
    )
    .await;
    ctx.sql(
        "CREATE VIEW places AS SELECT * FROM (VALUES ('A', 'south'), ('B', 'south'), \
         ('C', 'south'), ('D', 'north'), ('E', 'north'), ('X', 'isle'), ('Y', 'isle'), \
         ('Z', 'isle'), ('Q', NULL)) AS t(id, region)",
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

async fn batches(ctx: &SessionContext, sql: &str) -> Vec<RecordBatch> {
    let frame = ctx.sql(sql).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
    frame
        .collect()
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
}

async fn table(ctx: &SessionContext, sql: &str) -> String {
    let rows = batches(ctx, sql).await;
    pretty_format_batches(&rows).unwrap().to_string()
}

/// The numbers of the one row `sql` returns.
async fn numbers(ctx: &SessionContext, sql: &str) -> Vec<f64> {
    let rows = batches(ctx, sql).await;
    assert_eq!(rows.iter().map(RecordBatch::num_rows).sum::<usize>(), 1);
    let row = rows.iter().find(|b| b.num_rows() == 1).unwrap();
    row.columns()
        .iter()
        .map(|c| {
            assert!(c.is_valid(0), "{sql}: a NULL");
            cast(c, &DataType::Float64)
                .unwrap()
                .as_primitive::<Float64Type>()
                .value(0)
        })
        .collect()
}

/// Pairs of integers, the two columns `sql` returns.
async fn pairs(ctx: &SessionContext, sql: &str) -> Vec<(i64, i64)> {
    let mut out = Vec::new();
    for b in batches(ctx, sql).await {
        let ints = |c: usize| {
            let column = cast(b.column(c), &DataType::Int64).unwrap();
            column.as_primitive::<Int64Type>().values().to_vec()
        };
        out.extend(ints(0).into_iter().zip(ints(1)));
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

/// How many of the communities `labels` gives are in more than one piece.
fn disconnected(edges: &[(i64, i64)], labels: &[(i64, i64)]) -> usize {
    let label: HashMap<i64, i64> = labels.iter().copied().collect();
    let mut root: HashMap<i64, i64> = label.keys().map(|&v| (v, v)).collect();
    let mut changed = true;
    while changed {
        changed = false;
        for (a, b) in edges.iter().filter(|(a, b)| label[a] == label[b]) {
            let least = root[a].min(root[b]);
            changed |= root.insert(*a, least) != Some(least);
            changed |= root.insert(*b, least) != Some(least);
        }
    }
    let mut pieces: HashMap<i64, usize> = HashMap::new();
    for (v, _) in root.iter().filter(|(v, r)| v == r) {
        *pieces.entry(label[v]).or_default() += 1;
    }
    pieces.values().filter(|&&p| p > 1).count()
}

#[tokio::test]
async fn modularity_is_networkxs_on_every_algorithms_communities() {
    let ctx = session().await;
    let weighted = "weight => weight, ";
    // Graph, weight, resolution, then the modularity of louvain's, leiden's
    // and label_propagation's communities.
    let cases = [
        (
            "karate",
            "",
            1.0,
            [0.4155982905982906, 0.41978961209730437, 0.0],
        ),
        (
            "karate",
            "",
            1.5,
            [0.253698224852071, 0.2654092702169625, -0.5],
        ),
        (
            "karate",
            weighted,
            1.5,
            [0.26348251385041555, 0.26655557479224373, -0.5],
        ),
        (
            "lesmis",
            "",
            0.6,
            [0.6516848533697067, 0.6516848533697067, 0.6214442928885857],
        ),
        (
            "lesmis",
            weighted,
            1.0,
            [0.5654156751933372, 0.566687983343248, 0.4998877156454491],
        ),
        (
            "lesmis",
            weighted,
            1.5,
            [0.4452163890541344, 0.44600535395597857, 0.3065388905413444],
        ),
        (
            "planted",
            "",
            1.0,
            [0.80596928125, 0.8093488125, 0.7052914375],
        ),
        (
            "planted",
            weighted,
            1.5,
            [0.7811903842975206, 0.7898745619834711, 0.6723164628099174],
        ),
    ];
    for (graph, weight, resolution, expected) in cases {
        for (f, expected) in ["louvain", "leiden", "label_propagation"]
            .iter()
            .zip(expected)
        {
            let given = match *f {
                "label_propagation" => String::new(),
                _ => format!("{weight}resolution => {resolution}, "),
            };
            let sql = format!(
                "SELECT modularity FROM modularity({graph}, {weight}resolution => {resolution}, \
                 communities => (SELECT id, {f} FROM {f}({graph}, {given}seed => 1)))"
            );
            let got = numbers(&ctx, &sql).await[0];
            assert!(
                (got - expected).abs() < 1e-9,
                "{sql}: {got}, not {expected}"
            );
        }
    }
}

#[tokio::test]
async fn leiden_communities_are_connected() {
    let ctx = session().await;
    for graph in ["karate", "planted", "tree"] {
        let edges = pairs(&ctx, &format!("SELECT src, dst FROM {graph}_edges")).await;
        for args in [
            "",
            ", weight => weight",
            ", resolution => 0.3",
            ", resolution => 3",
            ", objective => 'cpm', resolution => 0.05",
        ] {
            for seed in [1, 2, 7] {
                let sql = format!("SELECT id, leiden FROM leiden({graph}{args}, seed => {seed})");
                let labels = pairs(&ctx, &sql).await;
                assert_eq!(disconnected(&edges, &labels), 0, "{sql}");
            }
        }
    }
    // The tree is one Louvain gets wrong: 4-8 and 9-10 are not joined.
    let of = |f: &str| {
        format!(
            "SELECT {f} AS c, array_agg(id ORDER BY id) AS nodes \
             FROM {f}(tree, weight => weight, seed => 7) GROUP BY {f} ORDER BY {f}"
        )
    };
    assert_eq!(
        table(&ctx, &of("louvain")).await,
        "\
+---+---------------+
| c | nodes         |
+---+---------------+
| 0 | [0, 1, 5, 7]  |
| 1 | [2, 3, 6, 12] |
| 2 | [4, 8, 9, 10] |
| 3 | [11, 13]      |
+---+---------------+"
    );
    assert_eq!(
        table(&ctx, &of("leiden")).await,
        "\
+---+---------------+
| c | nodes         |
+---+---------------+
| 0 | [0, 1, 5, 7]  |
| 1 | [2, 3, 6, 12] |
| 2 | [4, 8]        |
| 3 | [9, 10]       |
| 4 | [11, 13]      |
+---+---------------+"
    );
}

#[tokio::test]
async fn leiden_scores_no_less_than_louvain() {
    let ctx = session().await;
    // igraph's best: 0.41979, 0.56669 (weighted) and 0.81092.
    for (graph, weight, least) in [
        ("karate", "", 0.4197),
        ("lesmis", ", weight => weight", 0.5666),
        ("planted", "", 0.805),
    ] {
        for seed in 0..6 {
            let mut scores = Vec::new();
            for f in ["leiden", "louvain"] {
                let sql = format!(
                    "SELECT modularity FROM modularity({graph}{weight}, communities => \
                     (SELECT id, {f} FROM {f}({graph}{weight}, seed => {seed})))"
                );
                scores.push(numbers(&ctx, &sql).await[0]);
            }
            let (leiden, louvain) = (scores[0], scores[1]);
            assert!(leiden >= louvain - 1e-3, "{graph} {seed}: {scores:?}");
            assert!(leiden >= least, "{graph} {seed}: {scores:?}");
        }
    }
}

#[tokio::test]
async fn leiden_is_reproducible_alone_and_in_algorithms() {
    let ctx = session().await;
    let sql = "SELECT id, leiden FROM leiden(planted, weight => weight, seed => 3) ORDER BY id";
    let alone = table(&ctx, sql).await;
    ctx.sql("SET datafusion.execution.target_partitions = 1")
        .await
        .unwrap();
    assert_eq!(table(&ctx, sql).await, alone);
    assert_eq!(
        table(
            &ctx,
            "SELECT id, leiden FROM algorithms(planted, degree(direction => 'both'), \
             leiden(weight => weight, seed => 3)) ORDER BY id"
        )
        .await,
        alone
    );
}

#[tokio::test]
async fn cpm_is_as_good_as_igraphs() {
    let ctx = session().await;
    // The edges inside less 0.1 per pair of nodes inside: igraph's best is
    // 43.1 on karate and 159.1 on lesmis.
    for (graph, best) in [("karate", 43.1), ("lesmis", 159.1)] {
        let sql = format!(
            "SELECT sum(internal_weight - 0.1 * size * (size - 1) / 2) \
             FROM community_stats({graph}, communities => (SELECT id, leiden \
             FROM leiden({graph}, objective => 'cpm', resolution => 0.1, seed => 1)))"
        );
        let got = numbers(&ctx, &sql).await[0];
        assert!((got - best).abs() < 1e-9, "{graph}: {got}");
    }
}

#[tokio::test]
async fn a_disconnected_multigraph_scores_as_networkxs() {
    let ctx = session().await;
    // The regions of the node table, Q's NULL: a community of its own.
    for (args, expected) in [
        ("", 0.4131944444444444),
        (", resolution => 0.5", 0.5815972222222222),
        (", weight => km", 0.30028670590010564),
        (", weight => km, resolution => 0.5", 0.4870227855741663),
    ] {
        let sql = format!(
            "SELECT modularity, n_communities FROM modularity(towns{args}, \
             communities => (SELECT id, region FROM places))"
        );
        let got = numbers(&ctx, &sql).await;
        assert!((got[0] - expected).abs() < 1e-9, "{sql}: {got:?}");
        assert_eq!(got[1], 4.0);
    }
    // The label is the query's, in its type; Q has no label, so no row.
    assert_eq!(
        table(
            &ctx,
            "SELECT * REPLACE (round(conductance, 6) AS conductance) FROM community_stats(towns, \
             weight => km, communities => (SELECT id, region FROM places))"
        )
        .await,
        "\
+-----------+------+-----------------+------------+-------------+
| community | size | internal_weight | cut_weight | conductance |
+-----------+------+-----------------+------------+-------------+
| south     | 3    | 23.0            | 23.0       | 0.333333    |
| north     | 2    | 9.5             | 23.0       | 0.547619    |
| isle      | 3    | 15.0            | 0.0        | 0.0         |
+-----------+------+-----------------+------------+-------------+"
    );
    // No community of leiden's spans the two pieces, and Q is alone.
    assert_eq!(
        table(
            &ctx,
            "SELECT leiden, array_agg(id ORDER BY id) AS nodes \
             FROM leiden(towns, weight => km, resolution => 0.01) GROUP BY leiden ORDER BY leiden"
        )
        .await,
        "\
+--------+-----------------+
| leiden | nodes           |
+--------+-----------------+
| 0      | [A, B, C, D, E] |
| 1      | [X, Y, Z]       |
| 2      | [Q]             |
+--------+-----------------+"
    );
}

#[tokio::test]
async fn nodes_without_a_label_and_labels_without_a_node() {
    let ctx = session().await;
    // D and E are missing, Q is NULL and 'Atlantis' is no node: {A, B, C},
    // {X, Y, Z}, {D}, {E} and {Q}.
    let some = "(SELECT id, region FROM places WHERE region IS NULL OR region <> 'north' \
                UNION ALL SELECT 'Atlantis', 'south')";
    let got = numbers(
        &ctx,
        &format!(
            "SELECT modularity, n_communities FROM modularity(towns, weight => km, \
             communities => {some})"
        ),
    )
    .await;
    assert!((got[0] - 0.21658870278155024).abs() < 1e-9, "{got:?}");
    assert_eq!(got[1], 5.0);
    // One set of nodes against the rest.
    assert_eq!(
        table(
            &ctx,
            "SELECT * REPLACE (round(conductance, 4) AS conductance) FROM community_stats(karate, \
             communities => (SELECT * FROM (VALUES (0, 1), \
             (1, 1), (2, 1), (3, 1)) AS t(id, c)))"
        )
        .await,
        "\
+-----------+------+-----------------+------------+-------------+
| community | size | internal_weight | cut_weight | conductance |
+-----------+------+-----------------+------------+-------------+
| 1         | 4    | 6.0             | 29.0       | 0.7073      |
+-----------+------+-----------------+------------+-------------+"
    );
    // No labels at all, in the query's type.
    let none = "(SELECT id, region FROM places WHERE false)";
    assert_eq!(
        table(
            &ctx,
            &format!(
                "SELECT n_communities, coverage FROM modularity(towns, communities => {none})"
            )
        )
        .await,
        "\
+---------------+---------------------+
| n_communities | coverage            |
+---------------+---------------------+
| 9             | 0.08333333333333333 |
+---------------+---------------------+"
    );
    let stats = format!("SELECT * FROM community_stats(towns, communities => {none})");
    assert_eq!(
        batches(&ctx, &stats)
            .await
            .iter()
            .map(|b| b.num_rows())
            .sum::<usize>(),
        0
    );
    // Without edge weight there is no score.
    assert_eq!(
        table(
            &ctx,
            "SELECT * FROM modularity(towns, weight => 0, communities => (SELECT id, region \
             FROM places))"
        )
        .await,
        "\
+------------+---------------+----------+
| modularity | n_communities | coverage |
+------------+---------------+----------+
|            | 4             |          |
+------------+---------------+----------+"
    );
}

#[tokio::test]
async fn an_excluded_node_is_not_in_the_graph() {
    let ctx = session().await;
    // T.remove_node('C'): {A, B}, {D, E}, {X, Y, Z} and {Q}.
    let got = numbers(
        &ctx,
        "SELECT modularity, n_communities FROM modularity(towns, weight => km, exclude => 'C', \
         communities => (SELECT id, region FROM places))",
    )
    .await;
    assert!((got[0] - 0.5921822099107418).abs() < 1e-9, "{got:?}");
    assert_eq!(got[1], 4.0);
    // An excluded node with a label of its own leaves no row.
    assert_eq!(
        table(
            &ctx,
            "SELECT community, size FROM community_stats(towns, exclude => ['Q', 'A'], \
             communities => (SELECT id, id AS own FROM places WHERE id IN ('Q', 'A', 'B')))"
        )
        .await,
        "\
+-----------+------+
| community | size |
+-----------+------+
| B         | 1    |
+-----------+------+"
    );
}

#[tokio::test]
async fn mistakes_are_explained() {
    let ctx = session().await;
    for (sql, expected) in [
        (
            "SELECT * FROM modularity(karate)",
            "modularity() needs 'communities': modularity(<graph>, communities => (SELECT id, \
             label FROM ...), weight => NULL, resolution => 1.0)",
        ),
        (
            "SELECT * FROM modularity(karate, communities => 3)",
            "modularity(communities =>) must be a query of two columns, node ids then labels, as \
             communities => (SELECT id, label FROM ...); got 3",
        ),
        (
            "SELECT * FROM community_stats(karate, communities => (SELECT 1, 2, 3))",
            "community_stats(communities =>) must be a query of two columns, node ids then \
             labels, as communities => (SELECT id, label FROM ...); it returns 3 columns",
        ),
        (
            "SELECT * FROM modularity(karate, communities => (SELECT 1.5, 2))",
            "modularity(communities =>): the first column must be node ids of graph 'karate', \
             which are integers; got a column of type Float64",
        ),
        (
            "SELECT * FROM modularity(karate, communities => (SELECT src, dst FROM karate_edges))",
            "modularity(communities =>) gives node 0 more than one label; give each node one row",
        ),
        (
            "SELECT * FROM modularity(karate, membership => (SELECT 1, 2))",
            "modularity() has no parameter 'membership'; did you mean 'communities'? Its \
             parameters are: communities, weight, resolution, exclude, exclude_edges",
        ),
        (
            "SELECT * FROM leiden(karate, resolution => 0)",
            "leiden(resolution =>) must be above 0; got 0",
        ),
        (
            "SELECT * FROM leiden(karate, objective => 'potts')",
            "leiden(objective => 'potts') is not supported; use one of 'modularity', 'cpm'",
        ),
    ] {
        assert_eq!(error(&ctx, sql).await, expected, "{sql}");
    }
}
