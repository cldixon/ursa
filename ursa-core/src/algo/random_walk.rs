//! Random walks over the CSR — the stochastic member of the frontier family.
//!
//! For each start node, `walks_per_node` independent walks each take up to `steps`
//! hops, choosing a uniform-random out-neighbour at every step. The output is a
//! flat `(walk_id, step, node)` triple stream, ready to feed node2vec-style
//! embedding pipelines. A walk that reaches a node with no out-neighbour stops
//! early (its last emitted step is a dead end).
//!
//! Determinism (spec §Determinism): each walk draws from a stream of its own,
//! the ChaCha stream numbered by its `walk_id` under the one seed, so a given
//! `seed` reproduces the exact same walks on any machine and any thread count,
//! and the walks are taken in parallel (URSA-44). `seed = None` uses a fixed
//! default, so an unseeded run is reproducible too.

use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;

use super::rng::DEFAULT_SEED;
use crate::parallel::*;
use crate::topology::{EdgeMask, Topology};

/// A flat column-oriented walk table; the three vectors are row-aligned. `node`
/// holds dense `u32` indices — translation to user ids happens at the Arrow
/// boundary in `ursa-engine`.
pub struct Walks {
    pub walk_id: Vec<i64>,
    pub step: Vec<i64>,
    pub node: Vec<u32>,
}

/// Generate random walks (following out-edges) from each start node. Out-of-range
/// start ids are skipped. `walk_id` numbers the walks `0..` in generation order
/// (all `walks_per_node` walks of the first start, then the next start, …).
pub fn random_walk(
    topo: &Topology,
    starts: &[u32],
    steps: u32,
    walks_per_node: u32,
    seed: Option<u64>,
) -> Walks {
    random_walk_masked(topo, None, starts, steps, walks_per_node, seed)
}

/// [`random_walk`] over the subgraph view `mask` (`None`: the whole graph): each
/// step picks uniformly among the kept out-edges, and a node with none is a dead
/// end.
pub fn random_walk_masked(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    starts: &[u32],
    steps: u32,
    walks_per_node: u32,
    seed: Option<u64>,
) -> Walks {
    let n = topo.n_nodes();
    let out = topo.out();
    let seed = seed.unwrap_or(DEFAULT_SEED);
    let starts: Vec<u32> = starts
        .iter()
        .copied()
        .filter(|&s| (s as usize) < n)
        .collect();
    let per_start = walks_per_node as usize;
    let walks = starts.len() * per_start;
    // A masked walk reads edge rows: build them before the loop, not inside
    // a worker.
    if mask.is_some() {
        let _ = &out.edge_ids[..];
    }

    // The nodes of walk `id`, its start first, appended to `nodes`.
    let walk = |id: usize, nodes: &mut Vec<u32>, kept: &mut Vec<u32>| {
        let mut rng = ChaCha8Rng::seed_from_u64(seed);
        rng.set_stream(id as u64);
        let mut cur = starts[id / per_start];
        nodes.push(cur);
        for _ in 0..steps {
            // The neighbours to pick from are counted first: unmasked, that
            // takes no decode of a compressed segment, only the pick does.
            let n_nbrs = match mask {
                None => out.degree(cur) as usize,
                Some(m) => {
                    kept.clear();
                    out.for_each_neighbor_row(cur, |v, e| {
                        if m.keep(e) {
                            kept.push(v);
                        }
                    });
                    kept.len()
                }
            };
            if n_nbrs == 0 {
                break; // dead end — the walk stops here
            }
            // Sampled as a u64, not a usize: `gen_range` over usize draws
            // 64 bits on 64-bit targets and 32 on wasm32, so the same seed
            // would walk differently in the browser.
            let k = rng.gen_range(0..n_nbrs as u64) as usize;
            cur = match mask {
                None => out.nth_neighbor(cur, k).expect("a slot of the segment"),
                Some(_) => kept[k],
            };
            nodes.push(cur);
        }
    };

    // Runs of consecutive walks, each run one task: its walks' nodes end to
    // end, and each walk's length. The runs are joined in order, so the rows
    // are those of taking the walks one after another.
    let runs: Vec<(Vec<u32>, Vec<u32>)> = (0..walks.div_ceil(WALKS_PER_TASK))
        .into_par_iter()
        .map(|r| {
            let lo = r * WALKS_PER_TASK;
            let hi = (lo + WALKS_PER_TASK).min(walks);
            let mut nodes = Vec::with_capacity((hi - lo) * (steps as usize + 1));
            let mut lens = Vec::with_capacity(hi - lo);
            let mut kept = Vec::new();
            for id in lo..hi {
                let before = nodes.len();
                walk(id, &mut nodes, &mut kept);
                lens.push((nodes.len() - before) as u32);
            }
            (nodes, lens)
        })
        .collect();

    let rows = runs.iter().map(|(nodes, _)| nodes.len()).sum();
    let mut walk_id = Vec::with_capacity(rows);
    let mut step_col = Vec::with_capacity(rows);
    let mut node_col = Vec::with_capacity(rows);
    let mut id = 0i64;
    for (nodes, lens) in runs {
        for len in lens {
            walk_id.extend(std::iter::repeat_n(id, len as usize));
            step_col.extend(0..i64::from(len));
            id += 1;
        }
        node_col.extend_from_slice(&nodes);
    }

    Walks {
        walk_id,
        step: step_col,
        node: node_col,
    }
}

