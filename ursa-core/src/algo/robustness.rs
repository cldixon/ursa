//! Robustness to node removal: the attack curve of network science
//! (Albert, Jeong and Barabási 2000; Schneider et al. 2011).
//!
//! Nodes are removed one at a time in an order, and after each removal the
//! largest connected piece of what is left is measured, reading edges as
//! undirected (weak components). The orders:
//!
//! - [`AttackOrder::Degree`]: highest degree first, degrees taken once on
//!   the whole graph (a static, targeted attack).
//! - [`AttackOrder::Adaptive`]: highest degree first, degrees taken again
//!   after each removal, on what is left (the adaptive attack, which breaks a
//!   network faster).
//! - [`AttackOrder::Random`]: a seeded random order (failures, not an
//!   attack).
//! - [`AttackOrder::Scores`]: highest score first, by any per-node score the
//!   caller gives (passengers, PageRank, betweenness).
//!
//! A degree is the node's count of distinct neighbours, self-loops left out,
//! as `core_number` counts it. Ties go to the node first in the graph's own
//! order (its original id, so the order does not depend on how an index
//! numbered its nodes).
//!
//! The curve is computed backwards in one pass: the nodes are added back in
//! the reverse of their removal order to a union-find, so the largest piece
//! after each removal is known in O((n + m) α(n)) in all, not a component
//! search per removal.

use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;

use super::rng::{shuffled_order, DEFAULT_SEED};
use super::triangle::undirected_view;
use crate::topology::{EdgeMask, Topology, UndirectedCsr};

/// The order nodes are removed in (see the module docs).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AttackOrder<'a> {
    Degree,
    Adaptive,
    Random(Option<u64>),
    /// One score per node in dense order, highest removed first; a node with
    /// no score (`None`) or a NaN goes after every node with one.
    Scores(&'a [Option<f64>]),
}

/// The attack curve, per node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attack {
    /// The node's place in the removal order, from 1.
    pub removed: Vec<u32>,
    /// The size of the largest weak component left once the node, and every
    /// node removed before it, are gone (0 after the last).
    pub largest: Vec<u32>,
}

/// The removal order, as dense node numbers.
fn removal_order(topo: &Topology, adj: &UndirectedCsr, order: AttackOrder) -> Vec<u32> {
    let n = topo.n_nodes();
    let original = |v: u32| topo.original_id(v);
    match order {
        AttackOrder::Random(seed) => shuffled_order(n, seed.unwrap_or(DEFAULT_SEED))
            .into_iter()
            .map(|o| topo.node_of_original(o))
            .collect(),
        AttackOrder::Degree => {
            let mut nodes: Vec<u32> = (0..n as u32).collect();
            nodes.sort_unstable_by_key(|&v| (Reverse(adj.degree(v)), original(v)));
            nodes
        }
        AttackOrder::Scores(scores) => {
            assert_eq!(scores.len(), n, "one score per node");
            let key = |v: u32| scores[v as usize].filter(|s| !s.is_nan());
            let mut nodes: Vec<u32> = (0..n as u32).collect();
            nodes.sort_unstable_by(|&a, &b| {
                let by_score = match (key(a), key(b)) {
                    (Some(x), Some(y)) => y.total_cmp(&x),
                    (Some(_), None) => Ordering::Less,
                    (None, Some(_)) => Ordering::Greater,
                    (None, None) => Ordering::Equal,
                };
                by_score.then_with(|| original(a).cmp(&original(b)))
            });
            nodes
        }
        AttackOrder::Adaptive => {
            let mut degree: Vec<u32> = (0..n as u32).map(|v| adj.degree(v) as u32).collect();
            let mut gone = vec![false; n];
            // Entries go stale when a neighbour's removal lowers a degree;
            // a popped entry counts only while it matches.
            let mut heap: BinaryHeap<(u32, Reverse<u32>, u32)> = (0..n as u32)
                .map(|v| (degree[v as usize], Reverse(original(v)), v))
                .collect();
            let mut nodes = Vec::with_capacity(n);
            while let Some((d, _, v)) = heap.pop() {
                if gone[v as usize] || d != degree[v as usize] {
                    continue;
                }
                gone[v as usize] = true;
                nodes.push(v);
                for &w in adj.neighbors(v) {
                    if !gone[w as usize] {
                        degree[w as usize] -= 1;
                        heap.push((degree[w as usize], Reverse(original(w)), w));
                    }
                }
            }
            nodes
        }
    }
}

fn find(parent: &mut [u32], mut v: u32) -> u32 {
    while parent[v as usize] != v {
        let p = parent[v as usize];
        parent[v as usize] = parent[p as usize];
        v = p;
    }
    v
}

