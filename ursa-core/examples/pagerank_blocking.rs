//! PageRank by propagation blocking, against the kernel's pull (URSA-69).
//!
//! The kernel pulls: for each node it sums `share[v]` over its in-neighbours
//! `v`, a random read of an array far larger than the cache for every edge,
//! and it needs the reverse adjacency. Propagation blocking (Beamer, Asanović
//! and Patterson, 2017) pushes over the forward adjacency instead, in two
//! passes that each stay in cache:
//!
//! 1. **Bin.** Each source writes its share once per out-edge into the bin of
//!    the edge's target (a bin is a run of `2^shift` consecutive targets).
//!    The writes go to one stream per bin, each sequential.
//! 2. **Sum.** Each bin adds its shares into its targets' sums: the sums of
//!    one bin fit in cache.
//!
//! This prototype asks two things: is it faster, and are its scores the
//! kernel's bits? A node's sum has the kernel's bits when its shares are
//! added in the kernel's order, the order of its in-segment. Sources are
//! binned in ascending id order (blocks of sources, taken in order), so a
//! target gets its shares by ascending source. That is the in-segment's order
//! when the segments are sorted (the compressed layout, or
//! `with_sorted_segments`); a plain in-segment is in row order, which is some
//! other order unless the rows came grouped by ascending source.
//!
//! ```text
//! cargo run --release -p ursa-core --example pagerank_blocking -- \
//!     --edges 64000000 --scale 22 [--shift 16] [--iterations 20]
//! ```
//!
//! Prints, for the kernel and the prototype: seconds per iteration, CPU
//! seconds, and whether the scores are equal bit for bit (against the
//! topology with sorted segments, and against the plain one).

use std::time::Instant;

use rayon::prelude::*;
use ursa_core::algo::{pagerank, PageRankParams};
use ursa_core::{NodeOrder, Topology};

/// splitmix64.
fn next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// `edges` R-MAT edges over `2^scale` node slots (Graph500's quadrants).
fn rmat(edges: usize, scale: u32, seed: u64) -> (Vec<u32>, Vec<u32>) {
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

/// The process's CPU time so far, all threads, in seconds.
fn cpu_secs() -> f64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let fields: Vec<&str> = stat.rsplit(')').next().unwrap_or("").split(' ').collect();
    let ticks = |i: usize| {
        fields
            .get(i)
            .and_then(|f| f.parse::<f64>().ok())
            .unwrap_or(0.0)
    };
    // utime and stime, in clock ticks (100 a second on Linux).
    (ticks(12) + ticks(13)) / 100.0
}

/// The kernel's chunk for its L1 delta.
const DELTA_CHUNK: usize = 8192;

/// The kernel's deterministic L1 delta: chunks summed in order, then in order.
fn l1_delta(a: &[f64], b: &[f64]) -> f64 {
    a.par_chunks(DELTA_CHUNK)
        .zip(b.par_chunks(DELTA_CHUNK))
        .map(|(ac, bc)| ac.iter().zip(bc).map(|(x, y)| (x - y).abs()).sum::<f64>())
        .collect::<Vec<f64>>()
        .iter()
        .sum()
}

/// The edges of one block of sources, grouped by their target's bin.
struct Block {
    /// The block's sources.
    sources: std::ops::Range<usize>,
    /// Bin `b`'s edges are `start[b]..start[b + 1]` of `targets` and of the
    /// block's shares.
    start: Vec<usize>,
    /// Each edge's target, by bin, then in the order the sources list them.
    targets: Vec<u32>,
}

/// The forward adjacency cut into blocks of sources, each binned by target.
struct Binned {
    shift: u32,
    bins: usize,
    blocks: Vec<Block>,
}

impl Binned {
    fn new(offsets: &[u64], targets: &[u32], shift: u32, parts: usize) -> Binned {
        let n = offsets.len() - 1;
        let bins = (n >> shift) + 1;
        // Blocks of sources of about equal edge counts.
        let total = offsets[n];
        let mut bounds = vec![0usize];
        for p in 1..parts {
            let target = total / parts as u64 * p as u64;
            let b = offsets.partition_point(|&o| o < target).min(n);
            if b > *bounds.last().unwrap() {
                bounds.push(b);
            }
        }
        bounds.push(n);
        let blocks = bounds
            .par_windows(2)
            .map(|w| {
                let (lo, hi) = (w[0], w[1]);
                let slots = &targets[offsets[lo] as usize..offsets[hi] as usize];
                let mut start = vec![0usize; bins + 1];
                for &t in slots {
                    start[(t >> shift) as usize + 1] += 1;
                }
                for b in 0..bins {
                    start[b + 1] += start[b];
                }
                let mut cursor = start[..bins].to_vec();
                let mut binned = vec![0u32; slots.len()];
                for &t in slots {
                    let c = &mut cursor[(t >> shift) as usize];
                    binned[*c] = t;
                    *c += 1;
                }
                Block {
                    sources: lo..hi,
                    start,
                    targets: binned,
                }
            })
            .collect();
        Binned {
            shift,
            bins,
            blocks,
        }
    }
}

