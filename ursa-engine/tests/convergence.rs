//! Answers that are not final by default say so (URSA-132): a PageRank or a
//! label propagation that stops at `max_iter` before converging, and a
//! diameter that is a lower bound, each with a notice on the session's sink.
//! PageRank's defaults and stop are NetworkX's, so its default scores are
//! NetworkX's default scores.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use datafusion::arrow::array::AsArray;
use datafusion::arrow::datatypes::{Float64Type, Int64Type};
use datafusion::common::TableReference;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{registry_of, EdgeTable, GraphDef};
use ursa_engine::new_session;

fn data(file: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../python/ursa/datasets/data")
        .join(file)
}

/// Define `graph` over a view `view` of `select`.
async fn define(ctx: &SessionContext, graph: &str, view: &str, select: &str) {
    run(ctx, &format!("CREATE OR REPLACE VIEW {view} AS {select}")).await;
    registry_of(ctx).put(GraphDef {
        name: graph.into(),
        edges: EdgeTable::new(TableReference::bare(view), "src", "dst"),
        vertices: None,
    });
}

async fn run(ctx: &SessionContext, sql: &str) {
    ctx.sql(sql).await.unwrap().collect().await.unwrap();
}

/// A session with karate and lesmis, and the notices said to it.
async fn session() -> (SessionContext, Arc<Mutex<Vec<String>>>) {
    let ctx = new_session();
    for (graph, file) in [
        ("karate", "karate_edges.csv"),
        ("lesmis", "lesmis_edges.csv"),
    ] {
        let select = format!("SELECT * FROM '{}'", data(file).display());
        define(&ctx, graph, &format!("{graph}_edges"), &select).await;
    }
    let said = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&said);
    ursa_engine::notices::set_sink(
        &ctx.state(),
        Some(Arc::new(move |line: &str| {
            sink.lock().unwrap().push(line.to_string())
        })),
    );
    (ctx, said)
}

/// The notices said since the last call.
fn taken(said: &Mutex<Vec<String>>) -> Vec<String> {
    std::mem::take(&mut *said.lock().unwrap())
}

/// The `(id, score)` rows of `sql`, ids as text.
async fn scores(ctx: &SessionContext, sql: &str) -> Vec<(String, f64)> {
    let batches = ctx.sql(sql).await.unwrap().collect().await.unwrap();
    let mut out = Vec::new();
    for b in &batches {
        let ids = datafusion::arrow::compute::cast(
            b.column(0),
            &datafusion::arrow::datatypes::DataType::Utf8,
        )
        .unwrap();
        let ids = ids.as_string::<i32>();
        let values = b.column(1).as_primitive::<Float64Type>();
        for i in 0..b.num_rows() {
            out.push((ids.value(i).to_string(), values.value(i)));
        }
    }
    out
}

/// The one integer `sql` returns.
async fn integer(ctx: &SessionContext, sql: &str) -> i64 {
    let batches = ctx.sql(sql).await.unwrap().collect().await.unwrap();
    let column = batches[0].column(0).as_primitive::<Int64Type>();
    assert_eq!(column.len(), 1);
    column.value(0)
}

/// Each expected node's score, within `1e-15` of NetworkX's (the sums are
/// added in another order, so not always to the bit).
fn assert_close(got: &[(String, f64)], want: &[(&str, f64)], what: &str) {
    for &(id, w) in want {
        let g = got
            .iter()
            .find(|(i, _)| i == id)
            .unwrap_or_else(|| panic!("{what}: no node {id}"))
            .1;
        assert!((g - w).abs() < 1e-15, "{what}: node {id}: {g} != {w}");
    }
}

/// PageRank's defaults give NetworkX's default scores, unweighted and
/// weighted, directed and undirected, alone and in `algorithms(...)`; none
/// of these runs reaches `max_iter`, so none says anything.
///
/// The expected scores are NetworkX 3.7's, from the bundled CSVs:
///
/// ```python
/// G = nx.DiGraph(); G.add_edges_from(karate rows)       # src, dst as int
/// nx.pagerank(G)                                        # 'out'
/// nx.pagerank(nx.Graph(G))                              # 'both'
/// L = nx.DiGraph(); L.add_weighted_edges_from(lesmis rows)  # weight as float
/// nx.pagerank(L)                                        # weight => weight
/// ```
///
/// with the five highest scores printed with `repr`.
#[tokio::test]
async fn pagerank_defaults_give_networkx_default_scores() {
    let (ctx, said) = session().await;
    let karate_out = [
        ("33", 0.2590491773753372),
        ("32", 0.09548948104425681),
        ("31", 0.04592580168141821),
        ("16", 0.042585890157331566),
        ("6", 0.02709500645962076),
    ];
    let karate_both = [
        ("33", 0.10091791674871207),
        ("0", 0.09700181758983706),
        ("32", 0.07169213006588288),
        ("2", 0.05707842304763674),
        ("1", 0.052878391037427),
    ];
    let lesmis = [
        ("MmeHucheloup", 0.06376625291833735),
        ("Joly", 0.046853083751421304),
        ("Grantaire", 0.0463038748585891),
        ("Fantine", 0.03820310529217368),
        ("Bossuet", 0.03779259537194438),
    ];
    for (sql, want, what) in [
        ("SELECT * FROM pagerank(karate)", &karate_out, "karate"),
        (
            "SELECT id, pr FROM algorithms(karate, pr => pagerank(), degree())",
            &karate_out,
            "karate, in algorithms()",
        ),
        (
            "SELECT * FROM pagerank(karate, direction => 'both')",
            &karate_both,
            "karate, both",
        ),
        (
            "SELECT * FROM pagerank(lesmis, weight => weight)",
            &lesmis,
            "lesmis, weighted",
        ),
    ] {
        assert_close(&scores(&ctx, sql).await, want, what);
        assert_eq!(taken(&said), Vec::<String>::new(), "{what}");
    }
}

