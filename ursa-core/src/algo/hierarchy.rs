//! How hierarchical a directed graph is: [`flow_hierarchy`], and the
//! [`Condensation`] that it, [`super::trophic`] and [`super::reaching`] rest
//! on: the strong components, in an order in which every edge between two of
//! them runs forward.
//!
//! An edge is on a cycle exactly when both its ends are in one strong
//! component, a self-loop included, so flow hierarchy, the share of the edges
//! (or of their weight) on no cycle, is one pass over the edges once the
//! components are known (Luo and Magee 2011).

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use super::components::connected_components_strong;
use crate::parallel::*;
use crate::topology::{Direction, EdgeMask, Topology};

/// Nodes summed together: sums are added a block at a time, in block order, so
/// they are the same bits on any thread count.
const BLOCK: usize = 1 << 12;

/// The strong components in a topological order: every edge between two
/// components runs from a lower number to a higher one.
pub(super) struct Condensation {
    /// Each node's component.
    pub(super) of: Vec<u32>,
    /// `members[starts[c]..starts[c + 1]]` are component `c`'s nodes.
    starts: Vec<u32>,
    members: Vec<u32>,
}

impl Condensation {
    /// The components of the edges `mask` keeps. The search for them is in
    /// parallel; putting them in order is Kahn's algorithm, serial, in time
    /// proportional to the nodes and edges.
    pub(super) fn of(topo: &Topology, mask: Option<&EdgeMask>) -> Condensation {
        let n = topo.n_nodes();
        // A label is the original id of one of the component's nodes.
        let labels = connected_components_strong(topo, mask);
        let mut number = vec![0u32; n];
        let mut k = 0u32;
        for (v, &l) in labels.iter().enumerate() {
            if topo.original_id(v as u32) == l {
                number[l as usize] = k;
                k += 1;
            }
        }
        let mut of: Vec<u32> = labels.iter().map(|&l| number[l as usize]).collect();
        drop((labels, number));
        let k = k as usize;
        let (starts, members) = grouped(&of, k);
        // The edges into each component from the others not yet placed.
        if mask.is_some() {
            topo.out().edge_ids.get();
        }
        let waiting: Vec<AtomicU32> = (0..k).map(|_| AtomicU32::new(0)).collect();
        (0..n as u32).into_par_iter().for_each(|u| {
            let c = of[u as usize];
            topo.for_each_neighbor(u, Direction::Out, mask, |v| {
                let d = of[v as usize];
                if d != c {
                    waiting[d as usize].fetch_add(1, Relaxed);
                }
            });
        });
        let mut waiting: Vec<u32> = waiting.into_iter().map(AtomicU32::into_inner).collect();
        let mut order: Vec<u32> = (0..k as u32)
            .filter(|&c| waiting[c as usize] == 0)
            .collect();
        let mut at = 0;
        while at < order.len() {
            let c = order[at];
            at += 1;
            for &u in &members[starts[c as usize] as usize..starts[c as usize + 1] as usize] {
                topo.for_each_neighbor(u, Direction::Out, mask, |v| {
                    let d = of[v as usize];
                    if d != c {
                        waiting[d as usize] -= 1;
                        if waiting[d as usize] == 0 {
                            order.push(d);
                        }
                    }
                });
            }
        }
        debug_assert_eq!(order.len(), k, "a condensation has no cycle");
        let mut place = vec![0u32; k];
        for (p, &c) in order.iter().enumerate() {
            place[c as usize] = p as u32;
        }
        of.iter_mut().for_each(|c| *c = place[*c as usize]);
        let (starts, members) = grouped(&of, k);
        Condensation {
            of,
            starts,
            members,
        }
    }

    /// The components of the reversed graph, in its topological order.
    pub(super) fn reversed(mut self) -> Condensation {
        let last = self.len() as u32;
        self.of.iter_mut().for_each(|c| *c = last - 1 - *c);
        (self.starts, self.members) = grouped(&self.of, last as usize);
        self
    }

    /// How many components there are.
    pub(super) fn len(&self) -> usize {
        self.starts.len() - 1
    }

    /// Component `c`'s nodes, in node order.
    pub(super) fn members(&self, c: usize) -> &[u32] {
        &self.members[self.starts[c] as usize..self.starts[c + 1] as usize]
    }
}

