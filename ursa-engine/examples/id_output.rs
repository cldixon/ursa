//! What node ids as views or dictionary keys over the id store cost against
//! copied strings (`ursa.id_output`, URSA-78 spike).
//!
//! Writes a synthetic graph of `NODES` nodes with 32-byte string ids shaped
//! like Bluesky's (`did:plc:` and 24 letters), four edges out of each node to
//! nodes spread by a multiplicative hash, and a node
//! table of the same ids with one number each, defines it as a property
//! graph, builds its index, then runs each query under each `ursa.id_output`
//! ('utf8', 'view', 'dictionary'), the modes interleaved, for `ROUNDS`
//! rounds. Each run prints its wall time, the peak RSS it added above what
//! the process held before it (Linux; noisy, as the allocator keeps freed
//! memory), the bytes the collected result holds beside the index's id store
//! (each buffer counted once, however many batches share it), the type of its id column, and whether
//! that column still points into the index's id store or holds a copy. A
//! run that takes longer than `TIMEOUT` seconds is given up. `ID_OUTPUT_QUERIES`
//! (names, comma-separated) runs only those queries; `ID_OUTPUT_EXPLAIN` prints
//! their plans instead; `ID_OUTPUT_SKIP` (`query:mode`, comma-separated)
//! leaves those runs out (a full sort of a dictionary column holds many
//! copies of the dictionary: leave it out on a large graph);
//! `ID_OUTPUT_MEMORY_LIMIT` (as `2G`) runs under that
//! `datafusion.runtime.memory_limit`. The id store is found from the `full`
//! query's result, so keep `full` in `ID_OUTPUT_QUERIES`.
//!
//! ```sh
//! cargo run --release -p ursa-engine --example id_output -- [NODES] [DIR] [ROUNDS] [TIMEOUT]
//! ```
//!
//! `NODES` defaults to 4 million, `ROUNDS` to 3, `TIMEOUT` to 120; `DIR`
//! (default: a temporary directory) keeps the files between runs.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use datafusion::arrow::array::{Array, ArrayData, AsArray};
use datafusion::arrow::datatypes::DataType;
use datafusion::arrow::record_batch::RecordBatch;
use datafusion::common::TableReference;
use datafusion::prelude::{SessionConfig, SessionContext};
use ursa_engine::graph::{create_graph, EdgeTable, GraphDef, VertexTable};

const MODES: [&str; 3] = ["utf8", "view", "dictionary"];

/// A field of `/proc/self/status`, in KiB.
fn status_kib(field: &str) -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with(field))?;
    line.split_whitespace().nth(1)?.parse().ok()
}

/// Resets the peak RSS to the current RSS (Linux).
fn reset_peak() {
    let _ = std::fs::write("/proc/self/clear_refs", "5");
}

async fn run(ctx: &SessionContext, sql: &str) -> datafusion::error::Result<Vec<RecordBatch>> {
    ctx.sql(sql).await?.collect().await
}

/// Every buffer of `data` and its children, by the address and size of the
/// allocation it is a slice of.
fn buffers(data: &ArrayData, out: &mut Vec<(usize, usize)>) {
    for b in data.buffers() {
        out.push((b.data_ptr().as_ptr() as usize, b.capacity()));
    }
    if let Some(nulls) = data.nulls() {
        let b = nulls.buffer();
        out.push((b.data_ptr().as_ptr() as usize, b.capacity()));
    }
    for child in data.child_data() {
        buffers(child, out);
    }
}

/// The bytes `batches` hold, each buffer counted once, but for the
/// allocation `store` (the index's id store, which the index holds anyway).
fn retained(batches: &[RecordBatch], store: Option<usize>) -> usize {
    let mut all = Vec::new();
    for b in batches {
        for c in b.columns() {
            buffers(&c.to_data(), &mut all);
        }
    }
    let mut seen = HashSet::new();
    all.into_iter()
        .filter(|&(p, _)| seen.insert(p) && Some(p) != store)
        .map(|(_, n)| n)
        .sum()
}

