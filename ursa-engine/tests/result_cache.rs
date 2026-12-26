//! The results of algorithms kept for a session (URSA-99): the same call over
//! the same graph is answered without computing it again, with the same rows
//! as when it is computed. Whether it was is read from the session's counts
//! ([`result_cache_stats`]), never from the time it took.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use datafusion::arrow::array::{ArrayRef, AsArray, Float64Array, Int64Array, StringArray};
use datafusion::arrow::compute::concat_batches;
use datafusion::arrow::datatypes::Int64Type;
use datafusion::arrow::record_batch::RecordBatch;
use datafusion::common::TableReference;
use datafusion::parquet::arrow::ArrowWriter;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{
    obey_result_cache_settings, registry_of, result_cache_stats, EdgeTable, GraphDef,
};
use ursa_engine::{new_session, user_message};

/// Calls whose results are kept, every function of them at least once.
/// `{g}` is the graph.
const KEPT: &[&str] = &[
    "SELECT * FROM pagerank({g})",
    "SELECT * FROM pagerank({g}, damping => 0.5)",
    "SELECT * FROM pagerank({g}, tol => 1e-3)",
    "SELECT * FROM pagerank({g}, max_iter => 3)",
    "SELECT * FROM pagerank({g}, direction => 'in')",
    "SELECT * FROM pagerank({g}, direction => 'both')",
    "SELECT * FROM pagerank({g}, weight => w)",
    "SELECT * FROM pagerank({g}, weight => w * 2 + part)",
    "SELECT * FROM connected_components({g})",
    "SELECT * FROM connected_components({g}, mode => 'strong')",
    "SELECT * FROM triangle_count({g})",
    "SELECT * FROM clustering_coefficient({g})",
    "SELECT * FROM clustering_coefficient({g}, weight => w)",
    "SELECT * FROM clustering_coefficient({g}, mode => 'fagiolo')",
    "SELECT * FROM clustering_coefficient({g}, mode => 'graphalytics')",
    "SELECT * FROM articulation_points({g})",
    "SELECT * FROM bridges({g})",
    "SELECT * FROM core_number({g})",
    "SELECT * FROM trophic_level({g})",
    "SELECT * FROM trophic_incoherence({g})",
    "SELECT * FROM reaching_centrality({g})",
    "SELECT * FROM global_reaching_centrality({g})",
    "SELECT * FROM flow_hierarchy({g})",
    "SELECT * FROM constraint({g})",
    "SELECT * FROM effective_size({g})",
    "SELECT * FROM local_efficiency({g})",
    "SELECT * FROM coloring({g})",
    "SELECT * FROM independent_set({g})",
    "SELECT * FROM independent_set({g}, seed => 4)",
    "SELECT * FROM closeness({g})",
    "SELECT * FROM closeness({g}, sample => 0.3)",
    "SELECT * FROM closeness({g}, sample => 0.3, seed => 5)",
    "SELECT * FROM harmonic({g})",
    "SELECT * FROM betweenness({g})",
    "SELECT * FROM betweenness({g}, normalized => true)",
    "SELECT * FROM betweenness({g}, sample => 0.3)",
    "SELECT * FROM betweenness({g}, sample => 0.3, seed => 5)",
    "SELECT * FROM spanning_tree({g}, weight => w)",
    "SELECT * FROM label_propagation({g})",
    "SELECT * FROM label_propagation({g}, seed => 5)",
    "SELECT * FROM label_propagation({g}, synchronous => true, max_iter => 5)",
    "SELECT * FROM louvain({g})",
    "SELECT * FROM louvain({g}, seed => 5)",
    "SELECT * FROM louvain({g}, seed => 6)",
    "SELECT * FROM louvain({g}, level => 0)",
    "SELECT * FROM leiden({g}, seed => 5)",
    "SELECT * FROM layout_fa2({g}, iterations => 5, seed => 5)",
    "SELECT * FROM layout_fr({g}, iterations => 5, seed => 5)",
    "SELECT * FROM avg_path_length({g})",
    "SELECT * FROM diameter({g})",
    "SELECT * FROM eigenvector({g}, direction => 'both')",
    "SELECT * FROM katz({g}, alpha => 0.01)",
    "SELECT * FROM fiedler({g})",
    "SELECT * FROM algebraic_connectivity({g})",
    "SELECT * FROM robustness({g})",
    "SELECT * FROM robustness({g}, \"order\" => 'random', seed => 5)",
    "SELECT * FROM transitivity({g})",
    "SELECT * FROM assortativity({g})",
    "SELECT * FROM hits({g})",
    "SELECT * FROM avg_neighbor_degree({g})",
    "SELECT * FROM efficiency({g})",
    "SELECT * FROM eccentricity({g})",
    "SELECT * FROM reciprocity({g})",
    "SELECT * FROM node_reciprocity({g})",
    "SELECT * FROM directed_triangles({g})",
];

