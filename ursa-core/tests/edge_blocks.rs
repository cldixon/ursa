//! The kernels' outputs do not depend on how their per-node loops are cut
//! into blocks.
//!
//! The per-node parallel loops run over contiguous blocks of nodes of about
//! equal degree (`ursa-core/src/blocks.rs`), so that the in-degree relabel
//! (#541), which puts the heavy nodes together at the low ids, does not hand
//! one thread most of the edges. Only the outer node loop is partitioned:
//! each node's work, and the order of any sum, is the same in any block. Here
//! a skewed, relabelled graph runs every kernel with such a loop at several
//! fixed block counts, from one block to one node per block, on 1 and 4
//! threads: every result must be bit-identical to the default's.
//!
//! One test function: the block count is process-wide.
#![cfg(feature = "rayon")]

use rayon::ThreadPoolBuilder;
use ursa_core::algo::{
    bfs_distances, connected_components_strong, connected_components_weak, k_hop_distances_masked,
    label_propagation, neighbor_aggregate, pagerank, pagerank_weighted, pagerank_with_budget,
    shortest_path, symmetric_view_weighted, triangle_count, AggKind, PageRankParams,
};
use ursa_core::topology::{Direction, EdgeMask, NodeOrder, Topology};

/// splitmix64.
fn next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// `m` rows over `n` node slots, skewed towards a few heavy nodes (scattered
/// over the ids, so that the relabel gathers them), some slots never used.
fn rows(n: u32, m: usize) -> (Vec<u32>, Vec<u32>) {
    let mut st = 0x5EED;
    let pick = |st: &mut u64| {
        let x = (next(st) % (1 << 20)) as f64 / (1 << 20) as f64;
        let rank = (x * x * x * (n - n / 8) as f64) as u64;
        // Scatter the ranks over the ids.
        (rank.wrapping_mul(0x9E37_79B9) % n as u64) as u32
    };
    (0..m).map(|_| (pick(&mut st), pick(&mut st))).unzip()
}

/// A budget of bin buffers that cuts the test graph's edges into three
/// chunks, and is too small for the kernel to pull instead.
const PUSH_BUDGET: usize = 400_000;

fn on_pool<T: Send>(threads: usize, f: impl FnOnce() -> T + Send) -> T {
    ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .expect("thread pool builds")
        .install(f)
}

fn bits(v: &[f64]) -> Vec<u64> {
    v.iter().map(|x| x.to_bits()).collect()
}