/// The allocations that may hold the id store's bytes in an id column of
/// `data`: a view column's data buffers, a dictionary's values' bytes (of a
/// list of either, its items').
fn store_buffers(data: &ArrayData) -> Vec<usize> {
    let ptr = |b: &datafusion::arrow::buffer::Buffer| b.data_ptr().as_ptr() as usize;
    match data.data_type() {
        DataType::Utf8View => data.buffers().iter().skip(1).map(ptr).collect(),
        DataType::Dictionary(..) => data.child_data()[0]
            .buffers()
            .get(1)
            .map(ptr)
            .into_iter()
            .collect(),
        DataType::List(_) => store_buffers(&data.child_data()[0]),
        _ => Vec::new(),
    }
}

/// The distinct dictionaries of a dictionary column over `batches`, and the
/// most values one has.
fn dictionaries(batches: &[RecordBatch], i: usize) -> (usize, usize) {
    let mut seen = HashSet::new();
    let mut most = 0;
    for b in batches {
        if let Some(d) = b.column(i).as_any_dictionary_opt() {
            seen.insert(d.values().to_data().buffers()[1].data_ptr().as_ptr() as usize);
            most = most.max(d.values().len());
        }
    }
    (seen.len(), most)
}

/// The type of the first id-like column of `batches` (named `id`, `b` or
/// `vs`), and whether its buffers include `store`.
fn id_column(batches: &[RecordBatch], store: Option<usize>) -> (String, &'static str) {
    let Some(first) = batches.iter().find(|b| b.num_rows() > 0) else {
        return ("-".into(), "-");
    };
    let schema = first.schema();
    let Some(i) = ["vs", "id", "b"]
        .iter()
        .find_map(|n| schema.index_of(n).ok())
    else {
        return ("-".into(), "-");
    };
    let mut ty = schema.field(i).data_type().to_string();
    if let (n @ 1.., most) = dictionaries(batches, i) {
        ty = format!("{ty}, {n} dictionaries of up to {most} values");
    }
    let shares = match store {
        Some(s) if store_buffers(&first.column(i).to_data()).contains(&s) => "shared",
        _ => "copied",
    };
    (ty, shares)
}

