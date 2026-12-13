//! Unmasked PageRank against the pull over the transpose it replaced
//! (URSA-69).
//!
//! The old kernel pulled: for each node it summed `share[v]` over its
//! in-neighbours `v` in the topology's reverse adjacency, which it had to
//! build first. The kernel now adds each node's shares by ascending source
//! and builds no reverse adjacency. It runs one of two ways (see
//! `ursa-core/src/algo/pagerank.rs`):
//!
//! - **small** (at most 2^22 nodes with an edge): a pull over its own copy of
//!   the in-neighbours, sorted by source, made in two passes over the edges;
//! - **otherwise**: propagation blocking over the forward adjacency, a chunk
//!   of edges at a time within a budget of bin buffers
//!   (`ursa-core/src/algo/propagation.rs`).
//!
//! This example times three things on one graph: the old pull, the kernel as
//! it picks its way, and the push alone (forced by a budget too small for
//! the sorted in-neighbours; with `--budget-mib`, that budget). It prints:
//!
//! - **a first run** of each on a topology with no reverse adjacency (the
//!   pull builds it), with the peak of the heap above the topology, counted
//!   by the allocator: the per-node vectors and the result are in it;
//! - **an iteration** of each, the setup taken out (a run of `--iterations`
//!   less a run of one), as a range over `--reps` runs, with CPU seconds,
//!   and that setup;
//! - **the scores**: the kernel's and the push's bits against the pull's
//!   over in-segments sorted by source (they must be equal), and the largest
//!   relative difference from the pull over this layout's own in-segments
//!   (row order on the plain layout: the last digits that URSA-69 changed).
//!
//! ```text
//! cargo run --release -p ursa-core --example pagerank_blocking -- \
//!     --edges 64000000 --scale 22 [--iterations 10] [--reps 3] \
//!     [--isolated 16] [--uniform] [--budget-mib 1024] [--compressed]
//! ```
//!
//! The graph is R-MAT (Graph500's quadrants) with nodes ordered by
//! in-degree, as the engine builds it; about four node slots in ten get no
//! edge. `--uniform` draws both ends of every edge uniformly instead (no
//! locality, hardly a node without an edge). `--isolated K` spreads the ids
//! over `K` times the node slots, so that most nodes have no edge.
//! `--compressed` times the compressed layout, whose transpose is sorted.
//! `RAYON_NUM_THREADS` sets the thread count.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use ursa_core::algo::{pagerank, pagerank_pull, pagerank_with_budget, PageRankParams};
use ursa_core::{NodeOrder, Topology};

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

