//! Degree-preserving randomization by double edge swaps (URSA-194), the null
//! model behind "is this more than the degrees alone would give?".

use super::generate::{room, OutOfMemory};
use super::rng::SplitMix64;
use super::triangle::undirected_view;
use crate::topology::{EdgeMask, Topology};

/// Attempted swaps per edge when a call does not say: python-igraph's
/// `Graph.rewire`, 10 times the number of edges.
const SWAPS_PER_EDGE: u64 = 10;

/// The simple graph of `topo`'s edges with its ends swapped at random: edges
/// as sources and destinations.
///
/// `directed`, the edges are the distinct `u -> v`, and every node keeps its
/// out-degree and its in-degree; otherwise the distinct pairs, and every node
/// keeps its number of neighbours. Self-loops are left out either way.
///
/// `swaps` attempts are made. Each picks two edges `a - b` and `c - d` and
/// makes them `a - d` and `c - b` (undirected, the second edge is first turned
/// round with chance 1/2), unless that would make a self-loop or an edge there
/// is already. A refused swap still counts: leaving the graph as it is that
/// often is what makes every graph the swaps reach equally likely in the end.
pub fn rewire(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    directed: bool,
    swaps: Option<u64>,
    seed: u64,
) -> Result<(Vec<u32>, Vec<u32>), OutOfMemory> {
    let (mut src, mut dst) = match directed {
        true => directed_edges(topo, mask),
        false => undirected_edges(topo, mask),
    };
    let n = src.len() as u64;
    if n < 2 {
        return Ok((src, dst));
    }
    let key = |a: u32, b: u32| match directed || a < b {
        true => u64::from(a) << 32 | u64::from(b),
        false => u64::from(b) << 32 | u64::from(a),
    };
    let mut edges = KeySet::with_room(n)?;
    for (&a, &b) in src.iter().zip(&dst) {
        edges.insert(key(a, b));
    }
    let mut rng = SplitMix64::stream(seed, 0);
    for _ in 0..swaps.unwrap_or(n * SWAPS_PER_EDGE) {
        let (i, j) = (rng.below_u64(n) as usize, rng.below_u64(n) as usize);
        let turn = !directed && rng.next_u64() >> 63 == 1;
        let (a, b) = (src[i], dst[i]);
        let (c, d) = match turn {
            true => (dst[j], src[j]),
            false => (src[j], dst[j]),
        };
        // Swapping an edge with itself, or two that share an end, would make
        // an edge there is already or a self-loop, so it is refused here too.
        if a == d || c == b || edges.contains(key(a, d)) || edges.contains(key(c, b)) {
            continue;
        }
        edges.remove(key(a, b));
        edges.remove(key(c, d));
        edges.insert(key(a, d));
        edges.insert(key(c, b));
        (src[i], dst[i]) = (a, d);
        (src[j], dst[j]) = (c, b);
    }
    Ok((src, dst))
}

/// The distinct edges `u -> v`, `u != v`, by source then target.
fn directed_edges(topo: &Topology, mask: Option<&EdgeMask>) -> (Vec<u32>, Vec<u32>) {
    let (mut src, mut dst) = (Vec::new(), Vec::new());
    let mut targets = Vec::new();
    for u in 0..topo.n_nodes() as u32 {
        targets.clear();
        topo.out().for_each_neighbor_row(u, |v, e| {
            if v != u && mask.is_none_or(|m| m.keep(e)) {
                targets.push(v);
            }
        });
        targets.sort_unstable();
        targets.dedup();
        src.resize(src.len() + targets.len(), u);
        dst.extend_from_slice(&targets);
    }
    (src, dst)
}

/// The pairs `u < v` joined either way, by `u` then `v`.
fn undirected_edges(topo: &Topology, mask: Option<&EdgeMask>) -> (Vec<u32>, Vec<u32>) {
    let view = undirected_view(topo, mask);
    let adj = view.get();
    let (mut src, mut dst) = (Vec::new(), Vec::new());
    for u in 0..topo.n_nodes() as u32 {
        for &v in adj.neighbors(u).iter().filter(|v| **v > u) {
            src.push(u);
            dst.push(v);
        }
    }
    (src, dst)
}

/// A set of edges that takes and gives up members: open addressing with linear
/// probing, at most half full. No edge is `u64::MAX`, which joins one node to
/// itself.
struct KeySet {
    slots: Vec<u64>,
    shift: u32,
}

