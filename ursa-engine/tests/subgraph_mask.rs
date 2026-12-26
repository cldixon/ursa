//! A graph over a filtered view answered from the index of the table it
//! filters (URSA-46): the rows are the ones a graph built from the kept rows
//! gives, bit for bit and in the same order, and no index is built for it.
//!
//! Every query runs twice, in a session that builds the subgraph's own index
//! (`ursa.subgraph_mask = false`) and in one that holds the parent's, and the
//! two results are compared as Arrow arrays.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use datafusion::arrow::array::{ArrayRef, AsArray, Float64Array, Int64Array, StringArray};
use datafusion::arrow::compute::concat_batches;
use datafusion::arrow::datatypes::{Field, Int64Type, Schema};
use datafusion::arrow::record_batch::RecordBatch;
use datafusion::common::TableReference;
use datafusion::parquet::arrow::ArrowWriter;
use datafusion::prelude::SessionContext;
use ursa_engine::graph::{index_builds, registry_of, EdgeTable, GraphDef, VertexTable};
use ursa_engine::{new_session, user_message};

/// Every call answered through a mask. `{g}` is the graph.
const COVERED: &[&str] = &[
    "SELECT * FROM degree({g})",
    "SELECT * FROM degree({g}, direction => 'in')",
    "SELECT * FROM degree({g}, direction => 'both')",
    "SELECT * FROM connected_components({g})",
    "SELECT * FROM connected_components({g}, mode => 'strong')",
    "SELECT * FROM triangle_count({g})",
    "SELECT * FROM clustering_coefficient({g})",
    "SELECT * FROM clustering_coefficient({g}, mode => 'fagiolo')",
    "SELECT * FROM clustering_coefficient({g}, mode => 'graphalytics')",
    "SELECT * FROM transitivity({g})",
    "SELECT * FROM core_number({g})",
    "SELECT * FROM articulation_points({g})",
    "SELECT * FROM bridges({g})",
    "SELECT * FROM density({g})",
    "SELECT * FROM density({g}, direction => 'both')",
    "SELECT * FROM describe({g})",
    "SELECT * FROM describe({g}, direction => 'both')",
    "SELECT * FROM strength({g})",
    "SELECT * FROM strength({g}, weight => w)",
    "SELECT * FROM strength({g}, weight => w * 0.37, direction => 'in')",
    "SELECT * FROM strength({g}, weight => w, direction => 'both')",
    "SELECT * FROM avg_neighbor_degree({g})",
    "SELECT * FROM avg_neighbor_degree({g}, direction => 'both')",
    "SELECT * FROM avg_neighbor_degree({g}, weight => w)",
    "SELECT * FROM avg_neighbor_degree({g}, weight => w, direction => 'in')",
    "SELECT * FROM algorithms({g}, degree(), s => strength(weight => w), \
     c => connected_components(), t => triangle_count())",
    // The ids read late, for the rows a limit keeps, ties settled by row.
    "SELECT * FROM degree({g}) ORDER BY degree DESC LIMIT 7",
    "SELECT degree FROM degree({g})",
    "SELECT count(*) AS n FROM core_number({g})",
];

/// The ones that search from every node: covered too, on small graphs here.
const ALL_PAIRS: &[&str] = &[
    "SELECT * FROM harmonic({g})",
    "SELECT * FROM harmonic({g}, direction => 'both')",
    "SELECT * FROM closeness({g}, wf_improved => false)",
    "SELECT * FROM closeness({g}, wf_improved => false, direction => 'in')",
];

/// Calls whose bits depend on the node numbering or count: the subgraph's own
/// index, as before; and the searches from every node a mask slows down.
const NOT_COVERED: &[&str] = &[
    "SELECT * FROM pagerank({g})",
    "SELECT * FROM closeness({g})",
    "SELECT * FROM closeness({g}, wf_improved => false, sample => 0.2, seed => 1)",
    "SELECT * FROM degree({g}, normalized => true)",
    "SELECT * FROM betweenness({g})",
    "SELECT * FROM betweenness({g}, normalized => true)",
    "SELECT * FROM louvain({g}, seed => 1)",
    "SELECT * FROM label_propagation({g}, seed => 1)",
    "SELECT * FROM label_propagation({g}, synchronous => true, max_iter => 5)",
    "SELECT * FROM clustering_coefficient({g}, weight => w)",
    "SELECT * FROM avg_neighbor_degree({g}, weight => w, direction => 'both')",
    "SELECT * FROM diameter({g})",
    "SELECT * FROM diameter({g}, approximate => false)",
    "SELECT * FROM avg_path_length({g})",
    "SELECT * FROM eccentricity({g})",
    "SELECT * FROM algorithms({g}, degree(), pagerank())",
    "SELECT * FROM degree({g}, exclude => (SELECT min(src) FROM kept))",
];

