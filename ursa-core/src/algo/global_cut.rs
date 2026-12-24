//! The global minimum cut: the lightest set of edges whose removal splits
//! the whole graph, read as undirected, in two.
//!
//! Stoer and Wagner's algorithm (1997), which NetworkX's `stoer_wagner` runs,
//! visits the nodes so that each next one has the most edge weight to those
//! already visited, after which the last two nodes can be contracted: one pass
//! of `O(m + n log n)` for every node. This is Nagamochi, Ono and Ibaraki's
//! refinement of it (1994), which contracts every edge the same pass certifies.
//! While `v` is visited, an edge to an unvisited `w` that brings the weight
//! between `w` and the visited nodes to `r` shows that no cut lighter than `r`
//! separates the two; if `r` is no less than the lightest cut known, `v` and `w`
//! are one node from then on. Each pass also:
//!
//! - knows some cuts: each single (contracted) node against the rest, and the
//!   visited nodes against the rest at every point of the pass;
//! - contracts an edge that carries at least half of all the weight at one of
//!   its ends (Padberg and Rinaldi 1990): moving that end across a cut to the
//!   other end makes the cut no heavier, so only the cut around that end alone,
//!   which is known, is lost. That shortens long chains.
//!
//! The last node of a pass is always contracted, so there are at most `n`
//! passes, as in Stoer and Wagner, and the result is exact. Real graphs have a
//! node of small degree, and take a few passes. A graph that does not (a large
//! regular lattice) can take many, so the work is capped
//! ([`GLOBAL_CUT_MAX_WORK`]), counted in edges read and so the same on every
//! run.
//!
//! Nodes are taken in the order of their original ids and rows in edge order:
//! which of several minimum cuts is returned does not depend on a locality
//! relabel, and the pass is serial, so nor on threads.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, VecDeque};

use super::edge_betweenness::kept_ends;
use crate::topology::{EdgeMask, Topology};

/// The most edge ends and nodes [`global_min_cut`] reads over all its passes
/// before it gives up, as the engine calls it: about a minute. It leaves room
/// for a pass for every node of a graph of tens of thousands, and for hundreds
/// over one of millions.
pub const GLOBAL_CUT_MAX_WORK: u64 = 10_000_000_000;

/// A minimum cut of a graph.
#[derive(Debug, Clone, PartialEq)]
pub struct GlobalMinCut {
    /// The total weight of the rows between the two sides, in edge order;
    /// `None` when there is no cut, with fewer than two nodes.
    pub weight: Option<f64>,
    /// The side, 0 or 1, of each node: 0 for the first in the order of the
    /// original ids, and for a node left out.
    pub side: Vec<u8>,
}

/// [`global_min_cut`] gave up: the graph is too large and too evenly
/// connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooMuchWork {
    /// The nodes it started with...
    pub nodes: usize,
    /// ...and how many were left to contract.
    pub left: usize,
}

/// A weighted graph without self-loops or parallel edges, each edge at both
/// its ends.
struct Contracted {
    offsets: Vec<usize>,
    edges: Vec<(u32, f64)>,
}

impl Contracted {
    fn n(&self) -> usize {
        self.offsets.len() - 1
    }

    fn edges(&self, v: u32) -> &[(u32, f64)] {
        &self.edges[self.offsets[v as usize]..self.offsets[v as usize + 1]]
    }

    /// The graph of `rows` (two ends and a weight above 0) over `n` nodes.
    fn new(n: usize, rows: impl Iterator<Item = (u32, u32, f64)> + Clone) -> Contracted {
        let mut offsets = vec![0usize; n + 1];
        for (u, v, _) in rows.clone() {
            offsets[u as usize + 1] += 1;
            offsets[v as usize + 1] += 1;
        }
        for i in 0..n {
            offsets[i + 1] += offsets[i];
        }
        let mut fill = offsets.clone();
        let mut edges = vec![(0u32, 0.0f64); offsets[n]];
        for (u, v, w) in rows {
            for (a, b) in [(u, v), (v, u)] {
                edges[fill[a as usize]] = (b, w);
                fill[a as usize] += 1;
            }
        }
        let apart = Contracted { offsets, edges };
        // Parallel edges as one.
        let same: Vec<u32> = (0..n as u32).collect();
        apart.contract(&same, n)
    }

