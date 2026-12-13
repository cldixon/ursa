//! Masked and weighted PageRank: time, memory and summation order (URSA-86,
//! URSA-41).
//!
//! PageRank over a view (an edge mask over a parent graph) and weighted
//! PageRank add each node's contributions by ascending source, then edge
//! row, as the unmasked kernel does, and read no reverse adjacency on the
//! plain layout (see `ursa-core/src/algo/pagerank.rs`). This example times
//! the three runs that changed on one graph: masked, weighted, and both. It
//! prints:
//!
//! - **a first run** of each on a fresh topology (no reverse adjacency, no
//!   edge ids yet), with the peak of the heap above the topology, the
//!   weights and the mask, counted by the allocator, and what the run left
//!   built on the topology;
//! - **an iteration** of each, the setup taken out (a run of `--iterations`
//!   less a run of one), as a range over `--reps` runs, with CPU seconds,
//!   and that setup;
//! - with `--check`, **the scores**: each run's bits against the same run
//!   on the graph built from the kept rows, numbered as the parent is (they
//!   must be equal).
//!
//! ```text
//! cargo run --release -p ursa-core --example pagerank_views -- \
//!     --edges 64000000 --scale 22 [--iterations 10] [--reps 3] \
//!     [--keep-percent 50] [--compressed] [--check]
//! ```
//!
//! The graph is R-MAT (Graph500's quadrants) with nodes ordered by
//! in-degree, as the engine builds it. The mask keeps each row with
//! probability `--keep-percent`; the weights are random, positive and
//! inexact. `RAYON_NUM_THREADS` sets the thread count.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use ursa_core::algo::{pagerank, pagerank_weighted, PageRankParams};
use ursa_core::{EdgeMask, NodeOrder, Topology};

/// The system allocator, counting the bytes held and their peak.
struct Counting;

static HELD: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            let now = HELD.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            PEAK.fetch_max(now, Ordering::Relaxed);
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        HELD.fetch_sub(layout.size(), Ordering::Relaxed);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() {
            if new_size >= layout.size() {
                let grow = new_size - layout.size();
                let now = HELD.fetch_add(grow, Ordering::Relaxed) + grow;
                PEAK.fetch_max(now, Ordering::Relaxed);
            } else {
                HELD.fetch_sub(layout.size() - new_size, Ordering::Relaxed);
            }
        }
        p
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

/// splitmix64.
fn next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// `edges` R-MAT edges over `2^scale` node slots (Graph500's quadrants).
fn rows(edges: usize, scale: u32, seed: u64) -> (Vec<u32>, Vec<u32>) {
    let mut st = seed;
    let (a, ab, abc) = (0.57, 0.76, 0.95);
    (0..edges)
        .map(|_| {
            let (mut s, mut d) = (0u32, 0u32);
            for _ in 0..scale {
                let r = (next(&mut st) >> 11) as f64 / (1u64 << 53) as f64;
                s = s << 1 | u32::from(r >= ab);
                d = d << 1 | u32::from((r >= a && r < ab) || r >= abc);
            }
            (s, d)
        })
        .unzip()
}

/// The process's CPU time so far, user plus system, on every thread, in
/// seconds: C's `clock()`, which counts microseconds on Linux and on macOS
/// alike (`/proc/self/stat`, read before, is Linux's only, so a Mac printed
/// 0.0 CPU-s). Elsewhere it is not known.
fn cpu_secs() -> f64 {
    cpu_time().unwrap_or(0.0)
}

fn cpu_time() -> Option<f64> {
    #[cfg(unix)]
    {
        extern "C" {
            fn clock() -> std::ffi::c_ulong;
        }
        // SAFETY: `clock` takes nothing and reads only the process's times.
        let ticks = unsafe { clock() };
        // `(clock_t)-1` says the time is not available.
        if ticks != std::ffi::c_ulong::MAX {
            return Some(ticks as f64 / 1e6);
        }
    }
    None
}

/// `f`'s result, its wall seconds and its CPU seconds.
fn timed<T>(f: impl FnOnce() -> T) -> (T, f64, f64) {
    let (t, c) = (Instant::now(), cpu_secs());
    let out = f();
    (out, t.elapsed().as_secs_f64(), cpu_secs() - c)
}

/// `f`'s result and the peak of the heap while it ran, above what was held
/// when it started, in bytes.
fn peak_above<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let held = HELD.load(Ordering::Relaxed);
    PEAK.store(held, Ordering::Relaxed);
    let out = f();
    (out, PEAK.load(Ordering::Relaxed).saturating_sub(held))
}

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

fn same_bits(a: &[f64], b: &[f64]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
}

fn range(values: &[f64]) -> String {
    let lo = values.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = values.iter().copied().fold(0.0, f64::max);
    format!("{lo:.3} to {hi:.3}")
}

const GIB: f64 = (1u64 << 30) as f64;