/// Whether `query` reads a weight or the edges into a node. With under 20% of the parent's edges kept, it is answered from
/// the subgraph's own index, which costs less.
fn reads_more(query: &str) -> bool {
    let by_direction = ["degree(", "strength(", "avg_neighbor_degree("]
        .iter()
        .any(|f| query.contains(f));
    query.contains("weight")
        || (by_direction && (query.contains("'in'") || query.contains("'both'")))
}

/// The share of the rows of `edges` the view `kept` has, in percent.
async fn percent_kept(ctx: &SessionContext) -> f64 {
    let mut counts = Vec::new();
    for table in ["kept", "edges"] {
        let count = run(ctx, &format!("SELECT count(*) FROM {table}")).await;
        let count = count.column(0).as_primitive::<Int64Type>().value(0);
        counts.push(count as f64);
    }
    100.0 * counts[0] / counts[1]
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

/// What an edge file holds.
#[derive(Clone, Copy)]
struct Edges {
    rows: usize,
    nodes: u64,
    strings: bool,
    /// Every tie stored both ways, one row after the other.
    both_ways: bool,
    /// One end in 40 is NULL.
    nulls: bool,
}

/// Write `edges` to a Parquet file of small row groups: `src`, `dst` (skewed
/// ends, with parallel edges and self-loops), `w` (a float) and `part`, which
/// follows the row number, so a filter on it drops the first rows and with
/// them the parent's first-seen order.
fn write(path: &Path, edges: Edges, seed: u64) {
    let mut rng = Rng(seed);
    let (mut src, mut dst, mut w, mut part) = (vec![], vec![], vec![], vec![]);
    let end = |rng: &mut Rng| {
        let id = rng.below(edges.nodes).min(rng.below(edges.nodes)) as i64 * 7 + 3;
        (!edges.nulls || rng.below(40) > 0).then_some(id)
    };
    for row in 0..edges.rows {
        let (s, d) = match edges.both_ways && row % 2 == 1 {
            true => (dst[row - 1], src[row - 1]),
            false => (end(&mut rng), end(&mut rng)),
        };
        src.push(s);
        dst.push(d);
        w.push(match edges.both_ways && row % 2 == 1 {
            true => w[row - 1],
            false => rng.below(1000) as f64 / 10.0 + 0.1,
        });
        part.push((row * 100 / edges.rows) as i64);
    }
    let ids = |v: Vec<Option<i64>>| -> ArrayRef {
        match edges.strings {
            true => Arc::new(StringArray::from_iter(
                v.into_iter().map(|x| x.map(|x| format!("node-{x}"))),
            )),
            false => Arc::new(Int64Array::from(v)),
        }
    };
    let columns: Vec<ArrayRef> = vec![
        ids(src),
        ids(dst),
        Arc::new(Float64Array::from(w)),
        Arc::new(Int64Array::from(part)),
    ];
    let names = ["src", "dst", "w", "part"];
    let schema = Arc::new(Schema::new(
        names
            .iter()
            .zip(&columns)
            .map(|(n, c)| Field::new(*n, c.data_type().clone(), true))
            .collect::<Vec<_>>(),
    ));
    let batch = RecordBatch::try_new(Arc::clone(&schema), columns).unwrap();
    let properties = datafusion::parquet::file::properties::WriterProperties::builder()
        .set_max_row_group_row_count(Some(30_000))
        .build();
    let file = std::fs::File::create(path).unwrap();
    let mut writer = ArrowWriter::try_new(file, schema, Some(properties)).unwrap();
    writer.write(&batch).unwrap();
    writer.close().unwrap();
}

fn put(ctx: &SessionContext, graph: &str, table: &str, vertices: Option<&str>) {
    registry_of(ctx).put(GraphDef {
        name: graph.into(),
        edges: EdgeTable::new(TableReference::bare(table), "src", "dst"),
        vertices: vertices.map(|v| VertexTable::new(TableReference::bare(v), "id")),
    });
}

/// A session with the graph `g` over all of `path`, and `sub` over the rows
/// `filter` keeps.
async fn session(path: &Path, filter: &str) -> SessionContext {
    let ctx = new_session();
    run(
        &ctx,
        &format!("CREATE VIEW edges AS SELECT * FROM '{}'", path.display()),
    )
    .await;
    run(
        &ctx,
        &format!("CREATE VIEW kept AS SELECT * FROM edges WHERE {filter}"),
    )
    .await;
    put(&ctx, "g", "edges", None);
    put(&ctx, "sub", "kept", None);
    // Every call computed: `tests/result_cache.rs` has the kept results of a
    // masked graph, whose bytes `describe` would tell from its own index's.
    run(&ctx, "SET ursa.result_cache = false").await;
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

/// Run `queries` over `sub` both ways, and compare. The parent's index is the
/// only one built by the session that masks it.
async fn check(path: &Path, filter: &str, queries: &[&str], what: &str) {
    let own = session(path, filter).await;
    run(&own, "SET ursa.subgraph_mask = false").await;
    let masked = session(path, filter).await;
    run(&masked, "SELECT * FROM degree(g)").await;
    assert_eq!(index_builds(&masked), 1);
    // With few edges kept, those that then build an index go last.
    let few = percent_kept(&masked).await < 20.0;
    let (last, first): (Vec<&str>, Vec<&str>) = queries.iter().partition(|q| few && reads_more(q));
    for query in first.iter().chain(&last) {
        let sql = query.replace("{g}", "sub");
        let (a, b) = (run(&own, &sql).await, run(&masked, &sql).await);
        // Bit for bit: `Float64Array` compares its values' bits.
        assert_eq!(a, b, "{what}, WHERE {filter}: {sql}");
        if !few || !reads_more(query) {
            assert_eq!(index_builds(&masked), 1, "{what}, WHERE {filter}: {sql}");
        }
    }
    let builds = if last.is_empty() { 1 } else { 2 };
    assert_eq!(index_builds(&masked), builds, "{what}, WHERE {filter}");
    assert_eq!(index_builds(&own), 1, "{what}, WHERE {filter}");
}

/// Keeps about 40% and not the first rows; 95%; 25%; 6%; all; none; all but the
/// first hundredth.
const FILTERS: &[&str] = &[
    "part >= 30 AND w > 40",
    "w < 95",
    "w < 25",
    "w < 6",
    "w >= 0",
    "w < 0",
    "src IS NOT NULL AND part <> 0",
];

const SMALL: Edges = Edges {
    rows: 600,
    nodes: 150,
    strings: false,
    both_ways: false,
    nulls: false,
};

fn file(dir: &tempfile::TempDir) -> PathBuf {
    dir.path().join("edges.parquet")
}

#[tokio::test(flavor = "multi_thread")]
async fn small_graphs_match_their_own_index() {
    let queries = [COVERED, ALL_PAIRS].concat();
    for (i, what) in ["directed", "undirected", "string ids", "null ends"]
        .into_iter()
        .enumerate()
    {
        let dir = tempfile::tempdir().unwrap();
        let edges = Edges {
            both_ways: i == 1,
            strings: i == 2,
            nulls: i == 3,
            ..SMALL
        };
        write(&file(&dir), edges, 11 + i as u64);
        for filter in FILTERS {
            check(&file(&dir), filter, &queries, what).await;
        }
    }
}

/// Large enough that both indexes are relabelled by in-degree (each by its
/// own) and that a build interns its rows in several chunks.
#[tokio::test(flavor = "multi_thread")]
async fn relabelled_graphs_match_their_own_index() {
    for (i, what) in ["directed", "undirected", "string ids and null ends"]
        .into_iter()
        .enumerate()
    {
        let dir = tempfile::tempdir().unwrap();
        let edges = Edges {
            rows: 400_000,
            nodes: 60_000,
            both_ways: i == 1,
            strings: i == 2,
            nulls: i == 2,
        };
        write(&file(&dir), edges, 5 + i as u64);
        for filter in ["part >= 30 AND w > 40", "w < 90", "w < 25", "w < 5"] {
            check(&file(&dir), filter, COVERED, what).await;
        }
    }
}

/// A call that is not covered builds the subgraph's own index, and every call
/// after it uses that one.
#[tokio::test(flavor = "multi_thread")]
async fn other_calls_build_the_subgraphs_own_index() {
    let dir = tempfile::tempdir().unwrap();
    write(&file(&dir), SMALL, 3);
    let filter = "part >= 30 AND w > 40";
    let own = session(&file(&dir), filter).await;
    run(&own, "SET ursa.subgraph_mask = false").await;
    for query in NOT_COVERED {
        let sql = query.replace("{g}", "sub");
        let ctx = session(&file(&dir), filter).await;
        run(&ctx, "SELECT * FROM degree(g)").await;
        run(&ctx, "SELECT * FROM degree(sub)").await;
        assert_eq!(index_builds(&ctx), 1, "{sql}");
        assert_eq!(run(&own, &sql).await, run(&ctx, &sql).await, "{sql}");
        assert_eq!(index_builds(&ctx), 2, "{sql}");
        run(&ctx, "SELECT * FROM degree(sub)").await;
        assert_eq!(index_builds(&ctx), 2, "{sql}");
    }
}

/// With no index of the parent's, the subgraph gets its own: the parent's is
/// not built for it.
#[tokio::test(flavor = "multi_thread")]
async fn the_parents_index_is_not_built_for_a_subgraph() {
    let dir = tempfile::tempdir().unwrap();
    write(&file(&dir), SMALL, 3);
    let ctx = session(&file(&dir), "w > 40").await;
    let first = run(&ctx, "SELECT * FROM degree(sub)").await;
    assert_eq!(index_builds(&ctx), 1);
    run(&ctx, "SELECT * FROM degree(g)").await;
    assert_eq!(index_builds(&ctx), 2);
    assert_eq!(run(&ctx, "SELECT * FROM degree(sub)").await, first);
    assert_eq!(index_builds(&ctx), 2);
}

/// Which plans are a filter over the parent's.
#[tokio::test(flavor = "multi_thread")]
async fn plans_that_are_and_are_not_subgraphs() {
    let dir = tempfile::tempdir().unwrap();
    write(&file(&dir), SMALL, 3);
    let from = format!("'{}'", file(&dir).display());
    let subgraphs = [
        "SELECT * FROM edges WHERE w > 40".to_string(),
        "SELECT src, dst, w FROM edges WHERE w > 40".into(),
        "SELECT * FROM (SELECT * FROM edges WHERE w > 40) AS strong WHERE part > 10".into(),
        "SELECT * FROM kept WHERE part > 10".into(),
        "SELECT e.src, e.dst, e.w * 2 AS w FROM edges AS e WHERE e.w * 2 > 80 OR e.part = 3".into(),
        "WITH strong AS (SELECT * FROM edges WHERE w > 40) SELECT * FROM strong".into(),
        // The file itself, not the view the parent is over.
        format!("SELECT * FROM {from} WHERE w > 40"),
    ];
    let others = [
        "SELECT * FROM edges WHERE w > 40 LIMIT 100",
        "SELECT * FROM edges WHERE w > (SELECT avg(w) FROM edges)",
        "SELECT * FROM edges WHERE src IN (SELECT dst FROM edges)",
        "SELECT DISTINCT src, dst, w FROM edges WHERE w > 40",
        "SELECT * FROM edges WHERE w > 90 UNION ALL SELECT * FROM edges WHERE w < 10",
        "SELECT src, dst + 1 AS dst, w FROM edges WHERE w > 40",
        "SELECT dst AS src, src AS dst, w FROM edges WHERE w > 40",
    ];
    let query = "SELECT * FROM algorithms(v, degree(), s => strength(weight => w))";
    let cases = subgraphs
        .iter()
        .map(|s| (s.as_str(), 1))
        .chain(others.into_iter().map(|s| (s, 2)));
    for (view, builds) in cases {
        let mut results = Vec::new();
        for mask in [true, false] {
            let ctx = session(&file(&dir), "w > 40").await;
            run(&ctx, &format!("SET ursa.subgraph_mask = {mask}")).await;
            run(&ctx, &format!("CREATE VIEW v AS {view}")).await;
            put(&ctx, "v", "v", None);
            run(&ctx, "SELECT * FROM degree(g)").await;
            results.push(run(&ctx, query).await);
            let expected = if mask { builds } else { 2 };
            assert_eq!(index_builds(&ctx), expected, "{view} (mask {mask})");
        }
        assert_eq!(results[0], results[1], "{view}");
    }
}

/// With a vertex table the nodes are its keys, in both graphs: a node the
/// filter leaves with no edge stays, and so do edges to no key dropped.
#[tokio::test(flavor = "multi_thread")]
async fn a_vertex_tables_nodes_stay() {
    let dir = tempfile::tempdir().unwrap();
    write(
        &file(&dir),
        Edges {
            nulls: true,
            ..SMALL
        },
        3,
    );
    // Keys in an order of their own: some on no edge, and not every
    // end of an edge.
    let csv = dir.path().join("nodes.csv");
    let ids: Vec<String> = (0..140).rev().map(|i| (i * 7 + 3).to_string()).collect();
    std::fs::write(&csv, format!("id\n{}\n9999\n", ids.join("\n"))).unwrap();
    let queries = [COVERED, ALL_PAIRS].concat();
    for filter in FILTERS {
        let mut sessions = Vec::new();
        for mask in [true, false] {
            let ctx = session(&file(&dir), filter).await;
            run(&ctx, &format!("SET ursa.subgraph_mask = {mask}")).await;
            run(
                &ctx,
                &format!("CREATE VIEW nodes AS SELECT * FROM '{}'", csv.display()),
            )
            .await;
            put(&ctx, "g", "edges", Some("nodes"));
            put(&ctx, "sub", "kept", Some("nodes"));
            run(&ctx, "SELECT * FROM degree(g)").await;
            sessions.push(ctx);
        }
        let few = percent_kept(&sessions[0]).await < 20.0;
        let (last, first): (Vec<&str>, Vec<&str>) =
            queries.iter().partition(|q| few && reads_more(q));
        for query in first.iter().chain(&last) {
            let sql = query.replace("{g}", "sub");
            let (a, b) = (run(&sessions[0], &sql).await, run(&sessions[1], &sql).await);
            assert_eq!(a, b, "WHERE {filter}: {sql}");
            if !few || !reads_more(query) {
                assert_eq!(index_builds(&sessions[0]), 1, "WHERE {filter}: {sql}");
            }
        }
        assert_eq!(index_builds(&sessions[1]), 2, "WHERE {filter}");
        // A graph with the same edges and no vertex table is not its parent.
        let builds = index_builds(&sessions[0]);
        put(&sessions[0], "bare", "kept", None);
        run(&sessions[0], "SELECT * FROM degree(bare)").await;
        assert_eq!(index_builds(&sessions[0]), builds + 1, "WHERE {filter}");
    }
}

/// A rewritten file is a new parent and a new mask.
#[tokio::test(flavor = "multi_thread")]
async fn a_changed_file_is_masked_afresh() {
    let dir = tempfile::tempdir().unwrap();
    write(&file(&dir), SMALL, 3);
    let filter = "part >= 30 AND w > 40";
    let ctx = session(&file(&dir), filter).await;
    let sql = "SELECT * FROM algorithms(sub, degree(), s => strength(weight => w))";
    run(&ctx, "SELECT * FROM degree(g)").await;
    let before = run(&ctx, sql).await;
    assert_eq!(index_builds(&ctx), 1);

    write(&file(&dir), Edges { rows: 700, ..SMALL }, 4);
    // The parent's index is of the old file: the subgraph gets its own.
    let after = run(&ctx, sql).await;
    assert_eq!(index_builds(&ctx), 2);
    assert_ne!(before, after);
    let own = session(&file(&dir), filter).await;
    assert_eq!(run(&own, sql).await, after);

    write(&file(&dir), Edges { rows: 650, ..SMALL }, 5);
    run(&ctx, "SELECT * FROM degree(g)").await;
    assert_eq!(index_builds(&ctx), 3);
    let masked = run(&ctx, sql).await;
    assert_eq!(index_builds(&ctx), 3);
    let own = session(&file(&dir), filter).await;
    assert_eq!(run(&own, sql).await, masked);
}

/// The compressed layout sorts a node's edges by the neighbour's number, so
/// a sum of weights is not covered there; a count is.
#[tokio::test(flavor = "multi_thread")]
async fn the_compressed_layout_masks_counts_only() {
    let dir = tempfile::tempdir().unwrap();
    let edges = Edges {
        rows: 100_000,
        nodes: 9_000,
        ..SMALL
    };
    write(&file(&dir), edges, 3);
    let own = session(&file(&dir), "w > 40").await;
    run(&own, "SET ursa.subgraph_mask = false").await;
    let masked = session(&file(&dir), "w > 40").await;
    for ctx in [&own, &masked] {
        run(ctx, "SET ursa.index_layout = 'compressed'").await;
    }
    run(&masked, "SELECT * FROM degree(g)").await;
    for query in COVERED.iter().filter(|q| !q.contains("weight")) {
        let sql = query.replace("{g}", "sub");
        assert_eq!(run(&own, &sql).await, run(&masked, &sql).await, "{sql}");
    }
    assert_eq!(index_builds(&masked), 1);
    let sql = "SELECT * FROM strength(sub, weight => w)";
    assert_eq!(run(&own, sql).await, run(&masked, sql).await);
    assert_eq!(index_builds(&masked), 2);
}

/// A bad weight on a dropped row is not the subgraph's; one on a kept row is
/// an error, the same either way.
#[tokio::test(flavor = "multi_thread")]
async fn weights_are_the_kept_rows_alone() {
    let dir = tempfile::tempdir().unwrap();
    write(&file(&dir), SMALL, 3);
    let ctx = session(&file(&dir), "w > 40").await;
    run(&ctx, "SELECT * FROM degree(g)").await;
    run(&ctx, "SELECT * FROM strength(sub, weight => w - 40)").await;
    assert_eq!(index_builds(&ctx), 1);
    let bad = "SELECT * FROM strength(sub, weight => w - 50)";
    let error = ctx.sql(bad).await.unwrap().collect().await.unwrap_err();
    let own = session(&file(&dir), "w > 40").await;
    run(&own, "SET ursa.subgraph_mask = false").await;
    let expected = own.sql(bad).await.unwrap().collect().await.unwrap_err();
    assert_eq!(user_message(&error), user_message(&expected));
}

/// Two subgraphs of one parent share its cache of weights, and neither reads
/// the other's, whichever ran last.
#[tokio::test(flavor = "multi_thread")]
async fn subgraphs_of_one_parent_keep_their_own_weights() {
    let dir = tempfile::tempdir().unwrap();
    write(&file(&dir), SMALL, 3);
    let own = session(&file(&dir), "w > 40").await;
    run(&own, "SET ursa.subgraph_mask = false").await;
    let masked = session(&file(&dir), "w > 40").await;
    run(&masked, "SELECT * FROM degree(g)").await;
    for ctx in [&own, &masked] {
        run(ctx, "CREATE VIEW fewer AS SELECT * FROM edges WHERE w > 60").await;
        put(ctx, "fewer", "fewer", None);
    }
    for graph in ["sub", "fewer", "sub", "fewer"] {
        for weight in ["w", "w * 0.37"] {
            let sql = format!("SELECT * FROM strength({graph}, weight => {weight})");
            assert_eq!(run(&own, &sql).await, run(&masked, &sql).await, "{sql}");
        }
    }
    assert_eq!(index_builds(&masked), 1);
}

/// A subgraph whose edges run the other way is not of the parent's
/// orientation, whichever of the two is held.
#[tokio::test(flavor = "multi_thread")]
async fn a_reversed_subgraph_keeps_its_direction() {
    let dir = tempfile::tempdir().unwrap();
    write(&file(&dir), SMALL, 3);
    let reversed = |ctx: &SessionContext| {
        for (graph, table) in [("back", "kept"), ("g_back", "edges")] {
            registry_of(ctx).put(GraphDef {
                name: graph.into(),
                edges: EdgeTable::new(TableReference::bare(table), "dst", "src"),
                vertices: None,
            });
        }
    };
    let own = session(&file(&dir), "w > 40").await;
    run(&own, "SET ursa.subgraph_mask = false").await;
    reversed(&own);
    for parent in ["g", "g_back"] {
        for graph in ["sub", "back"] {
            let ctx = session(&file(&dir), "w > 40").await;
            reversed(&ctx);
            run(&ctx, &format!("SELECT * FROM degree({parent})")).await;
            let what = format!("{graph} with {parent} held");
            for query in ["SELECT * FROM degree({g})", "SELECT * FROM bridges({g})"] {
                let sql = query.replace("{g}", graph);
                assert_eq!(run(&own, &sql).await, run(&ctx, &sql).await, "{what}");
            }
            let same_way = (parent == "g_back") == (graph == "back");
            assert_eq!(index_builds(&ctx), if same_way { 1 } else { 2 }, "{what}");
        }
    }
}