/// Calls that are computed every time.
const COMPUTED: &[&str] = &[
    "SELECT * FROM degree({g})",
    "SELECT * FROM strength({g}, weight => w)",
    "SELECT * FROM density({g})",
    "SELECT n_nodes, n_edges FROM describe({g}, full => true)",
    "SELECT * FROM edge_betweenness({g})",
    "SELECT * FROM edge_support({g})",
    "SELECT * FROM truss_number({g})",
    "SELECT * FROM local_bridges({g})",
    "SELECT * FROM biconnected_components({g})",
    "SELECT * FROM fastrp({g}, dimensions => 4)",
    // Rows of a query, which has no identity.
    "SELECT * FROM neighbors_agg({g}, values => (SELECT src, min(w) FROM edges GROUP BY src))",
    "SELECT * FROM pagerank({g}, exclude => (SELECT min(src) FROM edges))",
    "SELECT * FROM pagerank({g}, exclude_edges => (SELECT src, dst FROM edges WHERE part = 1))",
    "SELECT * FROM label_propagation({g}, labels => (SELECT src, min(part) FROM edges \
     WHERE part < 3 GROUP BY src))",
    "SELECT * FROM robustness({g}, values => (SELECT src, min(w) FROM edges GROUP BY src))",
];

/// Write a Parquet file of `rows` edges between `nodes` nodes, skewed, with a
/// weight `w` and `part`, 0 to 99 along the rows.
fn write(path: &Path, rows: usize, nodes: u64, strings: bool, seed: u64) {
    let mut x = seed;
    let mut below = |n: u64| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x % n
    };
    let (mut src, mut dst, mut w, mut part) = (vec![], vec![], vec![], vec![]);
    for row in 0..rows {
        src.push(below(nodes).min(below(nodes)) as i64);
        dst.push(below(nodes).min(below(nodes)) as i64);
        w.push(below(1000) as f64 / 10.0 + 0.1);
        part.push((row * 100 / rows) as i64);
    }
    let ids = |v: Vec<i64>| -> ArrayRef {
        match strings {
            true => Arc::new(StringArray::from_iter_values(
                v.iter().map(|x| format!("node-{x}")),
            )),
            false => Arc::new(Int64Array::from(v)),
        }
    };
    let batch = RecordBatch::try_from_iter([
        ("src", ids(src)),
        ("dst", ids(dst)),
        ("w", Arc::new(Float64Array::from(w)) as ArrayRef),
        ("part", Arc::new(Int64Array::from(part)) as ArrayRef),
    ])
    .unwrap();
    let file = std::fs::File::create(path).unwrap();
    let mut writer = ArrowWriter::try_new(file, batch.schema(), None).unwrap();
    writer.write(&batch).unwrap();
    writer.close().unwrap();
}

fn put(ctx: &SessionContext, graph: &str, table: &str) {
    registry_of(ctx).put(GraphDef {
        name: graph.into(),
        edges: EdgeTable::new(TableReference::bare(table), "src", "dst"),
        vertices: None,
    });
}