/// One run: whether it is masked, and whether it is weighted.
const RUNS: [(&str, bool, bool); 3] = [
    ("masked", true, false),
    ("weighted", false, true),
    ("masked and weighted", true, true),
];

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let number = |name: &str| arg(&args, name).map(|v| v.parse::<usize>().expect("a number"));
    let edges = number("--edges").unwrap_or(16_000_000);
    let scale = number("--scale").map_or_else(
        || ((edges / 16).max(2) as f64).log2().round() as u32,
        |s| s as u32,
    );
    let iterations = number("--iterations").unwrap_or(10).max(2) as u32;
    let reps = number("--reps").unwrap_or(3).max(1);
    let keep_percent = number("--keep-percent").unwrap_or(50).min(100) as u64;
    let compressed = args.iter().any(|a| a == "--compressed");
    let check = args.iter().any(|a| a == "--check");
    let threads = rayon::current_num_threads();
    // A tolerance no delta is under: every run takes every iteration.
    let params = |max_iter: u32| PageRankParams {
        damping: 0.85,
        max_iter,
        tol: -1.0,
    };

    let n = 1usize << scale;
    // As the engine builds it: nodes by in-degree.
    let pack = |t: Topology| if compressed { t.compressed(None) } else { t };
    let build = || {
        let (src, dst) = rows(edges, scale, 1);
        pack(Topology::build_ordered(n, src, dst, NodeOrder::InDegree))
    };
    let mut st = 2u64;
    let keep: Vec<bool> = (0..edges)
        .map(|_| next(&mut st) % 100 < keep_percent)
        .collect();
    let mask = EdgeMask::from_bools(&keep);
    let weights: Vec<f64> = (0..edges)
        .map(|_| 0.01 + (next(&mut st) % 1000) as f64 / 7.0)
        .collect();
    println!(
        "{edges} R-MAT edges, {n} nodes, {} kept by the mask, {} layout, {threads} threads, \
         {iterations} iterations",
        mask.n_kept(),
        if compressed { "compressed" } else { "plain" },
    );
    let run = |t: &Topology, masked: bool, weighted: bool, p: PageRankParams| {
        let m = masked.then_some(&mask);
        if weighted {
            pagerank_weighted(t, &weights, m, p).scores
        } else {
            pagerank(t, m, p).scores
        }
    };

    // A first run of each: no reverse adjacency and no edge ids yet.
    let mut scores = Vec::new();
    for (name, masked, weighted) in RUNS {
        let topo = build();
        let before = topo.heap_bytes();
        let ((s, secs, cpu), peak) =
            peak_above(|| timed(|| run(&topo, masked, weighted, params(iterations))));
        println!(
            "first run, {name}: {secs:.2} s, {cpu:.1} CPU-s; peak heap above the topology, the \
             weights and the mask {:.3} GiB ({:.1} B an edge); left on the topology {:.3} GiB{}",
            peak as f64 / GIB,
            peak as f64 / edges as f64,
            (topo.heap_bytes() - before) as f64 / GIB,
            if topo.incoming_if_built().is_some() {
                ", a reverse adjacency in it"
            } else {
                ", no reverse adjacency"
            }
        );
        scores.push(s);
    }

    // An iteration, the setup taken out: a run of `iterations` less a run
    // of one, the three in turn, on a topology they have all run on.
    let topo = build();
    for (_, masked, weighted) in RUNS {
        run(&topo, masked, weighted, params(1));
    }
    let more = f64::from(iterations - 1);
    let mut times = [
        (vec![], vec![], vec![]),
        (vec![], vec![], vec![]),
        (vec![], vec![], vec![]),
    ];
    for _ in 0..reps {
        for ((_, masked, weighted), (iter, cpu, setup)) in RUNS.iter().zip(&mut times) {
            let (_, one, one_cpu) = timed(|| run(&topo, *masked, *weighted, params(1)));
            let (_, all, all_cpu) = timed(|| run(&topo, *masked, *weighted, params(iterations)));
            iter.push((all - one) / more);
            cpu.push((all_cpu - one_cpu) / more);
            setup.push(one - (all - one) / more);
        }
    }
    for ((name, _, _), (iter, cpu, setup)) in RUNS.iter().zip(&times) {
        println!(
            "an iteration, {name}: {} s, {} CPU-s; setup {} s",
            range(iter),
            range(cpu),
            range(setup)
        );
    }
    if !check {
        return;
    }

    // The graph of the kept rows, numbered as the parent is.
    let original = topo
        .original_ids()
        .map_or_else(|| (0..n as u32).collect(), <[u32]>::to_vec);
    drop(topo);
    let (src, dst) = rows(edges, scale, 1);
    let kept = |x: &[u32]| -> Vec<u32> {
        x.iter()
            .zip(&keep)
            .filter(|&(_, &k)| k)
            .map(|(&v, _)| v)
            .collect()
    };
    let kept_weights: Vec<f64> = weights
        .iter()
        .zip(&keep)
        .filter(|&(_, &k)| k)
        .map(|(&w, _)| w)
        .collect();
    let rebuilt = pack(Topology::build_relabelled(
        n,
        kept(&src),
        kept(&dst),
        original,
    ));
    drop((src, dst));
    let p = params(iterations);
    println!(
        "same bits as the run on the graph of the kept rows: masked {}, masked and weighted {}",
        same_bits(&scores[0], &pagerank(&rebuilt, None, p).scores),
        same_bits(
            &scores[2],
            &pagerank_weighted(&rebuilt, &kept_weights, None, p).scores
        ),
    );
}