/// Every kernel with a blocked per-node loop, on a topology built afresh (so
/// its transpose and undirected view are built under the blocks too).
fn run(n: u32, (src, dst): &(Vec<u32>, Vec<u32>)) -> Vec<(&'static str, String)> {
    let t = Topology::build_ordered(n as usize, src.clone(), dst.clone(), NodeOrder::InDegree);
    let m = t.n_edges();
    let keep: Vec<bool> = (0..m).map(|e| e % 5 != 2).collect();
    let mask = EdgeMask::from_bools(&keep);
    let w: Vec<f64> = (0..m).map(|e| 0.5 + (e % 9) as f64 * 0.25).collect();
    let params = PageRankParams {
        damping: 0.85,
        max_iter: 30,
        tol: 1e-12,
    };
    let attr: Vec<Option<f64>> = (0..t.n_nodes())
        .map(|u| (u % 7 != 3).then_some(u as f64 * 0.5))
        .collect();
    let (sym, sw) = symmetric_view_weighted(&t, &w, None);
    let hub = 0;
    let packed = Topology::build_ordered(n as usize, src.clone(), dst.clone(), NodeOrder::InDegree)
        .compressed(None);
    let cold =
        || Topology::build_ordered(n as usize, src.clone(), dst.clone(), NodeOrder::InDegree);
    // The node with the most out-edges.
    let busy = (0..n).max_by_key(|&u| t.out().degree(u)).unwrap();
    vec![
        ("transpose", format!("{:?}", &t.incoming().targets[..])),
        (
            "pagerank",
            format!("{:?}", bits(&pagerank(&t, None, params).scores)),
        ),
        (
            "pagerank masked",
            format!("{:?}", bits(&pagerank(&t, Some(&mask), params).scores)),
        ),
        (
            "pagerank weighted",
            format!(
                "{:?}",
                bits(&pagerank_weighted(&t, &w, None, params).scores)
            ),
        ),
        (
            "pagerank compressed",
            format!("{:?}", bits(&pagerank(&packed, None, params).scores)),
        ),
        // By propagation blocking (URSA-69), in three chunks of blocks.
        (
            "pagerank pushed",
            format!(
                "{:?}",
                bits(&pagerank_with_budget(&t, params, PUSH_BUDGET).scores)
            ),
        ),
        (
            "pagerank pushed compressed",
            format!(
                "{:?}",
                bits(&pagerank_with_budget(&packed, params, PUSH_BUDGET).scores)
            ),
        ),
        ("weak", format!("{:?}", connected_components_weak(&t, None))),
        (
            "weak masked",
            format!("{:?}", connected_components_weak(&t, Some(&mask))),
        ),
        (
            "strong",
            format!("{:?}", connected_components_strong(&t, None)),
        ),
        (
            "strong compressed",
            format!("{:?}", connected_components_strong(&packed, None)),
        ),
        ("triangles", format!("{:?}", triangle_count(&t, None))),
        (
            "neighbour mean",
            format!(
                "{:?}",
                neighbor_aggregate(&t, &attr, None, Direction::Both, AggKind::Mean)
            ),
        ),
        (
            "symmetric view",
            format!("{:?} {:?}", &sym.out().targets[..], bits(&sw)),
        ),
        (
            "hop",
            format!(
                "{:?}",
                k_hop_distances_masked(&t, None, &[hub], 3, Direction::Both)
            ),
        ),
        (
            "label propagation",
            format!(
                "{:?}",
                label_propagation(&t, None, 10, Some(3), true).labels
            ),
        ),
        // Top-down levels read by blocks of the frontier (URSA-81): on
        // graphs with no transpose built, a search in direction `Out` has
        // no other kind.
        (
            "bfs out",
            format!("{:?}", bfs_distances(&cold(), busy, Direction::Out)),
        ),
        (
            "hop out",
            format!(
                "{:?}",
                k_hop_distances_masked(&cold(), Some(&mask), &[busy], 4, Direction::Out)
            ),
        ),
        (
            "shortest path",
            format!(
                "{:?}",
                [hub, n / 2, n - 1].map(|d| shortest_path(&cold(), busy, d, Direction::Out))
            ),
        ),
        (
            "shortest path compressed",
            format!(
                "{:?}",
                [hub, n / 2, n - 1].map(|d| shortest_path(
                    &cold().compressed(None),
                    busy,
                    d,
                    Direction::Out
                ))
            ),
        ),
    ]
}

#[test]
fn results_do_not_depend_on_the_blocks() {
    // Over the parallel kernels' thresholds (64Ki edges, 64Ki nodes for a
    // parallel BFS level).
    let n = 1 << 17;
    let edges = rows(n, 100_000);
    ursa_core::set_block_count(None);
    // A top-down BFS level is cut into blocks from its first edge on, not
    // only from 64Ki edges (URSA-81).
    ursa_core::set_top_down_parallel_min_edges(Some(1));
    let reference = on_pool(4, || run(n, &edges));
    for threads in [1, 4] {
        for blocks in [Some(1), Some(3), Some(64), Some(n as usize), None] {
            ursa_core::set_block_count(blocks);
            let got = on_pool(threads, || run(n, &edges));
            ursa_core::set_block_count(None);
            for ((name, want), (_, got)) in reference.iter().zip(&got) {
                assert!(
                    want == got,
                    "{name} differs at {threads} threads with blocks {blocks:?}"
                );
            }
        }
    }
}
