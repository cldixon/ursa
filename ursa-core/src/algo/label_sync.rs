//! Synchronous label propagation (URSA-232): LDBC Graphalytics' CDLP, a
//! deterministic form of Raghavan et al.'s.
//!
//! Every node starts with a label of its own, itself. In each round every
//! node takes the label most of its neighbours held **after the round
//! before**, all at once, and of several tied the smallest. Both ends of an
//! edge read it, so a neighbour joined both ways votes twice, and so does each
//! of parallel rows; a self-loop is two votes for a node's own label. A node
//! with no edge keeps its label.
//!
//! The runs of [`super::label_propagation`] update in a visit order, so that a
//! node reads labels its neighbours took in the same sweep. This one has no
//! order and no seed, and labels can swap for ever: the two ends of a lone edge
//! trade theirs every round. So the number of rounds is part of what is asked,
//! and Graphalytics sets one per graph.

use std::ops::AddAssign;
use std::sync::Mutex;

use super::label_prop::Labels;
use super::slot_weights::SlotWeighted;
use crate::blocks::Blocks;
use crate::parallel::*;
use crate::topology::{Adjacency, EdgeMask, Topology};

/// A label per node after `max_iter` rounds, or after the first that changes
/// none.
///
/// `order` lists the nodes in the order of their labels, the smallest first,
/// which is what a tie goes by: a front end's node ids, sorted. `None` is the
/// order of the node numbers. The labels given back are node numbers of
/// `topo`, not original ones.
///
/// With `weights`, per edge row and non-negative, a vote counts its edge's
/// weight, and an edge of weight 0 casts none. A node's votes are added in one
/// order, so the labels are the same on any number of threads.
///
/// # Panics
///
/// If `weights` is not one per edge, or `order` not one per node.
pub fn label_propagation_synchronous(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    max_iter: u32,
    order: Option<&[u32]>,
) -> Labels {
    let n = topo.n_nodes();
    // Labels are places in `order`, so that the smallest is the smallest
    // number.
    let mut label: Vec<u32> = (0..n as u32).collect();
    if let Some(order) = order {
        assert_eq!(order.len(), n, "every node once");
        for (place, &v) in order.iter().enumerate() {
            label[v as usize] = place as u32;
        }
    }
    let out = topo.out();
    let mut run = match weights {
        None => {
            // Without a mask no edge row is read.
            let inc = match mask {
                None => topo.in_neighbors_for_call(),
                Some(_) => topo.incoming_for_call(),
            };
            rounds::<u32>(out, &inc, label, max_iter, |u, label, votes| {
                let mut vote = |v: u32| votes.add(label[v as usize], 1);
                for adj in [out, &*inc] {
                    match mask {
                        None => adj.for_each_neighbor(u, &mut vote),
                        Some(m) => adj.for_each_neighbor_row(u, |v, e| {
                            if m.keep(e) {
                                vote(v);
                            }
                        }),
                    }
                }
            })
        }
        Some(w) => {
            assert_eq!(w.len(), topo.n_edges(), "one weight per edge");
            let inc = topo.incoming_for_call();
            let by_slot = SlotWeighted::over(Some(out), Some(&inc), w, mask);
            rounds::<f64>(out, &inc, label, max_iter, |u, label, votes| {
                by_slot.for_each(u, |v, w| {
                    if w > 0.0 {
                        votes.add(label[v as usize], w);
                    }
                });
            })
        }
    };
    if let Some(order) = order {
        run.labels
            .par_iter_mut()
            .for_each(|l| *l = order[*l as usize]);
    }
    run
}

/// The rounds from `label`, `each` counting a node's votes, given the labels
/// after the round before.
fn rounds<C: Copy + Default + PartialOrd + AddAssign + Send>(
    out: &Adjacency,
    inc: &Adjacency,
    mut label: Vec<u32>,
    max_iter: u32,
    each: impl Fn(u32, &[u32], &mut Tally<C>) + Sync + Send,
) -> Labels {
    let degree = |u: usize| out.degree(u as u32) as usize + inc.degree(u as u32) as usize;
    let blocks = Blocks::of_costs(label.len(), |u| degree(u) as u64);
    let pool = Mutex::new(Vec::<Tally<C>>::new());
    let mut next = vec![0u32; label.len()];
    let (mut sweeps, mut converged) = (0, label.is_empty());
    while sweeps < max_iter && !converged {
        sweeps += 1;
        let same = blocks.map_mut(&mut next, |nodes, next| {
            let mut tally = pool.lock().unwrap().pop().unwrap_or_default();
            let mut same = true;
            for (u, next) in nodes.zip(next) {
                tally.begin(degree(u));
                each(u as u32, &label, &mut tally);
                *next = tally.take_best().unwrap_or(label[u]);
                same &= *next == label[u];
            }
            pool.lock().unwrap().push(tally);
            same
        });
        std::mem::swap(&mut label, &mut next);
        converged = same.into_iter().all(|same| same);
    }
    Labels {
        labels: label,
        sweeps,
        converged,
    }
}

const FREE: u32 = u32::MAX;

/// The votes of one node by label: an open-addressing table of at least twice
/// its degree.
#[derive(Default)]
struct Tally<C> {
    slots: Vec<(u32, C)>,
    used: Vec<u32>,
    /// `64 - log2` of the slots in use for this node.
    shift: u32,
}