/// A session with the graph `g` over all of `path`, and `sub` over the
/// heavier edges.
async fn session(path: &Path) -> SessionContext {
    let ctx = new_session();
    let all = format!("CREATE VIEW edges AS SELECT * FROM '{}'", path.display());
    run(&ctx, &all).await;
    run(
        &ctx,
        "CREATE VIEW heavy AS SELECT * FROM edges WHERE w > 30",
    )
    .await;
    put(&ctx, "g", "edges");
    put(&ctx, "sub", "heavy");
    ctx
}

async fn run(ctx: &SessionContext, sql: &str) -> RecordBatch {
    let frame = ctx
        .sql(sql)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {}", user_message(&e)));
    let schema = Arc::new(frame.schema().as_arrow().clone());
    let batches = frame
        .collect()
        .await
        .unwrap_or_else(|e| panic!("{sql}: {}", user_message(&e)));
    let schema = batches.first().map_or(schema, |b| b.schema());
    concat_batches(&schema, &batches).unwrap()
}

/// `sql`'s rows, and how many calls were answered from kept results, and how
/// many computed to be kept.
async fn counted(ctx: &SessionContext, sql: &str) -> (RecordBatch, u64, u64) {
    let before = result_cache_stats(ctx);
    let rows = run(ctx, sql).await;
    let after = result_cache_stats(ctx);
    (rows, after.hits - before.hits, after.misses - before.misses)
}

/// The bytes `describe` says are kept for `graph`.
async fn described(ctx: &SessionContext, graph: &str) -> i64 {
    let sql = format!("SELECT result_cache_bytes FROM describe({graph})");
    let rows = run(ctx, &sql).await;
    rows.column(0).as_primitive::<Int64Type>().value(0)
}

