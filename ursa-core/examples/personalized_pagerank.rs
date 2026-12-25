//! Personalized PageRank against plain PageRank: time, memory and the bits
//! of the scores (URSA-236).
//!
//! One run of one variant on a fresh R-MAT graph (Graph500's quadrants, nodes
//! ordered by in-degree, as the engine builds it). It prints the wall and CPU
//! seconds, the iterations, a hash of the scores' bits, the peak of the heap
//! above the topology, the weights and the mask, what the run left on the
//! topology, and the process's peak resident memory during the run (Linux).
//! Two builds, or two thread counts, agree when the hashes do.
//!
//! ```text
//! cargo run --release -p ursa-core --example personalized_pagerank -- \
//!     --edges 50000000 --scale 22 [--plain] [--weighted] [--masked] \
//!     [--direction out|in|both] [--compressed] [--max-iter 100] [--tol 1e-6] \
//!     [--reps 1]
//! ```
//!
//! `--plain` runs `pagerank` (over the rows, whatever `--direction` says).
//! `RAYON_NUM_THREADS` sets the thread count.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use ursa_core::algo::{pagerank, pagerank_weighted, personalized_pagerank, PageRankParams};
use ursa_core::topology::Direction;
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

/// FNV-1a over the scores' bits, a word at a time.
fn hash(scores: &[f64]) -> u64 {
    scores.iter().fold(0xcbf2_9ce4_8422_2325, |h, x| {
        (h ^ x.to_bits())
            .wrapping_mul(0x0100_0000_01b3)
            .rotate_left(23)
    })
}

/// The process's peak resident memory since [`reset_peak_rss`], in bytes
/// (0 where `/proc` does not say).
fn peak_rss() -> usize {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = status.lines().find_map(|l| l.strip_prefix("VmHWM:"));
    let kib = line.and_then(|l| l.trim().trim_end_matches(" kB").parse::<usize>().ok());
    kib.unwrap_or(0) << 10
}

/// Start the peak over from what is resident now (Linux; else nothing).
fn reset_peak_rss() {
    let _ = std::fs::write("/proc/self/clear_refs", "5");
}

const GIB: f64 = (1u64 << 30) as f64;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let flag = |name: &str| args.iter().any(|a| a == name);
    let number = |name: &str| arg(&args, name).map(|v| v.parse::<f64>().expect("a number"));
    let edges = number("--edges").unwrap_or(16e6) as usize;
    let scale = number("--scale").unwrap_or(20.0) as u32;
    let params = PageRankParams {
        damping: 0.85,
        max_iter: number("--max-iter").unwrap_or(100.0) as u32,
        tol: number("--tol").unwrap_or(1e-6),
    };
    let direction = match arg(&args, "--direction").as_deref() {
        None | Some("out") => Direction::Out,
        Some("in") => Direction::In,
        Some("both") => Direction::Both,
        Some(other) => panic!("--direction {other}: out, in or both"),
    };
    let n = 1usize << scale;
    let mut st = 2u64;
    let mask = flag("--masked").then(|| {
        let keep: Vec<bool> = (0..edges)
            .map(|_| next(&mut st).is_multiple_of(2))
            .collect();
        EdgeMask::from_bools(&keep)
    });
    let weights: Option<Vec<f64>> = flag("--weighted").then(|| {
        (0..edges)
            .map(|_| 0.01 + (next(&mut st) % 1000) as f64 / 7.0)
            .collect()
    });
    for _ in 0..number("--reps").unwrap_or(1.0) as usize {
        let (src, dst) = rows(edges, scale, 1);
        let seeds = [src[0], dst[edges / 2]];
        let topo = Topology::build_ordered(n, src, dst, NodeOrder::InDegree);
        let topo = if flag("--compressed") {
            topo.compressed(None)
        } else {
            topo
        };
        let seeds = seeds.map(|s| topo.node_of_original(s));
        let before = topo.heap_bytes();
        reset_peak_rss();
        let ((run, secs, cpu), peak) = peak_above(|| {
            timed(|| match (flag("--plain"), &weights) {
                (true, None) => pagerank(&topo, mask.as_ref(), params),
                (true, Some(w)) => pagerank_weighted(&topo, w, mask.as_ref(), params),
                (false, w) => personalized_pagerank(
                    &topo,
                    mask.as_ref(),
                    w.as_deref(),
                    &seeds,
                    None,
                    params,
                    direction,
                ),
            })
        });
        println!(
            "{secs:.2} s, {cpu:.1} CPU-s, {} iterations, converged {}, hash {:016x}; peak heap \
             {:.3} GiB, left on the topology {:.3} GiB, peak RSS {:.3} GiB",
            run.iterations,
            run.converged,
            hash(&run.scores),
            peak as f64 / GIB,
            (topo.heap_bytes() - before) as f64 / GIB,
            peak_rss() as f64 / GIB,
        );
    }
}
