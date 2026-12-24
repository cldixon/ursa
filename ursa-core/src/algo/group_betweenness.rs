//! Group betweenness centrality (Everett and Borgatti 1999): how much of the
//! traffic between the other nodes a set of nodes sits on, taken together
//! (URSA-192).
//!
//! For each source outside the group, a BFS (or Dijkstra, weighted) counts the
//! shortest paths to every node, and of them those that meet no node of the
//! group on the way: a path that reaches the group is not carried on. A pair
//! `(s, t)` outside the group then adds the share of its shortest paths that
//! were lost. A path through two of the group's nodes counts once, which the
//! nodes' own betweenness scores added up would count twice.
//!
//! Directed, following out-edges, by ordered pair with no halving. Parallel
//! rows are distinct shortest paths, and two weighted paths tie only when
//! their costs are exactly equal, as in [`super::betweenness`].
//!
//! One pass per node outside the group, in parallel; the passes' sums are
//! added in node order, so the total is the same on any thread count.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::parallel::*;

use super::bfs::TotalF64;
use crate::topology::{EdgeMask, Topology};

/// Sources per parallel task, which shares one scratch.
const SRC_CHUNK: usize = 64;

/// One node in a pass: its distance (infinite: not reached), its shortest
/// paths, and those of them that meet no node of the group, itself included.
#[derive(Clone, Copy)]
struct Reached {
    dist: f64,
    paths: f64,
    clear: f64,
}

const CLEAN: Reached = Reached {
    dist: f64::INFINITY,
    paths: 0.0,
    clear: 0.0,
};

/// Per-pass scratch, clean between passes.
struct Scratch {
    node: Vec<Reached>,
    /// The nodes visited; unweighted, the queue too.
    order: Vec<u32>,
    settled: Vec<bool>,
    heap: BinaryHeap<Reverse<(TotalF64, u32)>>,
}

/// The number of ordered pairs of nodes outside `group` whose shortest paths
/// run through a node of it, each pair counting the share of its shortest
/// paths that do. `weights[e]` is the length of row `e` when given
/// (non-negative); rows `mask` leaves out are not in the graph. A repeated
/// node of the group is one.
pub fn group_betweenness(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    group: &[u32],
) -> f64 {
    let n = topo.n_nodes();
    if let Some(w) = weights {
        assert_eq!(
            w.len(),
            topo.n_edges(),
            "weights length must equal the edge count"
        );
    }
    if group.is_empty() {
        return 0.0;
    }
    let mut inside = vec![false; n];
    for &g in group {
        inside[g as usize] = true;
    }
    let out = topo.out();
    let sources: Vec<u32> = (0..n as u32)
        .filter(|&s| !inside[s as usize] && out.degree(s) > 0)
        .collect();
    let pool = std::sync::Mutex::new(Vec::<Scratch>::new());
    let sums: Vec<Vec<f64>> = sources
        .par_chunks(SRC_CHUNK)
        .map(|chunk| {
            let popped = pool.lock().unwrap().pop();
            let mut sc = popped.unwrap_or_else(|| Scratch {
                node: vec![CLEAN; n],
                order: Vec::new(),
                settled: vec![false; n],
                heap: BinaryHeap::new(),
            });
            let sums = chunk
                .iter()
                .map(|&s| {
                    match weights {
                        None => walk(topo, mask, &inside, s, &mut sc),
                        Some(w) => walk_weighted(topo, w, mask, &inside, s, &mut sc),
                    }
                    let mut sum = 0.0;
                    for &t in &sc.order {
                        let r = std::mem::replace(&mut sc.node[t as usize], CLEAN);
                        sc.settled[t as usize] = false;
                        if !inside[t as usize] {
                            sum += (r.paths - r.clear) / r.paths;
                        }
                    }
                    sc.order.clear();
                    sum
                })
                .collect();
            pool.lock().unwrap().push(sc);
            sums
        })
        .collect();
    sums.iter().flatten().sum()
}