async fn setup(dir: &Path, nodes: u64) -> SessionContext {
    let edges = dir.join(format!("id_output_edges_{nodes}.parquet"));
    let vertices = dir.join(format!("id_output_nodes_{nodes}.parquet"));
    let id = |e: &str| format!("'did:plc:' || substr(md5(CAST({e} AS VARCHAR)), 1, 24)");
    let plain = SessionContext::new();
    if !vertices.exists() {
        let started = Instant::now();
        run(
            &plain,
            &format!(
                "COPY (SELECT {} AS id, value AS attr FROM generate_series(0, {}) ORDER BY value) \
                 TO '{}'",
                id("value"),
                nodes - 1,
                vertices.display()
            ),
        )
        .await
        .unwrap();
        println!(
            "wrote {nodes} nodes in {:.1} s",
            started.elapsed().as_secs_f64()
        );
    }
    if !edges.exists() {
        let started = Instant::now();
        run(
            &plain,
            &format!(
                "COPY (SELECT {} AS s, {} AS d FROM generate_series(0, {}) ORDER BY value) TO '{}'",
                id(&format!("value % {nodes}")),
                id(&format!("(value * 2654435761) % 4294967291 % {nodes}")),
                4 * nodes - 1,
                edges.display()
            ),
        )
        .await
        .unwrap();
        println!(
            "wrote {} edges in {:.1} s",
            4 * nodes,
            started.elapsed().as_secs_f64()
        );
    }
    let ctx = ursa_engine::new_session_with_config(SessionConfig::new());
    for sql in [
        format!("CREATE VIEW e AS SELECT * FROM '{}'", edges.display()),
        format!(
            "CREATE VIEW nodes AS SELECT * FROM '{}'",
            vertices.display()
        ),
    ] {
        run(&ctx, &sql).await.unwrap();
    }
    let graph = GraphDef {
        name: "g".into(),
        edges: EdgeTable::new(TableReference::bare("e"), "s", "d"),
        vertices: Some(VertexTable::new(TableReference::bare("nodes"), "id")),
    };
    create_graph(&ctx, graph, false, false).await.unwrap();
    let started = Instant::now();
    run(&ctx, "SELECT count(*) FROM degree(g)").await.unwrap();
    println!("index built in {:.1} s", started.elapsed().as_secs_f64());
    ctx
}

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let nodes: u64 = args
        .next()
        .map(|a| a.parse().expect("NODES is a number"))
        .unwrap_or(4_000_000);
    let temp = tempfile::tempdir().unwrap();
    let dir = args.next().map(PathBuf::from).unwrap_or(temp.path().into());
    let rounds: usize = args.next().map_or(3, |a| a.parse().expect("ROUNDS"));
    let timeout = Duration::from_secs(args.next().map_or(120, |a| a.parse().expect("TIMEOUT")));
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    println!(
        "{cores} cores; {nodes} nodes, {} edges; {rounds} rounds",
        4 * nodes
    );
    let ctx = setup(&dir, nodes).await;
    if let Ok(limit) = std::env::var("ID_OUTPUT_MEMORY_LIMIT") {
        run(
            &ctx,
            &format!("SET datafusion.runtime.memory_limit = '{limit}'"),
        )
        .await
        .unwrap();
        println!("memory limit {limit}");
    }
    // A node with paths to most others: the one of highest degree.
    let start = run(
        &ctx,
        "SELECT id FROM degree(g) ORDER BY degree DESC LIMIT 1",
    )
    .await
    .unwrap();
    let start = start[0].column(0).as_string::<i32>().value(0).to_string();
    // A score above the mean: the filter keeps a share of the rows.
    let keep = run(&ctx, "SELECT avg(pagerank) FROM pagerank(g)")
        .await
        .unwrap();
    let keep = keep[0]
        .column(0)
        .as_primitive::<datafusion::arrow::datatypes::Float64Type>()
        .value(0);
    let out = |ext: &str| {
        dir.join(format!("id_output_out.{ext}"))
            .display()
            .to_string()
    };
    let mut queries: Vec<(&str, String)> = vec![
        ("full", "SELECT * FROM pagerank(g)".into()),
        ("count", "SELECT count(*) FROM pagerank(g)".into()),
        // An algorithm that costs little beside its id column.
        ("degree", "SELECT * FROM degree(g)".into()),
        (
            "topk",
            "SELECT * FROM pagerank(g) ORDER BY pagerank DESC LIMIT 10".into(),
        ),
        (
            "sort",
            "SELECT * FROM pagerank(g) ORDER BY pagerank DESC".into(),
        ),
        (
            "filter",
            format!("SELECT * FROM pagerank(g) WHERE pagerank > {keep}"),
        ),
        (
            "like",
            "SELECT count(*) FROM pagerank(g) WHERE id LIKE 'did:plc:a%'".into(),
        ),
        ("group", "SELECT count(DISTINCT id) FROM pagerank(g)".into()),
        (
            "join",
            "SELECT p.id, p.pagerank, n.attr FROM pagerank(g) p JOIN nodes n ON p.id = n.id".into(),
        ),
        (
            "parquet",
            format!("COPY (SELECT * FROM pagerank(g)) TO '{}'", out("parquet")),
        ),
        (
            "csv",
            format!("COPY (SELECT * FROM pagerank(g)) TO '{}'", out("csv")),
        ),
        (
            "path",
            format!(
                "SELECT * FROM graph_table('g MATCH p = ANY SHORTEST (a WHERE a.id = ''{start}'')\
                 -[e]->*(b) COLUMNS (b.id AS b, vertices(p) AS vs)')"
            ),
        ),
    ];
    if let Ok(only) = std::env::var("ID_OUTPUT_QUERIES") {
        let only: Vec<&str> = only.split(',').collect();
        queries.retain(|(name, _)| only.contains(name));
    }
    if std::env::var("ID_OUTPUT_EXPLAIN").is_ok() {
        for (name, sql) in &queries {
            let plan = run(&ctx, &format!("EXPLAIN {sql}")).await.unwrap();
            let plan = datafusion::arrow::util::pretty::pretty_format_batches(&plan).unwrap();
            println!("{name}:\n{plan}");
        }
        return;
    }
    let skip: Vec<String> = std::env::var("ID_OUTPUT_SKIP")
        .map(|s| s.split(',').map(String::from).collect())
        .unwrap_or_default();
    // Per query and mode: times (s), peaks (MiB), and the last run's notes.
    let mut times: BTreeMap<(usize, usize), Vec<f64>> = BTreeMap::new();
    let mut peaks: BTreeMap<(usize, usize), Vec<f64>> = BTreeMap::new();
    let mut notes: BTreeMap<(usize, usize), String> = BTreeMap::new();
    let mut stores: [Option<usize>; 3] = [None; 3];
    // The output files of each mode, for a check that they hold the same.
    for round in 0..rounds {
        for (q, (name, sql)) in queries.iter().enumerate() {
            for (m, mode) in MODES.iter().enumerate() {
                if skip.contains(&format!("{name}:{mode}")) {
                    continue;
                }
                run(&ctx, &format!("SET ursa.id_output = '{mode}'"))
                    .await
                    .unwrap();
                reset_peak();
                let rss = status_kib("VmRSS:");
                let started = Instant::now();
                let result = tokio::time::timeout(timeout, run(&ctx, sql)).await;
                let elapsed = started.elapsed().as_secs_f64();
                let peak = match (rss, status_kib("VmHWM:")) {
                    (Some(rss), Some(peak)) => peak.saturating_sub(rss) as f64 / 1024.0,
                    _ => f64::NAN,
                };
                let note = match result {
                    Err(_) => format!("gave up after {} s", timeout.as_secs()),
                    Ok(Err(e)) => format!("error: {e}"),
                    Ok(Ok(batches)) => {
                        if *name == "full" {
                            stores[m] = batches
                                .iter()
                                .find(|b| b.num_rows() > 0)
                                .and_then(|b| store_buffers(&b.column(0).to_data()).pop());
                        }
                        let rows: usize = batches.iter().map(|b| b.num_rows()).sum();
                        let (ty, shares) = id_column(&batches, stores[m]);
                        format!(
                            "{rows} rows, result holds {:.1} MiB beside the id store, id {ty} \
                             ({shares})",
                            retained(&batches, stores[m]) as f64 / (1 << 20) as f64
                        )
                    }
                };
                println!(
                    "round {round} {name:8} {mode:10} {elapsed:8.3} s  peak +{peak:6.0} MiB  {note}"
                );
                times.entry((q, m)).or_default().push(elapsed);
                peaks.entry((q, m)).or_default().push(peak);
                notes.insert((q, m), note);
            }
        }
    }
    let median = |v: &Vec<f64>| {
        let mut v = v.clone();
        v.sort_by(|a, b| a.total_cmp(b));
        v[v.len() / 2]
    };
    println!("\nmedian of {rounds} rounds: time (s) / peak RSS added (MiB)");
    println!(
        "{:8} {:>20} {:>20} {:>20}",
        "query", MODES[0], MODES[1], MODES[2]
    );
    for (q, (name, _)) in queries.iter().enumerate() {
        let cell = |m: usize| match (times.get(&(q, m)), peaks.get(&(q, m))) {
            (Some(t), Some(p)) => format!("{:.3} / {:.0}", median(t), median(p)),
            _ => "skipped".into(),
        };
        println!("{name:8} {:>20} {:>20} {:>20}", cell(0), cell(1), cell(2));
    }
    println!();
    for (q, (name, _)) in queries.iter().enumerate() {
        for (m, mode) in MODES.iter().enumerate() {
            if let Some(note) = notes.get(&(q, m)) {
                println!("{name:8} {mode:10} {note}");
            }
        }
    }
}
