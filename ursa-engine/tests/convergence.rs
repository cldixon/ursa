//! Answers that are not final by default say so (URSA-132): a PageRank or a
//! label propagation that stops at `max_iter` before converging, and a
//! diameter that is a lower bound, each with a notice on the session's sink.
//! PageRank's defaults are NetworkX's values and its stop the field's usual
//! one, an L1 change under `tol`: NetworkX's own stop, under node count ×
//! `tol`, is what NetworkX gives with `tol` divided by the node count.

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
        .join("../datasets")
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
/// The notices said since the last call, but for the default-direction
/// notice (URSA-149, tested in `ursa-cli/tests/cli.rs`): these tests call
/// with the default direction on purpose, on graphs stored one way.
fn taken(said: &Mutex<Vec<String>>) -> Vec<String> {
    std::mem::take(&mut *said.lock().unwrap())
        .into_iter()
        .filter(|n| !n.contains("followed out-edges, the default direction"))
        .collect()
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

/// PageRank's defaults give NetworkX's scores at the same stop, unweighted
/// and weighted, directed and undirected, alone and in `algorithms(...)`;
/// none of these runs reaches `max_iter`, so none says anything. NetworkX
/// stops under node count × `tol`, so its scores at Ursa's stop are those of
/// `tol=1e-6 / n`; and Ursa gives NetworkX's own default scores at
/// `tol => 1e-6 * n`.
///
/// The expected scores are NetworkX 3.7's, from the bundled CSVs:
///
/// ```python
/// G = nx.DiGraph(); G.add_edges_from(karate rows)       # src, dst as int
/// nx.pagerank(G, tol=1e-6 / 34)                         # 'out'
/// nx.pagerank(nx.Graph(G), tol=1e-6 / 34)               # 'both'
/// L = nx.DiGraph(); L.add_weighted_edges_from(lesmis rows)  # weight as float
/// nx.pagerank(L, tol=1e-6 / 77)                         # weight => weight
/// nx.pagerank(G), nx.pagerank(L)                        # NetworkX's defaults
/// ```
///
/// with the five highest scores printed with `repr`.
#[tokio::test]
async fn pagerank_defaults_give_networkx_scores_at_the_same_stop() {
    let (ctx, said) = session().await;
    let karate_out = [
        ("33", 0.25904714771295256),
        ("32", 0.09548932925521018),
        ("31", 0.04592546892062464),
        ("16", 0.04258523423875949),
        ("6", 0.027095156071925208),
    ];
    let karate_both = [
        ("33", 0.10091893648817557),
        ("0", 0.09699751091990577),
        ("32", 0.07169303486619161),
        ("2", 0.057078501106171735),
        ("1", 0.05287698331446428),
    ];
    let lesmis = [
        ("MmeHucheloup", 0.06377292130845319),
        ("Joly", 0.046851142182427606),
        ("Grantaire", 0.046304264551752176),
        ("Fantine", 0.038203994853884704),
        ("Bossuet", 0.037790352501004355),
    ];
    // NetworkX's defaults, under node count × 1e-6.
    let karate_nx_default = [
        ("33", 0.2590491773753372),
        ("32", 0.09548948104425681),
        ("31", 0.04592580168141821),
        ("16", 0.042585890157331566),
        ("6", 0.02709500645962076),
    ];
    let lesmis_nx_default = [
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
        (
            "SELECT * FROM pagerank(karate, tol => 3.4e-5)",
            &karate_nx_default,
            "karate, NetworkX's stop",
        ),
        (
            "SELECT * FROM pagerank(lesmis, weight => weight, tol => 7.7e-5)",
            &lesmis_nx_default,
            "lesmis, NetworkX's stop",
        ),
    ] {
        assert_close(&scores(&ctx, sql).await, want, what);
        assert_eq!(taken(&said), Vec::<String>::new(), "{what}");
    }
}

/// The stop is an L1 change under `tol`: NetworkX at `tol=1e-6 / n`, the
/// same stop, converges on karate in 13 iterations and on weighted lesmis in
/// 21 (it raises `PowerIterationFailedConvergence` at `max_iter=12` and
/// `20`), and so does Ursa, which says so in a notice, alone and in
/// `algorithms(...)`, unless `ursa.notices` is `off`.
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
        ("SELECT * FROM pagerank(karate, max_iter => 13)", vec![]),
        (
            "SELECT * FROM pagerank(karate, max_iter => 12)",
            vec![not_converged(12)],
        ),
        (
            "SELECT * FROM pagerank(lesmis, weight => weight, max_iter => 21)",
            vec![],
        ),
        (
            "SELECT * FROM pagerank(lesmis, weight => weight, max_iter => 20)",
            vec![not_converged(20)],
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
    run(&ctx, "SELECT * FROM pagerank(karate, max_iter => 12)").await;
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

/// `closeness(sample =>)` estimates from the nodes `seed` picks and says how
/// far off it may be, once a call; a sample of every node is exact and says
/// nothing (URSA-106).
#[tokio::test]
async fn a_sampled_closeness_states_its_error() {
    let (ctx, said) = session().await;
    // A ring of 2,000 nodes with a chord from each, both ways connected.
    define(
        &ctx,
        "ring",
        "ring_edges",
        "SELECT value AS src, (value + 1) % 2000 AS dst, 1.5 AS w FROM generate_series(0, 1999) \
         UNION ALL SELECT value, (value * 7 + 3) % 2000, 2.5 FROM generate_series(0, 1999)",
    )
    .await;
    let sql = |args: &str| format!("SELECT * FROM closeness(ring{args}) ORDER BY id");
    let exact = scores(&ctx, &sql("")).await;
    assert_eq!(taken(&said), Vec::<String>::new());
    assert_eq!(scores(&ctx, &sql(", sample => NULL")).await, exact);
    assert_eq!(
        scores(&ctx, &sql(", sample => 1.0, seed => 4")).await,
        exact
    );
    assert_eq!(scores(&ctx, &sql(", seed => 4")).await, exact);
    assert_eq!(taken(&said), Vec::<String>::new());

    let sampled = scores(&ctx, &sql(", sample => 0.25, seed => 4")).await;
    let lines = taken(&said);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with(
            "closeness() is an estimate from 500 of 2000 nodes: at 95% confidence, a node that \
             reaches all 500 has its average distance within "
        ),
        "{lines:?}"
    );
    // The bound it states, read back, holds: here a score is 1 / the average
    // distance, as every node reaches every other.
    let within = lines[0].split("within ").nth(1).unwrap();
    let within: f64 = within.split(' ').next().unwrap().parse().unwrap();
    let mut off = 0.0f64;
    for ((id, got), (same, want)) in sampled.iter().zip(&exact) {
        assert_eq!(id, same);
        off = off.max((1.0 / got - 1.0 / want).abs());
    }
    assert!(off > 0.0 && off <= within, "{off} {within}");

    // The seed picks the sample, and the same one again gives the same rows.
    assert_eq!(
        scores(&ctx, &sql(", sample => 0.25, seed => 4")).await,
        sampled
    );
    assert_ne!(
        scores(&ctx, &sql(", sample => 0.25, seed => 5")).await,
        sampled
    );
    taken(&said);

    // Weighted, along the edges reversed, beside another function and without
    // some of the nodes: a line for each call.
    for sql in [
        "SELECT * FROM closeness(ring, weight => w, direction => 'in', sample => 0.2)",
        "SELECT * FROM closeness(ring, sample => 0.2, exclude => [1, 2])",
        "SELECT * FROM algorithms(ring, degree(), closeness(sample => 0.2, direction => 'both'))",
    ] {
        run(&ctx, sql).await;
        let lines = taken(&said);
        assert_eq!(lines.len(), 1, "{sql}: {lines:?}");
        assert!(lines[0].contains("an estimate from 400 of "), "{lines:?}");
    }
    run(&ctx, "SET ursa.notices = 'off'").await;
    run(&ctx, &sql(", sample => 0.2")).await;
    assert_eq!(taken(&said), Vec::<String>::new());
}