    /// This graph with each node `v` made part of `into[v]`, of `k` nodes.
    fn contract(&self, into: &[u32], k: usize) -> Contracted {
        // The nodes grouped by the one they become.
        let mut start = vec![0usize; k + 1];
        for &c in into {
            start[c as usize + 1] += 1;
        }
        for i in 0..k {
            start[i + 1] += start[i];
        }
        let mut fill = start.clone();
        let mut members = vec![0u32; into.len()];
        for (v, &c) in into.iter().enumerate() {
            members[fill[c as usize]] = v as u32;
            fill[c as usize] += 1;
        }
        let mut offsets = Vec::with_capacity(k + 1);
        offsets.push(0);
        let mut edges: Vec<(u32, f64)> = Vec::new();
        // Where this node's edge to each other is, if at or past its first.
        let mut at = vec![usize::MAX; k];
        for c in 0..k {
            let first = edges.len();
            for &v in &members[start[c]..start[c + 1]] {
                for &(w, weight) in self.edges(v) {
                    let d = into[w as usize] as usize;
                    if d == c {
                        continue;
                    }
                    if at[d] != usize::MAX && at[d] >= first {
                        edges[at[d]].1 += weight;
                    } else {
                        at[d] = edges.len();
                        edges.push((d as u32, weight));
                    }
                }
            }
            offsets.push(edges.len());
        }
        Contracted { offsets, edges }
    }

    /// Which nodes node 0 reaches, and how many.
    fn reached(&self) -> (Vec<bool>, usize) {
        let mut seen = vec![false; self.n()];
        seen[0] = true;
        let mut queue = vec![0u32];
        let mut at = 0;
        while at < queue.len() {
            for &(w, _) in self.edges(queue[at]) {
                if !std::mem::replace(&mut seen[w as usize], true) {
                    queue.push(w);
                }
            }
            at += 1;
        }
        (seen, queue.len())
    }
}

/// The representative of `v`'s set, halving the path to it.
fn find(parent: &mut [u32], mut v: u32) -> u32 {
    while parent[v as usize] != v {
        parent[v as usize] = parent[parent[v as usize] as usize];
        v = parent[v as usize];
    }
    v
}

fn union(parent: &mut [u32], a: u32, b: u32) {
    let (a, b) = (find(parent, a), find(parent, b));
    // The smaller stays, so the sets are numbered by their first nodes.
    parent[a.max(b) as usize] = a.min(b);
}

/// One pass from node 0: the nodes in the order visited, uniting in `parent`
/// the ends of the edges no cut lighter than `best` separates.
///
/// Weights to the visited nodes count up to `best` only: nodes that have that
/// much are taken in the order they got there, without a heap, and the edges
/// are certified just the same (Henzinger, Noe, Schulz and Strash 2018).
fn scan(g: &Contracted, best: f64, parent: &mut [u32]) -> (Vec<u32>, Vec<f64>) {
    let n = g.n();
    let mut order = Vec::with_capacity(n);
    // Each node's weight to the nodes visited before it.
    let mut r = vec![0.0f64; n];
    let mut visited = vec![false; n];
    let mut ready: VecDeque<u32> = VecDeque::new();
    // Weights are finite and above 0, so their bits compare as they do.
    let mut heap: BinaryHeap<(u64, Reverse<u32>)> = BinaryHeap::new();
    let mut v = 0u32;
    let mut last = (0, 0);
    loop {
        visited[v as usize] = true;
        order.push(v);
        for &(w, weight) in g.edges(v) {
            if visited[w as usize] {
                continue;
            }
            let before = r[w as usize];
            let after = before + weight;
            r[w as usize] = after;
            if after >= best {
                union(parent, v, w);
                if before < best {
                    ready.push_back(w);
                }
            } else {
                heap.push((after.to_bits(), Reverse(w)));
            }
            last = (v, w);
        }
        v = loop {
            let next = ready.pop_front();
            match next.or_else(|| heap.pop().map(|(_, Reverse(w))| w)) {
                None => {
                    // All its weight is to visited nodes, which is no less
                    // than `best`: certified, but for rounding.
                    union(parent, last.0, last.1);
                    return (order, r);
                }
                Some(w) if !visited[w as usize] => break w,
                Some(_) => {}
            }
        };
    }
}