/// The unweighted pass from `s`.
fn walk(topo: &Topology, mask: Option<&EdgeMask>, inside: &[bool], s: u32, sc: &mut Scratch) {
    let Scratch { node, order, .. } = sc;
    node[s as usize] = Reached {
        dist: 0.0,
        paths: 1.0,
        clear: 1.0,
    };
    order.push(s);
    let mut head = 0;
    while head < order.len() {
        let v = order[head];
        head += 1;
        let from = node[v as usize];
        topo.out().for_each_neighbor_row(v, |w, e| {
            if !mask.is_none_or(|m| m.keep(e)) {
                return;
            }
            let to = &mut node[w as usize];
            if to.dist == f64::INFINITY {
                to.dist = from.dist + 1.0;
                order.push(w);
            }
            if to.dist == from.dist + 1.0 {
                to.paths += from.paths;
                if !inside[w as usize] {
                    to.clear += from.clear;
                }
            }
        });
    }
}

/// The weighted pass from `s` (Dijkstra).
fn walk_weighted(
    topo: &Topology,
    weights: &[f64],
    mask: Option<&EdgeMask>,
    inside: &[bool],
    s: u32,
    sc: &mut Scratch,
) {
    let Scratch {
        node,
        order,
        settled,
        heap,
    } = sc;
    node[s as usize] = Reached {
        dist: 0.0,
        paths: 1.0,
        clear: 1.0,
    };
    heap.push(Reverse((TotalF64(0.0), s)));
    while let Some(Reverse((_, v))) = heap.pop() {
        if std::mem::replace(&mut settled[v as usize], true) {
            continue;
        }
        order.push(v);
        let from = node[v as usize];
        topo.out().for_each_neighbor_row(v, |w, e| {
            if !mask.is_none_or(|m| m.keep(e)) || settled[w as usize] {
                return;
            }
            let dist = from.dist + weights[e as usize];
            let to = &mut node[w as usize];
            if dist < to.dist {
                *to = Reached { dist, ..CLEAN };
                heap.push(Reverse((TotalF64(dist), w)));
            }
            if dist == to.dist {
                to.paths += from.paths;
                if !inside[w as usize] {
                    to.clear += from.clear;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::algo::betweenness;

    #[test]
    fn a_path_through_two_of_the_group_counts_once() {
        // 0->1->2->3->4 with the group {1, 2}: (0,3), (0,4) through both.
        let t = Topology::build(5, vec![0, 1, 2, 3], vec![1, 2, 3, 4]);
        for w in [None, Some([1.0; 4].as_slice())] {
            assert_eq!(group_betweenness(&t, w, None, &[1, 2, 1]), 2.0);
            assert_eq!(group_betweenness(&t, w, None, &[]), 0.0);
        }
        // The shortcut 0->3 takes all of the pair, and of (0,4).
        let t = Topology::build(5, vec![0, 1, 2, 3, 0], vec![1, 2, 3, 4, 3]);
        assert_eq!(group_betweenness(&t, None, None, &[1, 2]), 0.0);
        let mask = EdgeMask::from_bools(&[true, true, true, true, false]);
        assert_eq!(group_betweenness(&t, None, Some(&mask), &[1, 2]), 2.0);
        // Longer, it takes none.
        let w = [1.0, 1.0, 1.0, 1.0, 9.0];
        assert_eq!(group_betweenness(&t, Some(&w), None, &[1, 2]), 2.0);
    }

    #[test]
    fn a_group_of_one_has_its_betweenness() {
        let src = vec![0, 0, 1, 2, 3, 3, 4, 5, 1, 0];
        let dst = vec![1, 2, 3, 3, 4, 5, 5, 0, 4, 1];
        let t = Topology::build(7, src, dst);
        let bc = betweenness(&t, None, None, None);
        for v in 0..7u32 {
            for w in [None, Some([1.0; 10].as_slice())] {
                let got = group_betweenness(&t, w, None, &[v]);
                assert!((got - bc[v as usize]).abs() < 1e-12, "node {v}: {got}");
            }
        }
    }
}