const EMPTY: u64 = u64::MAX;

impl KeySet {
    fn with_room(n: u64) -> Result<Self, OutOfMemory> {
        let len = (2 * n).next_power_of_two();
        let mut slots = room(len)?;
        slots.resize(len as usize, EMPTY);
        Ok(KeySet {
            slots,
            shift: 64 - len.trailing_zeros(),
        })
    }

    fn home(&self, key: u64) -> usize {
        (key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> self.shift) as usize
    }

    fn next(&self, slot: usize) -> usize {
        (slot + 1) & (self.slots.len() - 1)
    }

    /// The slot that holds `key`, or the empty one where it would go.
    fn find(&self, key: u64) -> usize {
        let mut at = self.home(key);
        while self.slots[at] != key && self.slots[at] != EMPTY {
            at = self.next(at);
        }
        at
    }

    fn contains(&self, key: u64) -> bool {
        self.slots[self.find(key)] == key
    }

    fn insert(&mut self, key: u64) {
        let at = self.find(key);
        self.slots[at] = key;
    }

    /// Remove `key`, a member, moving back the keys after it that a probe
    /// could then no longer reach.
    fn remove(&mut self, key: u64) {
        let mut hole = self.find(key);
        debug_assert_eq!(self.slots[hole], key);
        let mask = self.slots.len() - 1;
        let mut at = self.next(hole);
        while self.slots[at] != EMPTY {
            // It may move if its home is not after the hole.
            let from_home = at.wrapping_sub(self.home(self.slots[at])) & mask;
            if from_home >= at.wrapping_sub(hole) & mask {
                self.slots[hole] = self.slots[at];
                hole = at;
            }
            at = self.next(at);
        }
        self.slots[hole] = EMPTY;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    #[test]
    fn the_set_is_a_hash_set() {
        let mut rng = SplitMix64::stream(3, 0);
        let mut set = KeySet::with_room(64).unwrap();
        let mut want = HashSet::new();
        for _ in 0..200_000 {
            let key = rng.below_u64(200);
            assert_eq!(set.contains(key), want.contains(&key));
            if want.remove(&key) {
                set.remove(key);
            } else if want.len() < 64 {
                want.insert(key);
                set.insert(key);
            }
        }
        assert!((0..200).all(|k| set.contains(k) == want.contains(&k)));
    }

    /// Every simple graph with the degrees comes out as often; which those are
    /// is found by trying every graph of five nodes.
    #[test]
    fn swaps_reach_every_graph_equally() {
        let pairs: Vec<(u32, u32)> = (0..5).flat_map(|v| (0..v).map(move |u| (u, v))).collect();
        let degrees = |edges: &[(u32, u32)]| {
            let mut d = [0; 5];
            for &(u, v) in edges {
                d[u as usize] += 1;
                d[v as usize] += 1;
            }
            d
        };
        let start = [(0, 1), (1, 2), (0, 3), (2, 4)];
        let graphs = (0u32..1 << pairs.len())
            .map(|bits| {
                let chosen = pairs.iter().enumerate();
                let chosen = chosen.filter(|(i, _)| bits >> i & 1 == 1);
                chosen.map(|(_, p)| *p).collect::<Vec<_>>()
            })
            .filter(|edges| degrees(edges) == degrees(&start))
            .count();
        let (src, dst) = start.iter().copied().unzip();
        let topo = Topology::build(5, src, dst);
        let mut found: HashMap<Vec<(u32, u32)>, u32> = HashMap::new();
        let runs = 20_000;
        for seed in 0..runs {
            let (s, d) = rewire(&topo, None, false, None, seed).unwrap();
            let mut edges: Vec<_> = s
                .into_iter()
                .zip(d)
                .map(|(a, b)| (a.min(b), a.max(b)))
                .collect();
            edges.sort_unstable();
            assert_eq!(degrees(&edges), degrees(&start));
            *found.entry(edges).or_default() += 1;
        }
        assert_eq!(found.len(), graphs);
        let mean = runs as f64 / graphs as f64;
        for (edges, n) in found {
            assert!(
                (f64::from(n) - mean).abs() < 5.0 * mean.sqrt(),
                "{edges:?}: {n} of {mean}"
            );
        }
    }
}