/// A cut of least total weight of the graph of the rows `mask` keeps, read as
/// undirected, over the nodes `keep` accepts (a node left out has no kept row).
/// `weights[e]` is row `e`'s weight, finite and at least 0; `None` is 1 per
/// row. Rows between the same two nodes, whichever way they run, add up, and a
/// self-loop is on neither side.
///
/// A graph in several components, rows of weight 0 aside, has a cut of weight
/// 0: the component of the first node against the rest.
///
/// # Errors
///
/// When the edges and nodes read would exceed `max_work` (see the module docs).
pub fn global_min_cut(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    weights: Option<&[f64]>,
    keep: impl Fn(u32) -> bool,
    max_work: u64,
) -> Result<GlobalMinCut, TooMuchWork> {
    let mut side = vec![0u8; topo.n_nodes()];
    // The kept nodes in node order, and each node's place among them.
    let nodes: Vec<u32> = (0..topo.n_nodes() as u32)
        .map(|o| topo.node_of_original(o))
        .filter(|&v| keep(v))
        .collect();
    let n = nodes.len();
    if n < 2 {
        return Ok(GlobalMinCut { weight: None, side });
    }
    let mut place = vec![u32::MAX; topo.n_nodes()];
    for (i, &v) in nodes.iter().enumerate() {
        place[v as usize] = i as u32;
    }
    let ends = kept_ends(topo, mask);
    let weight_of = |e: usize| weights.map_or(1.0, |w| w[e]);
    let rows = ends.iter().enumerate().filter_map(|(e, &(u, v))| {
        let w = weight_of(e);
        (u != v && w > 0.0).then(|| (place[u as usize], place[v as usize], w))
    });
    let first = Contracted::new(n, rows);
    let (reached, count) = first.reached();
    let mut other: Vec<bool> = if count < n {
        reached.into_iter().map(|r| !r).collect()
    } else {
        lightest(first, max_work)?
    };
    if other[0] {
        other.iter_mut().for_each(|o| *o = !*o);
    }
    for (&v, &o) in nodes.iter().zip(&other) {
        side[v as usize] = u8::from(o);
    }
    let weight = (ends.iter().enumerate())
        .filter(|(_, (u, v))| u != v && side[*u as usize] != side[*v as usize])
        .map(|(e, _)| weight_of(e))
        // From 0.0: the sum of no rows is -0.0.
        .fold(0.0, |a, b| a + b);
    Ok(GlobalMinCut {
        weight: Some(weight),
        side,
    })
}

