//! k-core decomposition: each node's core number.
//!
//! The k-core of a graph is its largest subgraph in which every node has at
//! least `k` neighbours; a node's core number is the largest `k` whose k-core
//! holds it. This is Batagelj and Zaveršnik's bucket peeling ("An O(m)
//! Algorithm for Cores Decomposition of Networks", 2003), the algorithm
//! behind NetworkX's `core_number` and igraph's `coreness`: the nodes sit in
//! buckets by their current degree, and the node of least degree is removed
//! first, each removal lowering its remaining neighbours' degrees by one
//! (never below the degree being peeled). Each node's degree when it is
//! removed is its core number. `O(n + m)` time; three `u32`s a node, and a
//! bucket per degree, besides the view.
//!
//! **Which degree.** The kernel reads the simple undirected view
//! ([`undirected_view`]): a node's degree is its number of distinct
//! neighbours, either way, as `triangle_count` and `clustering_coefficient`
//! read it. So parallel rows and a `u -> v` matched by a `v -> u` count once,
//! unlike `degree`, which counts every row; and a self-loop is dropped, where
//! NetworkX refuses a graph with one and igraph ignores it. On a simple graph
//! the core numbers are NetworkX's `core_number(U)`.
//!
//! The core numbers are a property of the graph, not of the order the
//! peeling takes nodes of equal degree in, so the result is the same on any
//! thread count and under any relabelling of the nodes.

use super::triangle::undirected_view;
use crate::topology::{EdgeMask, Topology, UndirectedCsr};

/// The core number of every node of `topo` over the edges `mask` keeps
/// (`None`: every row), read as undirected; dense-indexed. A node with no
/// edge is in the 0-core only.
pub fn core_number(topo: &Topology, mask: Option<&EdgeMask>) -> Vec<u32> {
    core_number_over(undirected_view(topo, mask).get())
}

/// The core numbers over a resolved undirected adjacency (sorted,
/// deduplicated, no self-loops).
pub fn core_number_over(adj: &UndirectedCsr) -> Vec<u32> {
    peel(adj).0
}

/// The core numbers over `adj`, and the nodes in the order the peeling
/// removed them: a degeneracy ordering, in which each node has at most as many
/// neighbours after it as the largest core number.
pub(super) fn peel(adj: &UndirectedCsr) -> (Vec<u32>, Vec<u32>) {
    let n = adj.offsets.len().saturating_sub(1);
    // `deg[v]`: v's degree among the nodes not yet removed, until v is
    // removed; then its core number.
    let mut deg: Vec<u32> = (0..n as u32).map(|v| adj.degree(v) as u32).collect();
    let max_deg = deg.iter().copied().max().unwrap_or(0) as usize;
    // `start[d]`: where the bucket of degree `d` begins in `vert`.
    let mut start = vec![0u32; max_deg + 2];
    for &d in &deg {
        start[d as usize + 1] += 1;
    }
    for d in 0..=max_deg {
        start[d + 1] += start[d];
    }
    // `vert`: the nodes by current degree; `pos[v]`: v's place in it.
    let mut vert = vec![0u32; n];
    let mut pos = vec![0u32; n];
    {
        let mut next = start.clone();
        for (v, &d) in deg.iter().enumerate() {
            let at = &mut next[d as usize];
            pos[v] = *at;
            vert[*at as usize] = v as u32;
            *at += 1;
        }
    }
    // Serial: each removal depends on the ones before it. A parallel form
    // (ParK, Dasari et al. 2014; PKC, Kabir and Madduri 2017) peels every
    // node of the current level at once, level by level, to the same core
    // numbers; it would go here.
    for i in 0..n {
        let v = vert[i];
        let dv = deg[v as usize];
        for &u in adj.neighbors(v) {
            let du = deg[u as usize];
            if du <= dv {
                continue;
            }
            // Move u to the front of its bucket, then shrink that bucket
            // past it: u is now one degree lower.
            let (pu, pw) = (pos[u as usize], start[du as usize]);
            let w = vert[pw as usize];
            if u != w {
                vert.swap(pu as usize, pw as usize);
                pos[u as usize] = pw;
                pos[w as usize] = pu;
            }
            start[du as usize] += 1;
            deg[u as usize] = du - 1;
        }
    }
    (deg, vert)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Core numbers by the definition: repeatedly strip every node of
    /// degree below k; a node's core number is the last k it survives.
    fn by_definition(adj: &UndirectedCsr) -> Vec<u32> {
        let n = adj.offsets.len() - 1;
        let mut core = vec![0u32; n];
        let mut alive = vec![true; n];
        for k in 1.. {
            loop {
                let mut changed = false;
                for v in 0..n {
                    let d = adj
                        .neighbors(v as u32)
                        .iter()
                        .filter(|&&u| alive[u as usize])
                        .count();
                    if alive[v] && d < k {
                        alive[v] = false;
                        changed = true;
                    }
                }
                if !changed {
                    break;
                }
            }
            if !alive.iter().any(|&a| a) {
                break;
            }
            for v in 0..n {
                if alive[v] {
                    core[v] = k as u32;
                }
            }
        }
        core
    }

    fn random_edges(n: u32, m: usize, seed: u64) -> (Vec<u32>, Vec<u32>) {
        let mut x = seed | 1;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        (0..m)
            .map(|_| ((next() % n as u64) as u32, (next() % n as u64) as u32))
            .unzip()
    }

    #[test]
    fn matches_the_definition_on_random_graphs() {
        for seed in 1..40u64 {
            let n = 5 + (seed as u32 * 7) % 40;
            let m = (seed as usize * 13) % 160;
            let (src, dst) = random_edges(n, m, seed);
            let topo = Topology::build(n as usize, src, dst);
            let got = core_number(&topo, None);
            assert_eq!(got, by_definition(topo.undirected()), "seed {seed}");
        }
    }

    #[test]
    fn small_graphs() {
        // A triangle with a tail and an isolated node: 0-1-2-0, 2-3; node 4.
        let t = Topology::build(5, vec![0, 1, 2, 2], vec![1, 2, 0, 3]);
        assert_eq!(core_number(&t, None), vec![2, 2, 2, 1, 0]);
        // Parallel, reciprocal rows and self-loops change nothing.
        let t = Topology::build(
            5,
            vec![0, 1, 1, 2, 2, 2, 3, 0],
            vec![1, 0, 2, 0, 3, 3, 3, 0],
        );
        assert_eq!(core_number(&t, None), vec![2, 2, 2, 1, 0]);
        // K4 is a 3-core.
        let t = Topology::build(4, vec![0, 0, 0, 1, 1, 2], vec![1, 2, 3, 2, 3, 3]);
        assert_eq!(core_number(&t, None), vec![3; 4]);
        assert!(core_number(&Topology::build(0, vec![], vec![]), None).is_empty());
    }

    #[test]
    fn the_mask_drops_rows() {
        // The triangle 0-1-2 with row 2 (2 -> 0) masked out is a path.
        let t = Topology::build(3, vec![0, 1, 2], vec![1, 2, 0]);
        let mask = EdgeMask::from_bools(&[true, true, false]);
        assert_eq!(core_number(&t, Some(&mask)), vec![1, 1, 1]);
    }
}