/// How many consecutive walks one task takes. A constant: the walks do not
/// depend on it (each has its own stream), only how the work is shared.
const WALKS_PER_TASK: usize = 256;

#[cfg(test)]
mod tests {
    use super::*;

    /// 0 -> 1 -> 2 -> 3 (a directed line, one choice at each step).
    fn line() -> Topology {
        Topology::build(4, vec![0, 1, 2], vec![1, 2, 3])
    }

    #[test]
    fn walk_follows_the_only_path() {
        // From 0, the single out-edge at each step forces the walk 0,1,2,3.
        let w = random_walk(&line(), &[0], 3, 1, Some(42));
        assert_eq!(w.walk_id, vec![0, 0, 0, 0]);
        assert_eq!(w.step, vec![0, 1, 2, 3]);
        assert_eq!(w.node, vec![0, 1, 2, 3]);
    }

    #[test]
    fn walk_stops_at_a_dead_end() {
        // Node 3 has no out-edges; a walk starting at 2 goes 2,3 then stops even
        // though 5 steps were requested.
        let w = random_walk(&line(), &[2], 5, 1, Some(1));
        assert_eq!(w.node, vec![2, 3]);
        assert_eq!(w.step, vec![0, 1]);
    }

    #[test]
    fn multiple_walks_per_node_get_distinct_ids() {
        let w = random_walk(&line(), &[0], 2, 3, Some(7));
        // Three walks, each 3 rows (steps 0,1,2): ids 0,0,0,1,1,1,2,2,2.
        assert_eq!(w.walk_id, vec![0, 0, 0, 1, 1, 1, 2, 2, 2]);
    }

    #[test]
    fn deterministic_given_a_seed() {
        // A branching graph so the RNG actually chooses: 0 -> {1,2,3}.
        let t = Topology::build(4, vec![0, 0, 0], vec![1, 2, 3]);
        let a = random_walk(&t, &[0], 1, 10, Some(99));
        let b = random_walk(&t, &[0], 1, 10, Some(99));
        assert_eq!(a.node, b.node);
    }

    /// Each walk has its own stream: a walk is the same whatever walks are
    /// taken with it, so many starts give the walks each start gives alone
    /// under the walk ids it has there, and a pool of any size gives the
    /// same rows.
    #[test]
    fn walks_have_their_own_streams_on_any_thread_count() {
        // A ring with chords: every node has three out-neighbours.
        let n = 500u32;
        let (src, dst): (Vec<u32>, Vec<u32>) = (0..n)
            .flat_map(|u| {
                [
                    (u, (u + 1) % n),
                    (u, (u * 7 + 3) % n),
                    (u, (u * 13 + 5) % n),
                ]
            })
            .unzip();
        let t = Topology::build(n as usize, src, dst);
        let starts: Vec<u32> = (0..n).collect();
        let all = random_walk(&t, &starts, 6, 3, Some(11));
        assert_eq!(all.node.len(), n as usize * 3 * 7);
        // The same rows from pools of one and of five threads.
        for threads in [1, 5] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap();
            let again = pool.install(|| random_walk(&t, &starts, 6, 3, Some(11)));
            assert_eq!(again.node, all.node, "{threads} threads");
            assert_eq!(again.walk_id, all.walk_id);
            assert_eq!(again.step, all.step);
        }
        // Walk ids and steps count up as the walks are listed.
        assert!(all
            .walk_id
            .chunks(7)
            .enumerate()
            .all(|(i, c)| c == [i as i64; 7]));
        assert!(all.step.chunks(7).all(|c| c == [0, 1, 2, 3, 4, 5, 6]));
        // Another seed walks differently; not every walk of a start is the same.
        assert_ne!(random_walk(&t, &starts, 6, 3, Some(12)).node, all.node);
        assert_ne!(all.node[..7], all.node[7..14]);
    }

    #[test]
    fn out_of_range_start_is_skipped() {
        let w = random_walk(&line(), &[99], 3, 1, None);
        assert!(w.node.is_empty());
    }

    #[test]
    fn masked_walks_skip_dropped_edges() {
        // 0 -> {1, 2, 3}; keep only 0->3, so every first step lands on 3.
        let t = Topology::build(4, vec![0, 0, 0], vec![1, 2, 3]);
        let m = EdgeMask::from_bools(&[false, false, true]);
        let w = random_walk_masked(&t, Some(&m), &[0], 2, 5, Some(3));
        assert!(w
            .node
            .iter()
            .enumerate()
            .all(|(i, &v)| w.step[i] != 1 || v == 3));
        // With no kept out-edge the start is a dead end.
        let none = EdgeMask::from_bools(&[false, false, false]);
        assert_eq!(
            random_walk_masked(&t, Some(&none), &[0], 2, 1, None).node,
            vec![0]
        );
    }
}
