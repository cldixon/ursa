//! How evenly the per-node parallel loops spread their edges over the
//! threads, on a skewed graph with and without the engine's in-degree relabel
//! (#541): wall time, CPU time and cores busy (CPU over wall) per kernel.
//!
//! ```text
//! cargo run --release -p ursa-core --example edge_balance -- \
//!     --edges 16000000 --order indegree --threads 4
//! ```
//!
//! The graph is R-MAT (Graph500 quadrants, seed 42, `edges / 16` node
//! slots) with its node ids shuffled, the shape of an anonymised export, so
//! `--order given` has no degree order and `--order indegree` is the
//! engine's build (`relabelled` in ursa-engine's exec.rs). `tally` runs
//! PageRank's pull loop once, with rayon's plain node-count split, and
//! prints each thread's share of the in-edges: the imbalance the relabel
//! makes. `--repeat` runs each kernel that many times and keeps the
//! fastest. `--kernels a,b,c` runs a subset.

use std::time::Instant;

use ursa_core::algo::{
    connected_components_strong, connected_components_weak, label_propagation, pagerank,
    PageRankParams,
};
use ursa_core::topology::{NodeOrder, Topology};

/// splitmix64.
fn next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// `edges` R-MAT edges over `2^scale` node slots, the ids shuffled.
fn rmat_shuffled(edges: usize, scale: u32) -> (Vec<u32>, Vec<u32>) {
    let mut st = 42u64;
    let (a, ab, abc) = (0.57, 0.76, 0.95);
    let n = 1usize << scale;
    let mut perm: Vec<u32> = (0..n as u32).collect();
    let mut ps = 7u64;
    for i in (1..n).rev() {
        let j = (next(&mut ps) % (i as u64 + 1)) as usize;
        perm.swap(i, j);
    }
    (0..edges)
        .map(|_| {
            let (mut s, mut d) = (0u32, 0u32);
            for _ in 0..scale {
                let r = (next(&mut st) >> 11) as f64 / (1u64 << 53) as f64;
                s = s << 1 | u32::from(r >= ab);
                d = d << 1 | u32::from((r >= a && r < ab) || r >= abc);
            }
            (perm[s as usize], perm[d as usize])
        })
        .unzip()
}

/// This process's user plus system CPU time, in seconds.
fn cpu_seconds() -> f64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    // The fields after the command name, which is in parentheses.
    let rest = stat.rsplit_once(')').map_or("", |(_, r)| r);
    let f: Vec<f64> = rest
        .split_whitespace()
        .map(|x| x.parse().unwrap_or(0.0))
        .collect();
    // utime and stime are fields 14 and 15 (11 and 12 after the name), in
    // clock ticks of 1/100 s.
    (f.get(11).copied().unwrap_or(0.0) + f.get(12).copied().unwrap_or(0.0)) / 100.0
}

fn fnv(words: impl Iterator<Item = u64>) -> u64 {
    words.fold(0xCBF2_9CE4_8422_2325, |h, w| {
        (h ^ w).wrapping_mul(0x0000_0100_0000_01B3)
    })
}

fn arg(args: &[String], name: &str) -> Option<String> {
    let i = args.iter().position(|a| a == name)?;
    Some(args.get(i + 1).expect("a value").clone())
}

/// PageRank's pull loop, split by node count as rayon splits
/// `par_iter_mut().enumerate()`: each thread's share of the in-edges.
fn tally(t: &Topology, threads: usize) -> Vec<u64> {
    use rayon::prelude::*;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    let inc = t.incoming();
    let edges: Vec<AtomicU64> = (0..threads).map(|_| AtomicU64::new(0)).collect();
    let share = vec![1.0f64; t.n_nodes()];
    let mut next = vec![0.0f64; t.n_nodes()];
    next.par_iter_mut().enumerate().for_each(|(u, slot)| {
        let from = &inc.targets[inc.offsets[u] as usize..inc.offsets[u + 1] as usize];
        *slot = from.iter().map(|&v| share[v as usize]).sum();
        let i = rayon::current_thread_index().unwrap_or(0);
        edges[i].fetch_add(from.len() as u64, Relaxed);
    });
    edges.into_iter().map(AtomicU64::into_inner).collect()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let edges: usize =
        arg(&args, "--edges").map_or(16_000_000, |v| v.replace('_', "").parse().unwrap());
    let order = match arg(&args, "--order").as_deref() {
        None | Some("indegree") => NodeOrder::InDegree,
        Some("given") => NodeOrder::AsGiven,
        Some(other) => panic!("--order is indegree or given, not {other}"),
    };
    let threads: usize = arg(&args, "--threads").map_or(4, |v| v.parse().unwrap());
    let repeat: usize = arg(&args, "--repeat").map_or(3, |v| v.parse().unwrap());
    let kernels = arg(&args, "--kernels")
        .unwrap_or_else(|| "tally,pagerank,wcc,scc,label_propagation".into());
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build_global()
        .expect("the global pool");

    let scale = ((edges / 16) as f64).log2().round() as u32;
    let (src, dst) = rmat_shuffled(edges, scale);
    let t = Topology::build_with_rows(1 << scale, src, dst, order, &mut |_| None);
    // The transpose is built once, outside the timings (the report's
    // "reverse stored" case).
    t.incoming();
    let n = t.n_nodes();
    let inc = t.incoming();
    let eighth = inc.offsets[n / 8] as f64 / inc.offsets[n] as f64;
    println!(
        "rmat edges={edges} nodes={n} order={order:?} threads={threads}: \
         the first 1/8 of the nodes hold {:.0}% of the in-edges",
        100.0 * eighth
    );

    let params = PageRankParams {
        damping: 0.85,
        max_iter: 20,
        tol: 0.0,
    };
    for kernel in kernels.split(',') {
        if kernel == "tally" {
            let per = tally(&t, threads);
            let total: u64 = per.iter().sum();
            let shares: Vec<String> = per
                .iter()
                .map(|&e| format!("{:.0}%", 100.0 * e as f64 / total as f64))
                .collect();
            println!("  tally: in-edges per thread {}", shares.join(" "));
            continue;
        }
        let (mut best, mut cores, mut hash) = (f64::INFINITY, 0.0, 0u64);
        for _ in 0..repeat {
            let (c0, w0) = (cpu_seconds(), Instant::now());
            let h = match kernel {
                "pagerank" => fnv(pagerank(&t, None, params)
                    .scores
                    .iter()
                    .map(|x| x.to_bits())),
                "wcc" => fnv(connected_components_weak(&t, None)
                    .iter()
                    .map(|&x| u64::from(x))),
                "scc" => fnv(connected_components_strong(&t, None)
                    .iter()
                    .map(|&x| u64::from(x))),
                "label_propagation" => fnv(label_propagation(&t, None, 10, Some(1), true)
                    .labels
                    .iter()
                    .map(|&x| u64::from(x))),
                other => panic!("unknown kernel {other}"),
            };
            let wall = w0.elapsed().as_secs_f64();
            if wall < best {
                best = wall;
                cores = (cpu_seconds() - c0) / wall;
            }
            hash = h;
        }
        println!("  {kernel}: {best:.3} s, {cores:.1} cores busy; hash {hash:016x}");
    }
}