/// The attack curve of `topo` (its kept edges, with `mask`) in `order`.
pub fn attack(topo: &Topology, mask: Option<&EdgeMask>, order: AttackOrder) -> Attack {
    let n = topo.n_nodes();
    let view = undirected_view(topo, mask);
    let adj = view.get();
    let nodes = removal_order(topo, adj, order);
    let mut removed = vec![0u32; n];
    let mut largest = vec![0u32; n];
    let mut parent: Vec<u32> = (0..n as u32).collect();
    let mut size = vec![1u32; n];
    let mut present = vec![false; n];
    let mut best = 0u32;
    // Back to front: before node `nodes[i]` is added back, what is present is
    // the graph left after the first `i + 1` removals.
    for (i, &v) in nodes.iter().enumerate().rev() {
        removed[v as usize] = i as u32 + 1;
        largest[v as usize] = best;
        present[v as usize] = true;
        for &w in adj.neighbors(v) {
            if !present[w as usize] {
                continue;
            }
            let (a, b) = (find(&mut parent, v), find(&mut parent, w));
            if a == b {
                continue;
            }
            let (big, small) = match size[a as usize] >= size[b as usize] {
                true => (a, b),
                false => (b, a),
            };
            parent[small as usize] = big;
            size[big as usize] += size[small as usize];
        }
        let root = find(&mut parent, v);
        best = best.max(size[root as usize]);
    }
    Attack { removed, largest }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two triangles joined through node 6 (a bridge-like hub), plus node 7
    /// on its own: 0-1-2-0, 3-4-5-3, 2-6, 6-3.
    fn barbell() -> Topology {
        Topology::build(
            8,
            vec![0, 1, 2, 3, 4, 5, 2, 6],
            vec![1, 2, 0, 4, 5, 3, 6, 3],
        )
    }

    /// The curve by brute force: remove the nodes in `order`, then count
    /// components by flood fill.
    fn brute(topo: &Topology, order: &[u32]) -> Vec<u32> {
        let n = topo.n_nodes();
        let adj = topo.undirected();
        let mut gone = vec![false; n];
        let mut largest = vec![0u32; n];
        for &v in order {
            gone[v as usize] = true;
            let mut seen = gone.clone();
            let mut best = 0;
            for s in 0..n {
                if seen[s] {
                    continue;
                }
                seen[s] = true;
                let mut stack = vec![s as u32];
                let mut count = 0;
                while let Some(u) = stack.pop() {
                    count += 1;
                    for &w in adj.neighbors(u) {
                        if !seen[w as usize] {
                            seen[w as usize] = true;
                            stack.push(w);
                        }
                    }
                }
                best = best.max(count);
            }
            largest[v as usize] = best;
        }
        largest
    }

    fn order_of(a: &Attack) -> Vec<u32> {
        let mut nodes: Vec<u32> = (0..a.removed.len() as u32).collect();
        nodes.sort_by_key(|&v| a.removed[v as usize]);
        nodes
    }

    #[test]
    fn degree_order_and_curve() {
        let t = barbell();
        let a = attack(&t, None, AttackOrder::Degree);
        // Degrees: 2 and 3 have 3 neighbours, 6 has 2, the rest 2, 7 none.
        assert_eq!(order_of(&a), vec![2, 3, 0, 1, 4, 5, 6, 7]);
        // Without 2: {0,1} and {6,3,4,5}: 4. Without 3 too: {4,5}, {0,1}: 2.
        assert_eq!(a.largest[2], 4);
        assert_eq!(a.largest[3], 2);
        assert_eq!(a.largest[7], 0);
        assert_eq!(a.largest, brute(&t, &order_of(&a)));
    }

    #[test]
    fn adaptive_recounts_degrees() {
        // A star 0 with leaves 1..=3, and a path 4-5-6-7-8 whose middle
        // node has degree 2. Static and adaptive agree on the hub first.
        let t = Topology::build(9, vec![0, 0, 0, 4, 5, 6, 7], vec![1, 2, 3, 5, 6, 7, 8]);
        let a = attack(&t, None, AttackOrder::Adaptive);
        let order = order_of(&a);
        assert_eq!(order[0], 0);
        // After the hub, the leaves have degree 0: the path's inner nodes
        // (degree 2) go next, lowest id first, then 6's neighbours drop.
        assert_eq!(&order[1..3], &[5, 7]);
        assert_eq!(a.largest, brute(&t, &order));
    }

    #[test]
    fn random_and_scores_orders_match_brute_force() {
        let t = barbell();
        for seed in [None, Some(1), Some(42)] {
            let a = attack(&t, None, AttackOrder::Random(seed));
            assert_eq!(a.largest, brute(&t, &order_of(&a)));
            let mut seen = a.removed.clone();
            seen.sort_unstable();
            assert_eq!(seen, (1..=8).collect::<Vec<u32>>());
        }
        let scores = [
            Some(1.0),
            None,
            Some(5.0),
            Some(5.0),
            Some(f64::NAN),
            Some(0.5),
            Some(9.0),
            None,
        ];
        let a = attack(&t, None, AttackOrder::Scores(&scores));
        assert_eq!(order_of(&a), vec![6, 2, 3, 0, 5, 1, 4, 7]);
        // Removing 6 first cuts the two triangles apart.
        assert_eq!(a.largest[6], 3);
        assert_eq!(a.largest, brute(&t, &order_of(&a)));
    }

    #[test]
    fn mask_drops_edges() {
        let t = barbell();
        // Drop 2-6: node 6 then hangs off 3 alone.
        let mask = EdgeMask::from_bools(&[true, true, true, true, true, true, false, true]);
        let a = attack(&t, Some(&mask), AttackOrder::Degree);
        assert_eq!(order_of(&a)[0], 3);
        assert_eq!(a.largest[3], 3);
    }

    #[test]
    fn empty() {
        let t = Topology::build(0, vec![], vec![]);
        let a = attack(&t, None, AttackOrder::Degree);
        assert!(a.removed.is_empty() && a.largest.is_empty());
    }
}