/// PageRank by propagation blocking: the kernel's arithmetic (uniform start,
/// the dangling mass summed in node order, `base + d * sum`, its L1 delta),
/// each node's sum taken by ascending source.
fn pagerank_blocking(
    offsets: &[u64],
    targets: &[u32],
    binned: &Binned,
    params: PageRankParams,
) -> (Vec<f64>, u32) {
    let n = offsets.len() - 1;
    let nf = n as f64;
    let d = params.damping;
    let degree = |v: usize| offsets[v + 1] - offsets[v];
    let dangling: Vec<usize> = (0..n).filter(|&v| degree(v) == 0).collect();
    let mut rank = vec![1.0 / nf; n];
    let mut next = vec![0.0f64; n];
    let mut share = vec![0.0f64; n];
    // Each block's shares, one per edge, by bin.
    let mut shares: Vec<Vec<f64>> = binned
        .blocks
        .iter()
        .map(|b| vec![0.0; b.targets.len()])
        .collect();
    let width = 1usize << binned.shift;
    let mut iterations = 0;

    for _ in 0..params.max_iter {
        iterations += 1;
        let dangling_mass: f64 = dangling.iter().map(|&u| rank[u]).sum();
        let base = (1.0 - d) / nf + d * dangling_mass / nf;
        share.par_iter_mut().enumerate().for_each(|(v, slot)| {
            let deg = degree(v);
            *slot = if deg > 0 { rank[v] / deg as f64 } else { 0.0 };
        });

        // Bin: each block's sources, in order, write their share per edge.
        binned
            .blocks
            .par_iter()
            .zip(shares.par_iter_mut())
            .for_each(|(block, out)| {
                let mut cursor = block.start[..binned.bins].to_vec();
                for u in block.sources.clone() {
                    let s = share[u];
                    for &t in &targets[offsets[u] as usize..offsets[u + 1] as usize] {
                        let c = &mut cursor[(t >> binned.shift) as usize];
                        out[*c] = s;
                        *c += 1;
                    }
                }
            });

        // Sum: each bin's targets, the blocks in order.
        next.par_chunks_mut(width)
            .enumerate()
            .for_each(|(b, sums)| {
                sums.fill(0.0);
                let first = b << binned.shift;
                for (block, vals) in binned.blocks.iter().zip(&shares) {
                    let (lo, hi) = (block.start[b], block.start[b + 1]);
                    for (&t, &s) in block.targets[lo..hi].iter().zip(&vals[lo..hi]) {
                        sums[t as usize - first] += s;
                    }
                }
                for sum in sums.iter_mut() {
                    *sum = base + d * *sum;
                }
            });

        let delta = l1_delta(&next, &rank);
        std::mem::swap(&mut rank, &mut next);
        if delta < params.tol {
            break;
        }
    }
    (rank, iterations)
}

fn arg(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

fn same_bits(a: &[f64], b: &[f64]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let number = |name: &str| arg(&args, name).map(|v| v.parse::<usize>().expect("a number"));
    let edges = number("--edges").unwrap_or(16_000_000);
    let scale = number("--scale").map_or_else(
        || ((edges / 16).max(2) as f64).log2().round() as u32,
        |s| s as u32,
    );
    let shift = number("--shift").unwrap_or(16) as u32;
    let iterations = number("--iterations").unwrap_or(20) as u32;
    let threads = rayon::current_num_threads();
    // A tolerance no delta is under: every run takes every iteration.
    let params = PageRankParams {
        damping: 0.85,
        max_iter: iterations,
        tol: -1.0,
    };

    let n = 1usize << scale;
    let (src, dst) = rmat(edges, scale, 1);
    // As the engine builds it: nodes by in-degree. Then the segments sorted.
    let plain = Topology::build_ordered(n, src, dst, NodeOrder::InDegree);
    let plain_scores = {
        plain.incoming();
        pagerank(&plain, None, params)
    };
    let sorted = plain.with_sorted_segments();
    sorted.incoming();
    println!("{edges} edges, {n} nodes, {threads} threads, {iterations} iterations");

    let (t, c) = (Instant::now(), cpu_secs());
    let pulled = pagerank(&sorted, None, params);
    let (pull, pull_cpu) = (t.elapsed().as_secs_f64(), cpu_secs() - c);
    println!(
        "pull (kernel, reverse built): {:.3} s an iteration, {pull_cpu:.1} CPU-s",
        pull / f64::from(iterations)
    );

    let out = sorted.out();
    let t = Instant::now();
    let binned = Binned::new(&out.offsets, &out.targets, shift, 8 * threads);
    let setup = t.elapsed().as_secs_f64();
    let (t, c) = (Instant::now(), cpu_secs());
    let (pushed, ran) = pagerank_blocking(&out.offsets, &out.targets, &binned, params);
    let (push, push_cpu) = (t.elapsed().as_secs_f64(), cpu_secs() - c);
    println!(
        "propagation blocking (bins of 2^{shift} targets, {} bins, {} blocks): \
         {:.3} s an iteration, {push_cpu:.1} CPU-s; binning the targets once {setup:.2} s",
        binned.bins,
        binned.blocks.len(),
        push / f64::from(ran)
    );
    println!(
        "extra memory: {:.2} GiB (4 B an edge of binned targets, 8 B an edge of shares)",
        12.0 * edges as f64 / (1u64 << 30) as f64
    );
    println!(
        "same bits as the kernel, sorted segments: {}",
        same_bits(&pulled, &pushed)
    );
    let worst = plain_scores
        .iter()
        .zip(&pushed)
        .map(|(a, b)| ((a - b) / a).abs())
        .fold(0.0f64, f64::max);
    println!(
        "same bits as the kernel, plain segments (row order): {} (largest relative difference {worst:.1e})",
        same_bits(&plain_scores, &pushed)
    );
}