fn small() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("edges.parquet");
    write(&path, 600, 150, false, 7);
    (dir, path)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repeated_call_is_answered_with_the_rows_it_gave() {
    let (_dir, path) = small();
    let (on, off) = (session(&path).await, session(&path).await);
    run(&off, "SET ursa.result_cache = false").await;
    for query in KEPT {
        let sql = query.replace("{g}", "g");
        let (first, hits, misses) = counted(&on, &sql).await;
        assert_eq!((hits, misses), (0, 1), "each is another call: {sql}");
        let (second, hits, misses) = counted(&on, &sql).await;
        assert_eq!((hits, misses), (1, 0), "{sql}");
        let (plain, hits, misses) = counted(&off, &sql).await;
        assert_eq!((hits, misses), (0, 0), "{sql}");
        // Bit for bit: `Float64Array` compares its values' bits.
        assert_eq!(first, plain, "{sql}");
        assert_eq!(second, plain, "{sql}");
    }
    assert_eq!(result_cache_stats(&off).bytes, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn other_calls_are_computed_every_time() {
    let (_dir, path) = small();
    let ctx = session(&path).await;
    for query in COMPUTED {
        let sql = query.replace("{g}", "g");
        let (first, ..) = counted(&ctx, &sql).await;
        let (second, hits, misses) = counted(&ctx, &sql).await;
        assert_eq!((hits, misses), (0, 0), "{sql}");
        assert_eq!(first, second, "{sql}");
    }
    assert_eq!(described(&ctx, "g").await, 0);
}

/// On an index numbered by in-degree, with string ids: the kept column is in
/// the index's order, and every reader puts it in its own.
#[tokio::test(flavor = "multi_thread")]
async fn a_kept_result_serves_every_reader_of_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("edges.parquet");
    write(&path, 400_000, 60_000, true, 5);
    let (on, off) = (session(&path).await, session(&path).await);
    run(&off, "SET ursa.result_cache = false").await;
    run(&on, "SELECT * FROM pagerank(g)").await;
    for sql in [
        "SELECT * FROM pagerank(g)",
        "SELECT * FROM pagerank(g) ORDER BY pagerank DESC LIMIT 10",
        "SELECT id FROM pagerank(g)",
        // Not `sum`: the engine adds a float column in the order its
        // partitions finish, so two runs of one query differ in the last bit.
        "SELECT min(pagerank), max(pagerank), count(*) FROM pagerank(g)",
        "SELECT * FROM algorithms(g, p => pagerank(), d => degree(), q => pagerank())",
    ] {
        let (rows, hits, misses) = counted(&on, sql).await;
        assert_eq!((hits, misses), (1, 0), "{sql}");
        assert_eq!(rows, run(&off, sql).await, "{sql}");
    }
}

/// One query that reads a call twice computes it once, at the same time or
/// one after the other (URSA-227).
#[tokio::test(flavor = "multi_thread")]
async fn a_query_that_reads_a_call_twice_computes_it_once() {
    let (_dir, path) = small();
    let ctx = session(&path).await;
    let sql = "WITH p AS (SELECT * FROM pagerank(g)) \
               SELECT count(*) FROM p a JOIN p b ON a.id = b.id AND a.pagerank = b.pagerank";
    let (_, hits, misses) = counted(&ctx, sql).await;
    assert_eq!((hits, misses), (1, 1));
}

/// Weights are part of the call: another expression is another result, and
/// one that differs each time it is read keeps none.
#[tokio::test(flavor = "multi_thread")]
async fn weights_tell_results_apart() {
    let (_dir, path) = small();
    let ctx = session(&path).await;
    let by = |w: &str| format!("SELECT * FROM pagerank(g, weight => {w})");
    let (w, _, misses) = counted(&ctx, &by("w")).await;
    assert_eq!(misses, 1);
    let (part, hits, misses) = counted(&ctx, &by("part")).await;
    assert_eq!((hits, misses), (0, 1));
    assert_ne!(w, part);
    assert_eq!(counted(&ctx, &by("w")).await, (w, 1, 0));
    assert_eq!(counted(&ctx, &by("part")).await, (part, 1, 0));
    // More weightings than an index holds: those it let go take their
    // results with them.
    let held = result_cache_stats(&ctx).bytes;
    for i in 2..6 {
        run(&ctx, &by(&format!("w * {i}"))).await;
    }
    assert_eq!(result_cache_stats(&ctx).bytes, held * 2);
    let before = result_cache_stats(&ctx);
    run(&ctx, &by("w + random()")).await;
    run(&ctx, &by("w + random()")).await;
    assert_eq!(result_cache_stats(&ctx), before);
}

/// A filtered subgraph answered from the whole graph's index has results of
/// its own.
#[tokio::test(flavor = "multi_thread")]
async fn a_subgraph_and_its_graph_are_told_apart() {
    let (_dir, path) = small();
    let (on, off) = (session(&path).await, session(&path).await);
    run(&off, "SET ursa.result_cache = false").await;
    let of = |g: &str| format!("SELECT * FROM core_number({g})");
    let (whole, _, misses) = counted(&on, &of("g")).await;
    assert_eq!(misses, 1);
    assert_eq!(described(&on, "sub").await, 0);
    let (part, hits, misses) = counted(&on, &of("sub")).await;
    assert_eq!((hits, misses), (0, 1));
    assert_eq!(ursa_engine::graph::index_builds(&on), 1, "masked");
    assert_eq!(part, run(&off, &of("sub")).await);
    assert_eq!(counted(&on, &of("sub")).await, (part, 1, 0));
    assert_eq!(counted(&on, &of("g")).await, (whole, 1, 0));
    let (of_whole, of_part) = (described(&on, "g").await, described(&on, "sub").await);
    assert!(0 < of_part && of_part < of_whole, "{of_part} {of_whole}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_changed_file_drops_the_results() {
    let (_dir, path) = small();
    let ctx = session(&path).await;
    let sql = "SELECT * FROM pagerank(g)";
    let old = run(&ctx, sql).await;
    let kept = described(&ctx, "g").await;
    assert!(kept > 0);
    write(&path, 700, 140, false, 8);
    assert_eq!(described(&ctx, "g").await, 0);
    assert_eq!(result_cache_stats(&ctx).bytes, 0, "not only not described");
    let (new, hits, misses) = counted(&ctx, sql).await;
    assert_eq!((hits, misses), (0, 1));
    assert_ne!(old, new);
    assert_eq!(new, run(&session(&path).await, sql).await);
}

/// A graph over a table that can change without a trace keeps nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_table_in_memory_keeps_nothing() {
    let (_dir, path) = small();
    let ctx = session(&path).await;
    run(&ctx, "CREATE TABLE t AS SELECT * FROM edges").await;
    put(&ctx, "m", "t");
    let sql = "SELECT * FROM pagerank(m)";
    let old = run(&ctx, sql).await;
    assert_eq!(described(&ctx, "m").await, 0);
    run(&ctx, "INSERT INTO t VALUES (1, 149, 1.0, 1)").await;
    let (new, hits, _) = counted(&ctx, sql).await;
    assert_eq!(hits, 0);
    assert_ne!(old, new);
    assert_eq!(result_cache_stats(&ctx).bytes, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_settings_switch_it_off_and_bound_it() {
    let (_dir, path) = small();
    let ctx = session(&path).await;
    let at = |damping: &str| format!("SELECT * FROM pagerank(g, damping => {damping})");
    run(&ctx, &at("0.1")).await;
    let one = described(&ctx, "g").await;
    assert_eq!(result_cache_stats(&ctx).bytes, one as u64);
    run(&ctx, &at("0.2")).await;
    run(&ctx, &at("0.3")).await;
    assert_eq!(described(&ctx, "g").await, 3 * one);

    // Two fit: the one asked for last stays, with the next.
    let two = format!("SET ursa.result_cache_limit = {}", 2 * one + 1);
    run(&ctx, &two).await;
    assert_eq!(counted(&ctx, &at("0.2")).await.1, 1);
    assert_eq!(counted(&ctx, &at("0.4")).await.2, 1);
    assert_eq!(described(&ctx, "g").await, 2 * one);
    assert_eq!(counted(&ctx, &at("0.2")).await.1, 1);
    assert_eq!(counted(&ctx, &at("0.3")).await.1, 0, "let go for 0.4");

    // Too small for one: nothing is kept.
    let small = format!("SET ursa.result_cache_limit = {}", one - 1);
    run(&ctx, &small).await;
    run(&ctx, &at("0.2")).await;
    assert_eq!(described(&ctx, "g").await, 0);

    run(&ctx, "SET ursa.result_cache_limit = '512MiB'").await;
    run(&ctx, &at("0.2")).await;
    assert_eq!(described(&ctx, "g").await, one);
    run(&ctx, "SET ursa.result_cache = false").await;
    obey_result_cache_settings(&ctx);
    assert_eq!(result_cache_stats(&ctx).bytes, 0, "dropped at once");
    let (_, hits, misses) = counted(&ctx, &at("0.2")).await;
    assert_eq!((hits, misses), (0, 0));
    assert_eq!(described(&ctx, "g").await, 0);
}

/// What a call says beside its result, it says each time.
#[tokio::test(flavor = "multi_thread")]
async fn a_kept_result_says_its_notices_again() {
    let (_dir, path) = small();
    let ctx = session(&path).await;
    let said: Arc<Mutex<Vec<String>>> = Arc::default();
    let lines = Arc::clone(&said);
    ursa_engine::notices::set_sink(
        &ctx.state(),
        Some(Arc::new(move |line: &str| {
            lines.lock().unwrap().push(line.to_string());
        })),
    );
    let sql = "SELECT * FROM algorithms(g, a => pagerank(max_iter => 2), \
               b => pagerank(max_iter => 2), c => hits(max_iter => 1), d => degree())";
    run(&ctx, sql).await;
    let first = std::mem::take(&mut *said.lock().unwrap());
    let first: Vec<_> = first
        .into_iter()
        .filter(|l| l.contains("converge"))
        .collect();
    assert_eq!(first.len(), 2, "{first:?}");
    assert!(first[0].contains("pagerank") && first[1].contains("hits"));
    let (_, hits, misses) = counted(&ctx, sql).await;
    assert_eq!((hits, misses), (2, 0));
    let second = std::mem::take(&mut *said.lock().unwrap());
    let second: Vec<_> = second
        .into_iter()
        .filter(|l| l.contains("converge"))
        .collect();
    assert_eq!(second, first);
}
