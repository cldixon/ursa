//! Closeness and betweenness on graphs that are mostly isolated nodes
//! (URSA-82).
//!
//! A graph with a vertex table has every key as a node, and most can have no
//! edge. The centrality kernels then work on the linked nodes only. Their
//! result for a linked node must be what it is with the isolated nodes
//! carried, bit for bit, and an isolated node's must be exactly `0.0`. Two
//! things are checked here, through the public kernels:
//!
//! - on any thread count the result is the single-threaded one (which paths
//!   the kernels take can depend on the thread count);
//! - closeness of a linked node is its closeness in the same graph without the
//!   isolated nodes, since each source's value is its own. That is closeness
//!   unscaled: the Wasserman–Faust scaling divides by every node, isolated or
//!   not (URSA-127). Harmonic centrality needs no such care.
//!
//! The unit tests compare each kernel with its reference on such graphs.
#![cfg(feature = "rayon")]

use rayon::ThreadPoolBuilder;
use ursa_core::algo::{
    betweenness, betweenness_weighted, closeness_directed, closeness_weighted_directed, harmonic,
    harmonic_weighted,
};
use ursa_core::topology::{Direction, EdgeMask};
use ursa_core::Topology;

/// How far apart the linked nodes' ids are: one node in `SPREAD` can have an
/// edge.
const SPREAD: u32 = 16;

/// `m` pseudo-random edges (parallel edges and self-loops included) among
/// `live` nodes, with weights that tie and can be zero: the edge list of the
/// dense graph, and the same edges with each id spread out among
/// `live * SPREAD + 3` nodes.
struct Graphs {
    dense: Topology,
    spread: Topology,
    weights: Vec<f64>,
    mask: EdgeMask,
}

fn graphs(live: u32, m: usize) -> Graphs {
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 33) as u32
    };
    let (mut src, mut dst, mut weights, mut keep) = (vec![], vec![], vec![], vec![]);
    for _ in 0..m {
        src.push(next() % live);
        dst.push(next() % live);
        weights.push((next() % 4) as f64 * 0.5);
        keep.push(next() % 4 != 0);
    }
    let at = |ids: &[u32]| ids.iter().map(|&v| v * SPREAD + 7).collect::<Vec<u32>>();
    Graphs {
        spread: Topology::build((live * SPREAD + 3) as usize, at(&src), at(&dst)),
        dense: Topology::build(live as usize, src, dst),
        weights,
        mask: EdgeMask::from_bools(&keep),
    }
}

fn on_pool<T: Send>(threads: usize, f: impl FnOnce() -> T + Send) -> T {
    ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .expect("thread pool builds")
        .install(f)
}

fn bits(values: &[f64]) -> Vec<u64> {
    values.iter().map(|x| x.to_bits()).collect()
}

/// The dense graph's values, each at its node's place among the spread ids
/// and `0.0` everywhere else.
fn spread_out(dense: &[f64], n: usize) -> Vec<f64> {
    let mut out = vec![0.0; n];
    for (v, &x) in dense.iter().enumerate() {
        out[v * SPREAD as usize + 7] = x;
    }
    out
}

#[test]
fn closeness_carries_no_isolated_node() {
    let g = graphs(500, 1400);
    let n = g.spread.n_nodes();
    for dir in [Direction::Out, Direction::In, Direction::Both] {
        for mask in [None, Some(&g.mask)] {
            let what = format!("{dir:?}, masked={}", mask.is_some());
            let want = spread_out(&closeness_directed(&g.dense, mask, dir, false), n);
            assert!(want.iter().filter(|&&x| x > 0.0).count() > 100, "{what}");
            let want_weighted = spread_out(
                &closeness_weighted_directed(&g.dense, &g.weights, mask, dir, false),
                n,
            );
            let want_harmonic = spread_out(&harmonic(&g.dense, mask, dir), n);
            let want_weighted_harmonic =
                spread_out(&harmonic_weighted(&g.dense, &g.weights, mask, dir), n);
            for threads in [1, 2, 3, 8] {
                let got = on_pool(threads, || closeness_directed(&g.spread, mask, dir, false));
                assert_eq!(bits(&got), bits(&want), "{what}, {threads} threads");
                let got = on_pool(threads, || {
                    closeness_weighted_directed(&g.spread, &g.weights, mask, dir, false)
                });
                assert_eq!(
                    bits(&got),
                    bits(&want_weighted),
                    "weighted, {what}, {threads} threads"
                );
                let got = on_pool(threads, || harmonic(&g.spread, mask, dir));
                assert_eq!(
                    bits(&got),
                    bits(&want_harmonic),
                    "harmonic, {what}, {threads} threads"
                );
                let got = on_pool(threads, || {
                    harmonic_weighted(&g.spread, &g.weights, mask, dir)
                });
                assert_eq!(
                    bits(&got),
                    bits(&want_weighted_harmonic),
                    "weighted harmonic, {what}, {threads} threads"
                );
            }
        }
    }
}

#[test]
fn betweenness_is_thread_count_independent_among_isolated_nodes() {
    let g = graphs(300, 1000);
    // Exact, and samples of one chunk of sources and of several.
    for sample in [None, Some(0.01), Some(0.2)] {
        for mask in [None, Some(&g.mask)] {
            let what = format!("sample={sample:?}, masked={}", mask.is_some());
            let want = on_pool(1, || betweenness(&g.spread, mask, sample, Some(11)));
            let want_weighted = on_pool(1, || {
                betweenness_weighted(&g.spread, &g.weights, mask, sample, Some(11))
            });
            // Every isolated node scores exactly +0.0.
            for (v, x) in want.iter().zip(&want_weighted).enumerate() {
                if v as u32 % SPREAD != 7 {
                    assert_eq!((x.0.to_bits(), x.1.to_bits()), (0, 0), "{what}, node {v}");
                }
            }
            for threads in [2, 3, 8] {
                let got = on_pool(threads, || betweenness(&g.spread, mask, sample, Some(11)));
                assert_eq!(bits(&got), bits(&want), "{what}, {threads} threads");
                let got = on_pool(threads, || {
                    betweenness_weighted(&g.spread, &g.weights, mask, sample, Some(11))
                });
                assert_eq!(
                    bits(&got),
                    bits(&want_weighted),
                    "weighted, {what}, {threads} threads"
                );
            }
        }
    }
    let exact = betweenness(&g.spread, None, None, None);
    assert!(exact.iter().filter(|&&x| x > 0.0).count() > 100);
}