/// The items `0..of.len()` by group: where each of `k` groups starts, and the
/// items of each in order.
fn grouped(of: &[u32], k: usize) -> (Vec<u32>, Vec<u32>) {
    let mut starts = vec![0u32; k + 1];
    for &c in of {
        starts[c as usize + 1] += 1;
    }
    for c in 0..k {
        starts[c + 1] += starts[c];
    }
    let mut next = starts.clone();
    let mut items = vec![0u32; of.len()];
    for (v, &c) in of.iter().enumerate() {
        items[next[c as usize] as usize] = v as u32;
        next[c as usize] += 1;
    }
    (starts, items)
}

/// `f` over each block of the nodes `0..n`, the results in block order.
pub(super) fn node_blocks<T: Send>(
    n: usize,
    f: impl Fn(std::ops::Range<u32>) -> T + Sync,
) -> Vec<T> {
    (0..n.div_ceil(BLOCK))
        .into_par_iter()
        .map(|b| f((b * BLOCK) as u32..((b + 1) * BLOCK).min(n) as u32))
        .collect()
}

/// The share of the edges `mask` keeps that are on no cycle, by weight if
/// given (one per edge row): 1 for a graph without cycles, 0 for one whose
/// every edge is on one. A self-loop is a cycle, and parallel rows are an edge
/// each. `None` when the edges weigh nothing: there are none, or each has
/// weight 0.
pub fn flow_hierarchy(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
) -> Option<f64> {
    let component = connected_components_strong(topo, mask);
    if weights.is_some() || mask.is_some() {
        topo.out().edge_ids.get();
    }
    let sums = node_blocks(topo.n_nodes(), |nodes| {
        let (mut cyclic, mut total) = (0.0f64, 0.0f64);
        for u in nodes {
            let c = component[u as usize];
            let mut add = |v: u32, w: f64| {
                total += w;
                if component[v as usize] == c {
                    cyclic += w;
                }
            };
            match weights {
                Some(w) => topo.for_each_weighted_neighbor(u, w, Direction::Out, mask, add),
                None => topo.for_each_neighbor(u, Direction::Out, mask, |v| add(v, 1.0)),
            }
        }
        (cyclic, total)
    });
    let (cyclic, total) = sums
        .iter()
        .fold((0.0, 0.0), |(a, b), &(x, y)| (a + x, b + y));
    (total > 0.0).then(|| 1.0 - cyclic / total)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 0 -> 1 -> 2 -> 0, twice 2 -> 3, 3 -> 4, 4 -> 4, 5 -> 0; 6 alone.
    fn graph() -> Topology {
        Topology::build(
            7,
            vec![0, 1, 2, 2, 2, 3, 4, 5],
            vec![1, 2, 0, 3, 3, 4, 4, 0],
        )
    }

    #[test]
    fn components_come_in_topological_order() {
        let t = graph();
        let c = Condensation::of(&t, None);
        assert_eq!(c.len(), 5);
        for u in 0..7u32 {
            t.for_each_neighbor(u, Direction::Out, None, |v| {
                assert!(c.of[u as usize] <= c.of[v as usize])
            });
            assert!(c.members(c.of[u as usize] as usize).contains(&u));
        }
        assert_eq!(c.of[0], c.of[2]);
    }

    #[test]
    fn flow_hierarchy_counts_rows_and_self_loops() {
        let t = graph();
        assert_eq!(flow_hierarchy(&t, None, None), Some(0.5));
        let w = [1.0, 1.0, 1.0, 2.0, 2.0, 2.0, 0.0, 1.0];
        assert_eq!(flow_hierarchy(&t, Some(&w), None), Some(0.7));
        // Without 2 -> 0 only the self-loop is on a cycle.
        let mask = EdgeMask::from_bools(&[true, true, false, true, true, true, true, true]);
        assert_eq!(flow_hierarchy(&t, None, Some(&mask)), Some(1.0 - 1.0 / 7.0));
        assert_eq!(flow_hierarchy(&t, Some(&[0.0; 8]), None), None);
        assert_eq!(
            flow_hierarchy(&Topology::build(3, vec![], vec![]), None, None),
            None
        );
        assert_eq!(
            flow_hierarchy(&Topology::build(0, vec![], vec![]), None, None),
            None
        );
    }
}