/// `edges` R-MAT edges over `2^scale` node slots (Graph500's quadrants), or
/// with `uniform` both ends of each drawn uniformly; each id times `spread`.
fn rows(edges: usize, scale: u32, spread: u32, uniform: bool, seed: u64) -> (Vec<u32>, Vec<u32>) {
    let mut st = seed;
    let (a, ab, abc) = (0.57, 0.76, 0.95);
    (0..edges)
        .map(|_| {
            if uniform {
                let slot = |st: &mut u64| (next(st) >> (64 - scale)) as u32;
                return (slot(&mut st) * spread, slot(&mut st) * spread);
            }
            let (mut s, mut d) = (0u32, 0u32);
            for _ in 0..scale {
                let r = (next(&mut st) >> 11) as f64 / (1u64 << 53) as f64;
                s = s << 1 | u32::from(r >= ab);
                d = d << 1 | u32::from((r >= a && r < ab) || r >= abc);
            }
            (s * spread, d * spread)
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

/// One way to run unmasked PageRank.
type Run<'a> = &'a dyn Fn(&Topology, PageRankParams) -> Vec<f64>;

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
    let spread = number("--isolated").unwrap_or(1).max(1) as u32;
    // Below the sorted in-neighbours' 4 bytes per edge, the kernel pushes.
    let budget = number("--budget-mib").map_or(4 * edges - 1, |m| m << 20);
    let compressed = args.iter().any(|a| a == "--compressed");
    let uniform = args.iter().any(|a| a == "--uniform");
    let threads = rayon::current_num_threads();
    // A tolerance no delta is under: every run takes every iteration.
    let params = |max_iter: u32| PageRankParams {
        damping: 0.85,
        max_iter,
        tol: -1.0,
    };
    let kernel = |t: &Topology, p: PageRankParams| pagerank(t, None, p).scores;
    let push = |t: &Topology, p: PageRankParams| pagerank_with_budget(t, p, budget).scores;
    let pull = |t: &Topology, p: PageRankParams| pagerank_pull(t, p).scores;

    let n = (1usize << scale) * spread as usize;
    // As the engine builds it: nodes by in-degree.
    let build = || {
        let (src, dst) = rows(edges, scale, spread, uniform, 1);
        let t = Topology::build_ordered(n, src, dst, NodeOrder::InDegree);
        if compressed {
            t.compressed(None)
        } else {
            t
        }
    };
    println!(
        "{edges} {} edges, {n} nodes, {} layout, {threads} threads, {iterations} iterations",
        if uniform { "uniform" } else { "R-MAT" },
        if compressed { "compressed" } else { "plain" },
    );

    // The scores to compare with: the pull over sorted segments.
    let sorted_pull = {
        let sorted = build().with_sorted_segments();
        pagerank_pull(&sorted, params(iterations)).scores
    };

    // A first run of each: no reverse adjacency yet.
    let first = |name: &str, run: Run| {
        let topo = build();
        let held = HELD.load(Ordering::Relaxed);
        let ((scores, secs, cpu), peak) = peak_above(|| timed(|| run(&topo, params(iterations))));
        let reverse = topo.incoming_if_built().is_some();
        println!(
            "first run, {name}: {secs:.2} s, {cpu:.1} CPU-s; peak heap above the topology \
             {:.3} GiB ({:.1} B an edge){}",
            peak as f64 / GIB,
            peak as f64 / edges as f64,
            if reverse {
                format!(
                    ", of which the reverse adjacency it built and left {:.3} GiB",
                    (HELD.load(Ordering::Relaxed) - held - 8 * scores.len()) as f64 / GIB
                )
            } else {
                ", no reverse adjacency".to_string()
            }
        );
        (topo, scores)
    };
    let (_, kernel_scores) = first("kernel", &kernel);
    let (_, pushed) = first("push", &push);
    let fresh = build();
    let (_, reverse, reverse_cpu) = timed(|| fresh.incoming().n_slots());
    drop(fresh);
    println!("building the reverse adjacency alone: {reverse:.2} s, {reverse_cpu:.1} CPU-s");
    let (topo, pulled) = first("old pull", &pull);

    // An iteration, the setup taken out: a run of `iterations` less a run
    // of one, the three in turn, the reverse adjacency there for the pull.
    let more = f64::from(iterations - 1);
    let runs: [(&str, Run); 3] = [("old pull", &pull), ("kernel", &kernel), ("push", &push)];
    let mut times = [
        (vec![], vec![], vec![]),
        (vec![], vec![], vec![]),
        (vec![], vec![], vec![]),
    ];
    for _ in 0..reps {
        for ((_, run), (iter, cpu, setup)) in runs.iter().zip(&mut times) {
            let (_, one, one_cpu) = timed(|| run(&topo, params(1)));
            let (_, all, all_cpu) = timed(|| run(&topo, params(iterations)));
            iter.push((all - one) / more);
            cpu.push((all_cpu - one_cpu) / more);
            setup.push(one - (all - one) / more);
        }
    }
    for ((name, _), (iter, cpu, setup)) in runs.iter().zip(&times) {
        println!(
            "an iteration, {name}: {} s, {} CPU-s; setup {} s",
            range(iter),
            range(cpu),
            range(setup)
        );
    }

    println!(
        "same bits as the pull over sorted segments: kernel {}, push {}",
        same_bits(&sorted_pull, &kernel_scores),
        same_bits(&sorted_pull, &pushed)
    );
    let worst = pulled
        .iter()
        .zip(&kernel_scores)
        .map(|(a, b)| ((a - b) / a).abs())
        .fold(0.0f64, f64::max);
    let differ = pulled
        .iter()
        .zip(&kernel_scores)
        .filter(|(a, b)| a.to_bits() != b.to_bits())
        .count();
    println!(
        "kernel against the old pull over this layout's in-segments: {differ} of {n} scores \
         differ, largest relative difference {worst:.1e}"
    );
}
