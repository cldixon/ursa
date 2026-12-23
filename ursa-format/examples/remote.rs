//! Reads over a real network: the same cold reads `measure.rs` counts, timed
//! against files in an object store or behind an HTTP server.
//!
//! ```bash
//! # 1. Build the files and the seeds (see the README for the Bluesky graph).
//! cargo run --release -p ursa-format --example measure -- \
//!     --nodes 2000000 --main-only --write-dir /tmp/ugi
//! # 2. Put base.ugi and delta-*.ugi somewhere: S3, R2, any HTTP server.
//! # 3. Read them.
//! cargo run --release -p ursa-format --features remote --example remote -- \
//!     --url s3://bucket/prefix --seeds /tmp/ugi/seeds.json --out results.json
//! ```
//!
//! `--url` may also be a local directory: the files are then read from
//! memory, which checks that the counts match the network run exactly.
//!
//! For each kind of read it reports, over cold reads (the cache dropped to
//! the open and the hot prefix before each): rounds, requests and bytes as
//! `measure.rs` does, and the wall-clock milliseconds. It also measures the
//! link itself (a 1-byte read, and one of 32 KiB and of 1 MiB) and prints
//! what the link model of `measure.rs` would have predicted from that.

use std::time::Instant;

use serde_json::{json, Value};
use ursa_format::io::{MemSource, RangeSource, Session, Step};
use ursa_format::keys::KeyRef;
use ursa_format::remote::RemoteSource;
use ursa_format::segment::{OpenOptions, Segment};
use ursa_format::view::{Direction, OneHopQuery, View};

const KIB: f64 = 1024.0;

macro_rules! ready {
    ($e:expr) => {
        match $e {
            Some(v) => v,
            None => return Ok(Step::Pending),
        }
    };
}

fn pct(v: &[f64], q: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let mut v = v.to_vec();
    v.sort_by(f64::total_cmp);
    v[((v.len() - 1) as f64 * q / 100.0).round() as usize]
}

/// One file to read: from the network, or (for a local directory) memory.
fn source(base: &str, name: &str) -> Box<dyn RangeSource> {
    if base.contains("://") {
        let url = format!("{}/{name}", base.trim_end_matches('/'));
        Box::new(RemoteSource::open(&url).unwrap_or_else(|e| panic!("{url}: {e}")))
    } else {
        let bytes = std::fs::read(std::path::Path::new(base).join(name)).unwrap();
        Box::new(MemSource::new(bytes))
    }
}

/// Cold reads: rounds, requests, KiB and wall-clock milliseconds.
fn measure(session: &Session, n: usize, mut read: impl FnMut(usize)) -> Value {
    let (mut rounds, mut requests, mut kib, mut ms) = (vec![], vec![], vec![], vec![]);
    for i in 0..n {
        session.drop_cache();
        let before = session.stats();
        let t = Instant::now();
        read(i);
        ms.push(t.elapsed().as_secs_f64() * 1e3);
        let d = session.stats().since(&before);
        rounds.push(d.rounds as f64);
        requests.push(d.requests as f64);
        kib.push(d.bytes as f64 / KIB);
    }
    let mean = ms.iter().sum::<f64>() / ms.len().max(1) as f64;
    json!({
        "n": n,
        "rounds_p50": pct(&rounds, 50.0), "rounds_max": pct(&rounds, 100.0),
        "requests_p50": pct(&requests, 50.0), "requests_p90": pct(&requests, 90.0),
        "kib_p50": pct(&kib, 50.0), "kib_p90": pct(&kib, 90.0),
        "ms_p50": pct(&ms, 50.0), "ms_p90": pct(&ms, 90.0), "ms_p99": pct(&ms, 99.0),
        "ms_mean": mean,
    })
}