/// The nodes on one side of a cut of least weight of a connected graph of two
/// nodes or more.
fn lightest(mut g: Contracted, max_work: u64) -> Result<Vec<bool>, TooMuchWork> {
    let n = g.n();
    // The node of `g` each node is part of.
    let mut label: Vec<u32> = (0..n as u32).collect();
    let mut best = f64::INFINITY;
    let mut side = vec![false; n];
    let mut work = 0u64;
    while g.n() > 1 {
        let k = g.n();
        work += (k + g.edges.len()) as u64;
        if work > max_work {
            return Err(TooMuchWork { nodes: n, left: k });
        }
        // The cuts around one node.
        let degree: Vec<f64> = (0..k as u32)
            .map(|v| g.edges(v).iter().map(|e| e.1).sum())
            .collect();
        let (v, &least) = (degree.iter().enumerate())
            .min_by(|a, b| a.1.total_cmp(b.1))
            .expect("a node");
        if least < best {
            best = least;
            side = label.iter().map(|&l| l as usize == v).collect();
        }
        let mut parent: Vec<u32> = (0..k as u32).collect();
        // The edges with half the weight at an end. An end that took part in
        // a contraction has another weight now, so it is not tested.
        let mut merged = vec![false; k];
        for v in 0..k as u32 {
            if merged[v as usize] {
                continue;
            }
            let half = degree[v as usize] / 2.0;
            if let Some(&(w, _)) = g.edges(v).iter().find(|e| e.1 >= half) {
                union(&mut parent, v, w);
                merged[v as usize] = true;
                merged[w as usize] = true;
            }
        }
        let (order, r) = scan(&g, best, &mut parent);
        // The lightest cut between the nodes visited so far and the rest. It
        // is a running sum, so its weight is taken again from its edges.
        let (mut crossing, mut lightest, mut upto) = (0.0, f64::INFINITY, 0);
        for (i, &v) in order[..k - 1].iter().enumerate() {
            crossing += degree[v as usize] - 2.0 * r[v as usize];
            if crossing < lightest {
                (lightest, upto) = (crossing, i + 1);
            }
        }
        if lightest < best {
            let mut inside = vec![false; k];
            order[..upto]
                .iter()
                .for_each(|&v| inside[v as usize] = true);
            let weight: f64 = (order[..upto].iter())
                .flat_map(|&v| g.edges(v))
                .filter(|e| !inside[e.0 as usize])
                .map(|e| e.1)
                .sum();
            if weight < best {
                best = weight;
                side = label.iter().map(|&l| inside[l as usize]).collect();
            }
        }
        // Contract, the new nodes in the order of their first ones.
        let mut next = 0;
        let mut into = vec![0u32; k];
        for v in 0..k as u32 {
            let root = find(&mut parent, v);
            into[v as usize] = if root == v {
                next += 1;
                next - 1
            } else {
                into[root as usize]
            };
        }
        label.iter_mut().for_each(|l| *l = into[*l as usize]);
        g = g.contract(&into, next as usize);
    }
    Ok(side)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::topology::NodeOrder;

    fn random(seed: u64) -> impl FnMut(u32) -> u32 {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        move |k| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            ((x >> 20) % u64::from(k)) as u32
        }
    }

    fn all(_: u32) -> bool {
        true
    }

    /// The weight against every split of small random multigraphs; the sides
    /// are such a split; relabelled, the same one.
    #[test]
    fn matches_brute_force() {
        let mut connected = 0;
        for case in 0..3000u64 {
            let mut next = random(case + 1);
            let n = 2 + next(8);
            let m = next(4 * n);
            let rows: Vec<(u32, u32)> = (0..m).map(|_| (next(n), next(n))).collect();
            let weights: Option<Vec<f64>> = match case % 3 {
                0 => None,
                1 => Some((0..m).map(|_| f64::from(next(6))).collect()),
                _ => Some((0..m).map(|_| f64::from(1 + next(1000)) / 7.0).collect()),
            };
            let w = |e: usize| weights.as_ref().map_or(1.0, |w| w[e]);
            let cut = |s: u32| -> f64 {
                (rows.iter().enumerate())
                    .filter(|(_, r)| (s >> r.0 ^ s >> r.1) & 1 == 1)
                    .map(|(e, _)| w(e))
                    .fold(0.0, |a, b| a + b)
            };
            // Node 0 on side 0.
            let best = (1..1u32 << (n - 1))
                .map(|s| cut(s << 1))
                .fold(f64::INFINITY, f64::min);
            let (src, dst): (Vec<u32>, Vec<u32>) = rows.iter().copied().unzip();
            let t = Topology::build(n as usize, src.clone(), dst.clone());
            let got = global_min_cut(&t, None, weights.as_deref(), all, u64::MAX).unwrap();
            let s = got.side.iter().rev().fold(0, |s, &b| s << 1 | u32::from(b));
            assert!(s & 1 == 0 && s != 0, "{:?}", got.side);
            assert_eq!(got.weight, Some(cut(s)));
            assert!(
                (cut(s) - best).abs() < 1e-9,
                "{rows:?} {weights:?} {got:?} {best}"
            );
            connected += usize::from(best > 0.0);
            let moved = Topology::build_ordered(n as usize, src, dst, NodeOrder::InDegree);
            let other = global_min_cut(&moved, None, weights.as_deref(), all, u64::MAX).unwrap();
            let side = (0..n).map(|v| other.side[moved.node_of_original(v) as usize]);
            assert_eq!(side.collect::<Vec<_>>(), got.side);
            assert_eq!(other.weight, got.weight);
        }
        assert!(connected > 1000, "{connected}");
    }

    /// Larger graphs, against the least of the maximum flows from node 0 to
    /// each other node.
    #[test]
    fn matches_maximum_flows() {
        for case in 0..60u64 {
            let mut next = random(case + 77);
            let n = 20 + next(40);
            // A ring, so that it is connected, two halves, and few edges
            // between them.
            let mut rows: Vec<(u32, u32)> = (0..n).map(|v| (v, (v + 1) % n)).collect();
            for _ in 0..n * (1 + next(6)) {
                let (a, b) = (next(n), next(n));
                if a % 2 == b % 2 || next(10) == 0 {
                    rows.push((a, b));
                }
            }
            let weights: Vec<f64> = rows.iter().map(|_| f64::from(1 + next(5))).collect();
            let (src, dst) = rows.iter().copied().unzip();
            let t = Topology::build(n as usize, src, dst);
            for w in [None, Some(weights.as_slice())] {
                let best = (1..n)
                    .map(|v| {
                        let both = crate::Direction::Both;
                        crate::algo::max_flow(&t, None, w, 0, v, both)
                            .unwrap()
                            .value
                    })
                    .fold(f64::INFINITY, f64::min);
                let got = global_min_cut(&t, None, w, all, u64::MAX).unwrap();
                assert_eq!(got.weight, Some(best), "case {case}");
            }
        }
    }

    #[test]
    fn small_and_disconnected() {
        let cut = |t: &Topology, w: Option<&[f64]>| {
            let c = global_min_cut(t, None, w, all, u64::MAX).unwrap();
            (c.weight, c.side)
        };
        assert_eq!(
            cut(&Topology::build(0, vec![], vec![]), None),
            (None, vec![])
        );
        assert_eq!(
            cut(&Topology::build(1, vec![0], vec![0]), None),
            (None, vec![0])
        );
        assert_eq!(
            cut(&Topology::build(3, vec![], vec![]), None),
            (Some(0.0), vec![0, 1, 1])
        );
        // A row of weight 0 joins nothing.
        let t = Topology::build(4, vec![2, 0, 3], vec![0, 1, 1]);
        assert_eq!(
            cut(&t, Some(&[1.0, 0.0, 1.0])),
            (Some(0.0), vec![0, 1, 0, 1])
        );
        // A node left out is on no side.
        let mask = EdgeMask::from_bools(&[true, false, false]);
        let c = global_min_cut(&t, Some(&mask), None, |v| v != 1 && v != 3, u64::MAX).unwrap();
        assert_eq!((c.weight, c.side), (Some(1.0), vec![0, 0, 1, 0]));
    }

    /// A long cycle takes few passes, and the limit stops a run.
    #[test]
    fn a_long_cycle_and_the_limit() {
        let n = 200_000u32;
        let t = Topology::build(
            n as usize,
            (0..n).collect(),
            (0..n).map(|v| (v + 1) % n).collect(),
        );
        let c = global_min_cut(&t, None, None, all, 20 * u64::from(n)).unwrap();
        assert_eq!(c.weight, Some(2.0));
        let e = global_min_cut(&t, None, None, all, 10).unwrap_err();
        assert_eq!(
            e,
            TooMuchWork {
                nodes: 200_000,
                left: 200_000
            }
        );
    }
}