impl<C: Copy + Default + PartialOrd + AddAssign> Tally<C> {
    /// Ready the table for a node of `degree` votes.
    fn begin(&mut self, degree: usize) {
        let size = (2 * degree).next_power_of_two().max(16);
        self.shift = 64 - size.trailing_zeros();
        if self.slots.len() < size {
            self.slots.resize(size, (FREE, C::default()));
        }
    }

    /// Count `c` for label `l`.
    #[inline]
    fn add(&mut self, l: u32, c: C) {
        let wrap = (1usize << (64 - self.shift)) - 1;
        let mut i = (u64::from(l).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> self.shift) as usize;
        loop {
            let slot = &mut self.slots[i];
            if slot.0 == l {
                slot.1 += c;
                return;
            }
            if slot.0 == FREE {
                *slot = (l, c);
                self.used.push(i as u32);
                return;
            }
            i = (i + 1) & wrap;
        }
    }

    /// The label with the most, the smallest of several, and empty the table.
    fn take_best(&mut self) -> Option<u32> {
        let mut best: Option<(u32, C)> = None;
        for i in self.used.drain(..) {
            let (l, c) = std::mem::replace(&mut self.slots[i as usize], (FREE, C::default()));
            if best.is_none_or(|(b, most)| c > most || (c == most && l < b)) {
                best = Some((l, c));
            }
        }
        best.map(|(l, _)| l)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::super::motifs::testing::random_graph;
    use super::*;
    use crate::topology::Direction;

    /// The definition, one round after another, over labels that are `name`s.
    fn by_definition(
        topo: &Topology,
        weights: &[f64],
        mask: Option<&EdgeMask>,
        rounds: u32,
        name: &[u32],
    ) -> Vec<u32> {
        let mut label = name.to_vec();
        for _ in 0..rounds {
            label = (0..label.len())
                .map(|u| {
                    let mut votes: BTreeMap<u32, f64> = BTreeMap::new();
                    for dir in [Direction::Out, Direction::In] {
                        topo.for_each_weighted_neighbor(u as u32, weights, dir, mask, |v, w| {
                            if w > 0.0 {
                                *votes.entry(label[v as usize]).or_default() += w;
                            }
                        });
                    }
                    let most = votes.values().copied().fold(0.0, f64::max);
                    let first = votes.iter().find(|(_, &c)| c == most);
                    first.map_or(label[u], |(&l, _)| l)
                })
                .collect();
        }
        label
    }

    #[test]
    fn labels_match_the_definition() {
        for (n, m, seed) in [(9, 12, 1), (40, 60, 2), (200, 300, 3), (300, 2_000, 4)] {
            let (topo, mask) = random_graph(n, m, seed);
            let n = topo.n_nodes();
            // Names that run another way than the numbers.
            let name: Vec<u32> = (0..n as u32).map(|v| (v * 11 + 3) % n as u32).collect();
            let mut order = vec![0; n];
            for (v, &l) in name.iter().enumerate() {
                order[l as usize] = v as u32;
            }
            let numbers: Vec<u32> = (0..n as u32).collect();
            let ones = vec![1.0; m];
            // Sums of these are exact.
            let halves: Vec<f64> = (0..m).map(|e| (e % 5) as f64 / 2.0).collect();
            for mask in [None, Some(&mask)] {
                for rounds in [0, 1, 2, 10] {
                    let plain = label_propagation_synchronous(&topo, None, mask, rounds, None);
                    let want = by_definition(&topo, &ones, mask, rounds, &numbers);
                    assert_eq!(plain.labels, want);
                    let named =
                        label_propagation_synchronous(&topo, None, mask, rounds, Some(&order));
                    let named: Vec<u32> = named.labels.iter().map(|&v| name[v as usize]).collect();
                    assert_eq!(named, by_definition(&topo, &ones, mask, rounds, &name));
                    let weighted =
                        label_propagation_synchronous(&topo, Some(&halves), mask, rounds, None);
                    let want = by_definition(&topo, &halves, mask, rounds, &numbers);
                    assert_eq!(weighted.labels, want);
                }
            }
        }
    }

    #[test]
    fn stops_when_settled_and_swaps_for_ever() {
        // A triangle settles on 0; the ends of a lone edge trade labels.
        let t = Topology::build(6, vec![0, 1, 2, 3], vec![1, 2, 0, 4]);
        let run = |max_iter| label_propagation_synchronous(&t, None, None, max_iter, None);
        assert_eq!(run(1).labels, [1, 0, 0, 4, 3, 5]);
        assert_eq!(run(10).labels[3..], [3, 4, 5]);
        assert_eq!(run(11).labels[3..], [4, 3, 5]);
        assert!(!run(100).converged);
        let triangle = Topology::build(4, vec![0, 1, 2], vec![1, 2, 0]);
        let run = label_propagation_synchronous(&triangle, None, None, 100, None);
        assert_eq!(run.labels, [0, 0, 0, 3]);
        assert!(run.converged && run.sweeps < 5, "{run:?}");
        let empty = Topology::build(0, vec![], vec![]);
        assert!(label_propagation_synchronous(&empty, None, None, 5, None).converged);
    }
}