/// The link: repeated single reads of `size` bytes at spread offsets.
fn probe(src: &dyn RangeSource, len: u64, size: u64, n: usize) -> Value {
    let mut ms = Vec::new();
    for i in 0..n as u64 {
        let start = (i * 7_919 * 65_536) % len.saturating_sub(size).max(1);
        let t = Instant::now();
        let range = start..start + size;
        src.read_ranges(std::slice::from_ref(&range)).unwrap();
        ms.push(t.elapsed().as_secs_f64() * 1e3);
    }
    json!({"bytes": size, "ms_p50": pct(&ms, 50.0), "ms_p90": pct(&ms, 90.0)})
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let arg = |name: &str, default: &str| -> String {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1).cloned())
            .unwrap_or_else(|| default.to_string())
    };
    let url = arg("--url", "");
    assert!(!url.is_empty(), "--url is required");
    let seeds: Value =
        serde_json::from_str(&std::fs::read_to_string(arg("--seeds", "seeds.json")).unwrap())
            .unwrap();
    let queries: usize = arg("--queries", "200").parse().unwrap();
    let max_deltas: usize = arg("--deltas", "8").parse().unwrap();
    let out_path = arg("--out", "");
    let remote = url.contains("://");
    let ints = |k: &str| -> Vec<i64> {
        seeds[k]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_i64().unwrap())
            .take(queries)
            .collect()
    };
    let keys = ints("keys");
    let keys_in = ints("keys_in");
    let nodes: Vec<u32> = ints("nodes").into_iter().map(|v| v as u32).collect();

    // The link, measured on the base file itself.
    let link = if remote {
        let src = RemoteSource::open(&format!("{}/base.ugi", url.trim_end_matches('/'))).unwrap();
        let len = src.len();
        let _ = probe(&src, len, 1, 3); // warm the connection
        let l = json!({
            "head_ms": src.head_ms,
            "read_1b": probe(&src, len, 1, 40),
            "read_32k": probe(&src, len, 32 << 10, 40),
            "read_1m": probe(&src, len, 1 << 20, 20),
        });
        eprintln!("link: {l}");
        l
    } else {
        Value::Null
    };

    // Open the base as a remote reader would: the prelude, then the hot
    // prefix, both pinned.
    let mut session = Session::new();
    let t = Instant::now();
    let file = session.add_file(source(&url, "base.ugi"));
    let head_ms = t.elapsed().as_secs_f64() * 1e3;
    let t = Instant::now();
    let opts = OpenOptions {
        full: true,
        ..OpenOptions::default()
    };
    let seg = session.run(|ctx| Segment::open(ctx, file, &opts)).unwrap();
    let open_ms = t.elapsed().as_secs_f64() * 1e3;
    let opened = session.stats();
    let t = Instant::now();
    session.run(|ctx| seg.prefetch_hot(ctx)).unwrap();
    let hot_ms = t.elapsed().as_secs_f64() * 1e3;
    session.pin_cached();
    let hot = session.stats().since(&opened);
    let open = json!({
        "head_ms": head_ms, "open_ms": open_ms, "rounds": opened.rounds,
        "requests": opened.requests, "kib": opened.bytes as f64 / KIB,
        "hot_ms": hot_ms, "hot_kib": hot.bytes as f64 / KIB,
        "file_mib": seg.header().file_len as f64 / KIB / KIB,
    });
    eprintln!("open: {open}");

    let view = View::single(seg.clone()).unwrap();
    let t = view.edge_table("follows").unwrap();
    let score = seg.column("score").unwrap();
    let degree = seg.column("degree").unwrap();

    let lookup = measure(&session, keys.len(), |i| {
        let k = KeyRef::Int(keys[i]);
        session
            .run(|ctx| {
                let v = ready!(match view.lookup(ctx, "account", k)? {
                    Step::Ready(v) => Some(v),
                    Step::Pending => None,
                })
                .expect("the key is there");
                let a = seg.value(ctx, score, v)?;
                let d = seg.value(ctx, degree, v)?;
                Ok(if a == Step::Pending || d == Step::Pending {
                    Step::Pending
                } else {
                    Step::Ready(())
                })
            })
            .unwrap()
    });
    eprintln!("lookup: {lookup}");
    let hop = |dir: Direction, with_keys: bool, keys: &[i64]| {
        measure(&session, keys.len(), |i| {
            let q = OneHopQuery {
                vertex_table: "account",
                key: KeyRef::Int(keys[i]),
                edge_table: t,
                dir,
                with_keys,
                column: with_keys.then_some(score),
                edge_column: None,
            };
            session.run(|ctx| view.one_hop(ctx, &q)).unwrap().unwrap();
        })
    };
    let hop1_out = hop(Direction::Out, true, &keys);
    eprintln!("1-hop out: {hop1_out}");
    let hop1_ids = hop(Direction::Out, false, &keys);
    eprintln!("1-hop out, ids only: {hop1_ids}");
    let hop1_in = hop(Direction::In, true, &keys_in);
    eprintln!("1-hop in: {hop1_in}");
    let hop2 = measure(&session, keys.len() / 4, |i| {
        let k = KeyRef::Int(keys[i]);
        session
            .run(|ctx| {
                let v = ready!(match view.lookup(ctx, "account", k)? {
                    Step::Ready(v) => Some(v),
                    Step::Pending => None,
                })
                .expect("the key is there");
                Ok(
                    match view.k_hop(ctx, t, Direction::Out, &[v], 2, usize::MAX)? {
                        Step::Ready(_) => Step::Ready(()),
                        Step::Pending => Step::Pending,
                    },
                )
            })
            .unwrap()
    });
    eprintln!("2-hop: {hop2}");

    // A base with deltas: each round reads every segment, in parallel.
    let mut deltas = Vec::new();
    for d in [0usize, 1, 2, 4, 8]
        .into_iter()
        .filter(|&d| d <= max_deltas)
    {
        let mut session = Session::new();
        let mut open = |name: &str| {
            let f = session.add_file(source(&url, name));
            (f, name.to_string())
        };
        let files: Vec<(u32, String)> = std::iter::once(open("base.ugi"))
            .chain((1..=d).map(|i| open(&format!("delta-{i}.ugi"))))
            .collect();
        let segs: Vec<Segment> = files
            .iter()
            .map(|(f, _)| session.run(|ctx| Segment::open(ctx, *f, &opts)).unwrap())
            .collect();
        let mut segs = segs.into_iter();
        let view = View::new(segs.next().unwrap(), segs.collect()).unwrap();
        let t = view.edge_table("follows").unwrap();
        let q = measure(&session, nodes.len(), |i| {
            let mut out = Vec::new();
            session
                .run(|ctx| view.neighbors(ctx, t, Direction::Out, nodes[i], &mut out))
                .unwrap();
        });
        eprintln!("{d} deltas: {q}");
        deltas.push(json!({"deltas": d, "neighbors": q}));
    }

    let all = json!({
        "url": if remote { Value::from(url.split("://").next().unwrap()) } else { Value::from("memory") },
        "queries": queries, "link": link, "open": open,
        "lookup": lookup, "hop1_out": hop1_out, "hop1_out_ids": hop1_ids, "hop1_in": hop1_in,
        "hop2": hop2, "deltas": deltas,
    });
    println!("{}", serde_json::to_string_pretty(&all).unwrap());
    if !out_path.is_empty() {
        std::fs::write(&out_path, serde_json::to_string_pretty(&all).unwrap()).unwrap();
    }
}