/// The stop is NetworkX's, an L1 change under node count × `tol`: NetworkX
/// converges on karate in 10 iterations and on weighted lesmis in 14 (it
/// raises `PowerIterationFailedConvergence` at `max_iter=9` and `13`), and
/// so does Ursa, which says so in a notice, alone and in `algorithms(...)`,
/// unless `ursa.notices` is `off`.
#[tokio::test]
async fn pagerank_says_when_it_stops_at_max_iter() {
    let (ctx, said) = session().await;
    let not_converged = |n: u32| {
        format!(
            "pagerank() did not converge in {n} iterations (max_iter => {n}), so its scores are \
             approximate; pass a larger max_iter, such as max_iter => {}",
            10 * n
        )
    };
    for (sql, notices) in [
        ("SELECT * FROM pagerank(karate, max_iter => 10)", vec![]),
        (
            "SELECT * FROM pagerank(karate, max_iter => 9)",
            vec![not_converged(9)],
        ),
        (
            "SELECT * FROM pagerank(lesmis, weight => weight, max_iter => 14)",
            vec![],
        ),
        (
            "SELECT * FROM pagerank(lesmis, weight => weight, max_iter => 13)",
            vec![not_converged(13)],
        ),
        (
            "SELECT * FROM algorithms(karate, pagerank(max_iter => 3), degree(), \
             label_propagation(seed => 1))",
            vec![not_converged(3)],
        ),
        // The query reads no score: the kernel still runs, and says so.
        (
            "SELECT count(*) FROM pagerank(karate, direction => 'both', max_iter => 2)",
            vec![not_converged(2)],
        ),
    ] {
        run(&ctx, sql).await;
        assert_eq!(taken(&said), notices, "{sql}");
    }
    run(&ctx, "SET ursa.notices = 'off'").await;
    run(&ctx, "SELECT * FROM pagerank(karate, max_iter => 9)").await;
    assert_eq!(taken(&said), Vec::<String>::new(), "ursa.notices = 'off'");
}

/// Label propagation says so too when its labels are still changing at
/// `max_iter`.
#[tokio::test]
async fn label_propagation_says_when_it_stops_at_max_iter() {
    let (ctx, said) = session().await;
    run(&ctx, "SELECT * FROM label_propagation(karate, seed => 1)").await;
    assert_eq!(taken(&said), Vec::<String>::new());
    run(
        &ctx,
        "SELECT * FROM label_propagation(karate, seed => 1, max_iter => 1)",
    )
    .await;
    assert_eq!(
        taken(&said),
        [
            "label_propagation() did not converge in 1 sweep (max_iter => 1), so its labels were \
          still changing; pass a larger max_iter, such as max_iter => 10"
        ]
    );
}

/// The diameter is exact by default on a graph small enough, where the
/// sampled bound is below it; on a larger graph the default is the bound,
/// with a notice. An `approximate` given says nothing.
#[tokio::test]
async fn diameter_is_exact_by_default_when_the_graph_is_small_enough() {
    let (ctx, said) = session().await;
    // A path 999 -> 998 -> ... -> 0: its diameter, 999, is from node 999,
    // which the 128 sources of the bound, a stride over the nodes, miss.
    define(
        &ctx,
        "path",
        "path_edges",
        "SELECT value + 1 AS src, value AS dst FROM generate_series(0, 998)",
    )
    .await;
    let diameter = |args: &str| format!("SELECT * FROM diameter(path{args})");
    assert_eq!(integer(&ctx, &diameter("")).await, 999);
    assert_eq!(integer(&ctx, &diameter(", approximate => NULL")).await, 999);
    assert_eq!(
        integer(&ctx, &diameter(", approximate => false")).await,
        999
    );
    let bound = integer(&ctx, &diameter(", approximate => true")).await;
    assert!(bound < 999, "{bound}");
    assert_eq!(taken(&said), Vec::<String>::new());

    // A star of 30,001 nodes: an exact diameter is 30,001 searches of
    // 60,001 nodes and edges, over 2^30 visits, so the default is the bound.
    define(
        &ctx,
        "star",
        "star_edges",
        "SELECT 0 AS src, value AS dst FROM generate_series(1, 30000)",
    )
    .await;
    assert_eq!(integer(&ctx, "SELECT * FROM diameter(star)").await, 1);
    assert_eq!(
        taken(&said),
        [
            "diameter() is a lower bound, from 128 of 30001 nodes as sources; pass approximate => \
          false for the exact diameter, which searches from every node"
        ]
    );
    for args in [", approximate => true", ", approximate => false"] {
        assert_eq!(
            integer(&ctx, &format!("SELECT * FROM diameter(star{args})")).await,
            1
        );
        assert_eq!(taken(&said), Vec::<String>::new(), "{args}");
    }
}
