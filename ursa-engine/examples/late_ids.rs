//! How long `ORDER BY … LIMIT k` over an algorithm result takes with its ids
//! read only for the rows kept (URSA-98), and without.
//!
//! Writes a synthetic edge list of `NODES` nodes (four edges a node, integer
//! or string ids), builds its index, then times top-10 queries in a session
//! with the rewrite and in the same session without it (the `late_ids` rule
//! left out), median of three runs each, and the peak RSS a query adds above
//! what the process held before it (Linux).
//!
//! ```sh
//! cargo run --release -p ursa-engine --example late_ids -- [NODES] [DIR]
//! ```
//!
//! `NODES` defaults to 4 million; `DIR` (default: a temporary directory)
//! keeps the files between runs.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use datafusion::common::TableReference;
use datafusion::execution::SessionStateBuilder;
use datafusion::prelude::{SessionConfig, SessionContext};
use ursa_engine::graph::{registry_of, EdgeTable, GraphDef};

const RUNS: usize = 3;

async fn run(ctx: &SessionContext, sql: &str) -> Duration {
    let started = Instant::now();
    ctx.sql(sql).await.unwrap().collect().await.unwrap();
    started.elapsed()
}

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

fn without_rewrite(ctx: &SessionContext) -> SessionContext {
    let state = ctx.state();
    let rules = state
        .physical_optimizers()
        .iter()
        .filter(|rule| rule.name() != "late_ids")
        .cloned()
        .collect();
    SessionContext::new_with_state(
        SessionStateBuilder::new_from_existing(state)
            .with_physical_optimizer_rules(rules)
            .build(),
    )
}

async fn write_edges(file: &Path, nodes: u64, strings: bool) {
    if file.exists() {
        return;
    }
    let id = |e: String| match strings {
        true => format!("'user-' || CAST({e} AS VARCHAR)"),
        false => e,
    };
    let edges = nodes * 4;
    let sql = format!(
        "COPY (SELECT {} AS s, {} AS d FROM generate_series(0, {}) ORDER BY value) TO '{}'",
        id(format!("(value * 7919) % {nodes}")),
        id(format!("(value * 104729 + 13) % {nodes}")),
        edges - 1,
        file.display()
    );
    let started = Instant::now();
    run(&SessionContext::new(), &sql).await;
    println!(
        "wrote {edges} edges to {} in {:.1} s",
        file.display(),
        started.elapsed().as_secs_f64()
    );
}

fn median(mut times: Vec<Duration>) -> Duration {
    times.sort();
    times[times.len() / 2]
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
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    println!("{cores} cores; {nodes} nodes; median of {RUNS} runs");
    for strings in [false, true] {
        let kind = if strings { "string" } else { "integer" };
        let file = dir.join(format!("late_ids_{kind}_{nodes}.parquet"));
        write_edges(&file, nodes, strings).await;
        let late = ursa_engine::new_session_with_config(SessionConfig::new());
        run(
            &late,
            &format!("CREATE VIEW e AS SELECT * FROM '{}'", file.display()),
        )
        .await;
        registry_of(&late).put(GraphDef {
            name: "g".into(),
            edges: EdgeTable::new(TableReference::bare("e"), "s", "d"),
            vertices: None,
        });
        let started = Instant::now();
        run(&late, "SELECT count(*) FROM degree(g)").await;
        println!(
            "\n{kind} ids: index built in {:.1} s",
            started.elapsed().as_secs_f64()
        );
        let plain = without_rewrite(&late);
        for sql in [
            "SELECT * FROM pagerank(g) ORDER BY pagerank DESC LIMIT 10",
            "SELECT * FROM degree(g) ORDER BY degree DESC LIMIT 10",
            "SELECT * FROM degree(g) LIMIT 10",
        ] {
            println!("{sql}");
            for (name, ctx) in [
                ("before (ids for every node)", &plain),
                ("after (late ids)", &late),
            ] {
                run(ctx, sql).await; // warm
                let mut times = Vec::new();
                let mut peaks = Vec::new();
                for _ in 0..RUNS {
                    reset_peak();
                    let rss = status_kib("VmRSS:");
                    times.push(run(ctx, sql).await);
                    if let (Some(rss), Some(peak)) = (rss, status_kib("VmHWM:")) {
                        peaks.push(peak.saturating_sub(rss));
                    }
                }
                peaks.sort();
                let peak = peaks
                    .get(peaks.len() / 2)
                    .map_or("?".into(), |p| format!("{:.0} MiB", *p as f64 / 1024.0));
                println!(
                    "  {name:28} {:>8.3} s, peak RSS above the process's before: {peak}",
                    median(times).as_secs_f64()
                );
            }
        }
    }
}
