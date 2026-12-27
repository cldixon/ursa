//! A graph with some of its nodes removed, as a topology of its own (URSA-131).
//!
//! An [`EdgeMask`] removes edges and keeps every node, which is what
//! removing edges means (NetworkX's `remove_edges_from`). Removing a node is
//! more: the node leaves the graph, so it is not an isolated node of the
//! result. That changes what node counts mean to PageRank's teleport, to
//! closeness's share of the nodes reached, to a sampled betweenness's
//! sources and to every statistic, so a mask alone is not enough.
//! [`without_nodes`] compacts the parent's index instead: two parallel passes
//! over the kept nodes' out-slots, which count and then copy the kept ones into
//! a CSR of their own, with no ids to read or hash again and no row sorted.
//!
//! The kept nodes are numbered in the parent's original (first-seen) order,
//! and the kept edges keep the parent's edge order, so a result over the
//! compacted graph comes out in the order the parent's would, without the
//! removed rows, and ties are broken as the parent breaks them.
//!
//! **Memory** (URSA-249). The compacted graph holds 4 bytes per kept edge (its
//! targets) and 8 per node. The edge rows, its own and the parent's behind
//! them, are worked out only when a weight, a mask or a result reads them
//! ([`Subgraph::edges`], [`EdgeIds`]): most calls never do, and then the
//! parent's edge ids are not built for it either, unless the parent is
//! compressed (its segments are not in row order, which the copy's must be).
//!
//! A kernel that can pass over the removed nodes itself needs no copy at all:
//! [`connected_components_weak_without`] does.
//!
//! [`connected_components_weak_without`]: super::connected_components_weak_without

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};

use arrow::buffer::ScalarBuffer;

use crate::blocks::{for_each_task, Blocks};
use crate::edge_ids::{EdgeIds, LateIds};
use crate::parallel::*;
use crate::topology::{Adjacency, EdgeMask, Topology};

/// A parent graph with nodes removed: its topology, and the way back to the
/// parent's numbering.
pub struct Subgraph {
    /// The kept nodes and edges, numbered `0..nodes.len()` and
    /// `0..edges().len()`.
    pub topology: Topology,
    /// The parent's dense node behind each node of `topology`, in the
    /// parent's original (first-seen) order.
    pub nodes: Vec<u32>,
    rows: Arc<Rows>,
    edges: OnceLock<Vec<u32>>,
}

impl std::fmt::Debug for Subgraph {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Subgraph")
            .field("topology", &self.topology)
            .finish_non_exhaustive()
    }
}

impl Subgraph {
    /// The parent's edge id behind each edge id of `topology`. Ascending.
    /// Worked out on first call, and kept.
    pub fn edges(&self) -> &[u32] {
        self.edges.get_or_init(|| self.rows.kept().rows())
    }

    /// `column`, one value per edge row of the parent, by this graph's rows.
    pub fn gather<T: Copy + Send + Sync>(&self, column: &[T]) -> Vec<T> {
        let edges = self.edges().par_iter();
        edges.map(|&e| column[e as usize]).collect()
    }
}

/// The nodes `keep` keeps (one flag per dense node), in the graph's original
/// (first-seen) order: those of [`without_nodes`]'s graph.
pub fn kept_nodes(topo: &Topology, keep: &[bool]) -> Vec<u32> {
    assert_eq!(keep.len(), topo.n_nodes(), "one flag per node");
    // Resolved here, not on first read inside the parallel loop.
    topo.nodes_in_original_order();
    (0..topo.n_nodes() as u32)
        .into_par_iter()
        .map(|o| topo.node_of_original(o))
        .filter(|&v| keep[v as usize])
        .collect()
}

/// Which of the parent's rows a [`Subgraph`] keeps: what its edge ids are read
/// off when something asks for them.
struct Rows {
    /// The parent's out-adjacency (shared with it, not copied).
    out: Adjacency,
    /// The parent's node behind each kept node.
    nodes: Vec<u32>,
    keep: Vec<bool>,
    within: Option<EdgeMask>,
    /// Each kept node's first slot.
    offsets: ScalarBuffer<u64>,
    kept: OnceLock<KeptRows>,
}

impl Rows {
    fn kept(&self) -> &KeptRows {
        self.kept.get_or_init(|| {
            KeptRows::new(EdgeMask::induced_in(
                &self.out,
                &self.keep,
                self.within.as_ref(),
            ))
        })
    }
}

impl LateIds for Rows {
    /// The parent's row of every slot, as its rank among the kept rows.
    fn ids(&self) -> Vec<u32> {
        let kept = self.kept();
        let mut ids = vec![0u32; *self.offsets.last().unwrap_or(&0) as usize];
        fill(&self.offsets, &mut ids, |c, slots, _| {
            let mut slots = slots.iter_mut();
            self.out.for_each_neighbor_row(self.nodes[c], |_, e| {
                if kept.mask.keep(e) {
                    *slots.next().expect("a slot per kept row") = kept.rank(e);
                }
            });
        });
        if self.out.is_packed() {
            // A compressed segment is by target; ours are in row order.
            fill(&self.offsets, &mut ids, |_, slots, _| slots.sort_unstable());
        }
        ids
    }
}

/// The rows a mask keeps, ranked.
struct KeptRows {
    mask: EdgeMask,
    /// The rows kept before each word of the mask.
    before: Vec<u32>,
}

impl KeptRows {
    fn new(mask: EdgeMask) -> KeptRows {
        let mut total = 0u32;
        let before = mask.words().iter().map(|w| {
            let before = total;
            total += w.count_ones();
            before
        });
        KeptRows {
            before: before.collect(),
            mask,
        }
    }

    /// The kept rows before the kept row `e`.
    #[inline]
    fn rank(&self, e: u32) -> u32 {
        let word = (e >> 6) as usize;
        let below = self.mask.words()[word] & ((1u64 << (e & 63)) - 1);
        self.before[word] + below.count_ones()
    }

    /// The kept rows, ascending.
    fn rows(&self) -> Vec<u32> {
        const CHUNK: usize = 1 << 10;
        let words = self.mask.words();
        let mut rows = vec![0u32; self.mask.n_kept()];
        let mut tasks = Vec::with_capacity(words.len().div_ceil(CHUNK));
        let mut rest = &mut rows[..];
        for at in (0..words.len()).step_by(CHUNK) {
            let end = self.before.get(at + CHUNK).copied();
            let end = end.map_or(self.mask.n_kept(), |r| r as usize);
            let (piece, tail) = rest.split_at_mut(end - self.before[at] as usize);
            tasks.push((at, piece));
            rest = tail;
        }
        tasks.into_par_iter().for_each(|(at, piece)| {
            let mut slots = piece.iter_mut();
            for (w, &word) in words.iter().enumerate().skip(at).take(CHUNK) {
                let mut bits = word;
                while bits != 0 {
                    let row = (w as u32) << 6 | bits.trailing_zeros();
                    *slots.next().expect("a slot per kept row") = row;
                    bits &= bits - 1;
                }
            }
        });
        rows
    }
}

/// `f(u, slots, scratch)` for every node of the CSR `offsets`, `slots` its part
/// of `out`, in parallel over blocks of nodes of about equal degree.
fn fill(
    offsets: &[u64],
    out: &mut [u32],
    f: impl Fn(usize, &mut [u32], &mut Vec<(u32, u32)>) + Sync + Send,
) {
    let mut tasks = Vec::new();
    let mut rest = out;
    for nodes in Blocks::of_offsets(offsets).ranges() {
        let len = (offsets[nodes.end] - offsets[nodes.start]) as usize;
        let (piece, tail) = rest.split_at_mut(len);
        tasks.push((nodes, piece));
        rest = tail;
    }
    for_each_task(tasks, |(nodes, mut piece)| {
        let mut scratch = Vec::new();
        for u in nodes {
            let degree = (offsets[u + 1] - offsets[u]) as usize;
            let (slots, tail) = piece.split_at_mut(degree);
            f(u, slots, &mut scratch);
            piece = tail;
        }
    });
}

/// `topo` without the nodes `keep` does not keep (`keep[v]`, one flag per
/// dense node) and every edge at one of them, and without the edges `within`
/// does not keep, when it is given.
///
/// The topology is the one [`Topology::build`] makes of the kept rows, their
/// ends numbered by `nodes`: each node's out-segment is in row order.
pub fn without_nodes(topo: &Topology, keep: &[bool], within: Option<&EdgeMask>) -> Subgraph {
    let nodes = kept_nodes(topo, keep);
    let out = topo.out();
    // The kept node behind each of the parent's nodes.
    const GONE: u32 = u32::MAX;
    let sub_of: Vec<AtomicU32> = (0..keep.len())
        .into_par_iter()
        .map(|_| AtomicU32::new(GONE))
        .collect();
    nodes
        .par_iter()
        .enumerate()
        .for_each(|(c, &v)| sub_of[v as usize].store(c as u32, Relaxed));
    let sub = |v: u32| sub_of[v as usize].load(Relaxed);
    // A mask is read by row, and a compressed segment put back in row order.
    let by_row = within.is_some() || out.is_packed();
    if by_row {
        out.edge_ids.get();
    }

    let mut degrees = vec![0u64; nodes.len()];
    Blocks::of_costs(nodes.len(), |c| u64::from(out.degree(nodes[c]))).for_each_mut(
        &mut degrees,
        |block, slots| {
            for (&u, degree) in nodes[block].iter().zip(slots) {
                match within {
                    None => out.for_each_neighbor(u, |v| *degree += u64::from(keep[v as usize])),
                    Some(m) => out.for_each_neighbor_row(u, |v, e| {
                        *degree += u64::from(keep[v as usize] && m.keep(e));
                    }),
                }
            }
        },
    );
    let mut offsets = Vec::with_capacity(nodes.len() + 1);
    offsets.push(0u64);
    let mut total = 0;
    for d in degrees {
        total += d;
        offsets.push(total);
    }

    let mut targets = vec![0u32; total as usize];
    fill(&offsets, &mut targets, |c, slots, by_rows| {
        let u = nodes[c];
        if !by_row {
            let mut slots = slots.iter_mut();
            out.for_each_neighbor(u, |v| {
                let t = sub(v);
                if t != GONE {
                    *slots.next().expect("a slot per kept edge") = t;
                }
            });
            return;
        }
        by_rows.clear();
        out.for_each_neighbor_row(u, |v, e| {
            let t = sub(v);
            if t != GONE && within.is_none_or(|m| m.keep(e)) {
                by_rows.push((e, t));
            }
        });
        if out.is_packed() {
            by_rows.sort_unstable();
        }
        for (slot, &(_, t)) in slots.iter_mut().zip(by_rows.iter()) {
            *slot = t;
        }
    });

    let offsets: ScalarBuffer<u64> = offsets.into();
    let rows = Arc::new(Rows {
        out: out.clone(),
        nodes: nodes.clone(),
        keep: keep.to_vec(),
        within: within.cloned(),
        offsets: offsets.clone(),
        kept: OnceLock::new(),
    });
    let adjacency = Adjacency {
        offsets,
        targets: targets.into(),
        edge_ids: EdgeIds::late(total as usize, rows.clone()),
        packed: None,
    };
    Subgraph {
        topology: Topology::from_out(nodes.len(), adjacency),
        nodes,
        rows,
        edges: OnceLock::new(),
    }
}

/// The nodes at an end of an edge `mask` keeps, in the order the kept edge
/// rows first name them, a row's source before its destination: node `k` of
/// the result is the node a graph built from the kept rows alone would number
/// `k` (an [`IdMap`](crate::IdMap)'s first-seen order). A node with no kept
/// edge is not in it.
///
/// This is not the parent's own order restricted to the kept nodes: a node the
/// parent first met on a dropped row can come later here.
///
/// One pass over the out-adjacency and its edge ids, in parallel, holding 8
/// bytes per node; then a sort of the nodes found.
pub fn nodes_by_first_edge(topo: &Topology, mask: &EdgeMask) -> Vec<u32> {
    use std::sync::atomic::AtomicU64;
    let n = topo.n_nodes();
    let out = topo.out();
    // Built here, not on first read inside the parallel loop.
    out.edge_ids.get();
    // Where each node is first named: twice the row, plus one as its
    // destination.
    let first: Vec<AtomicU64> = (0..n)
        .into_par_iter()
        .map(|_| AtomicU64::new(u64::MAX))
        .collect();
    let lower = |v: u32, at: u64| {
        let slot = &first[v as usize];
        // A plain load first: most edges do not lower their target's.
        if slot.load(Relaxed) > at {
            slot.fetch_min(at, Relaxed);
        }
    };
    Blocks::of_offsets(&out.offsets).for_each(|nodes| {
        for u in nodes {
            let u = u as u32;
            let mut own = u64::MAX;
            out.for_each_neighbor_row(u, |v, e| {
                if mask.keep(e) {
                    own = own.min(2 * u64::from(e));
                    lower(v, 2 * u64::from(e) + 1);
                }
            });
            if own != u64::MAX {
                lower(u, own);
            }
        }
    });
    let mut named: Vec<(u64, u32)> = first
        .into_iter()
        .enumerate()
        .map(|(v, at)| (at.into_inner(), v as u32))
        .filter(|&(at, _)| at != u64::MAX)
        .collect();
    // Each place names one node, so the order is total.
    #[cfg(feature = "rayon")]
    named.par_sort_unstable();
    #[cfg(not(feature = "rayon"))]
    named.sort_unstable();
    named.into_iter().map(|(_, v)| v).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::topology::NodeOrder;

    #[test]
    fn drops_a_node_and_its_edges_keeping_order() {
        // 0 -> 1 -> 2 -> 3, 3 -> 0, 1 -> 3
        let topo = Topology::build(4, vec![0, 1, 2, 3, 1], vec![1, 2, 3, 0, 3]);
        let sub = without_nodes(&topo, &[true, true, false, true], None);
        assert_eq!(sub.nodes, vec![0, 1, 3]);
        assert_eq!(sub.edges(), vec![0, 3, 4]);
        assert_eq!(sub.topology.n_nodes(), 3);
        assert_eq!(sub.topology.n_edges(), 3);
        // Edge ids of the compacted graph follow `edges`.
        let mut seen = Vec::new();
        for u in 0..3 {
            sub.topology
                .out()
                .for_each_neighbor_row(u, |v, e| seen.push((e, u, v)));
        }
        seen.sort_unstable();
        assert_eq!(seen, vec![(0, 0, 1), (1, 2, 0), (2, 1, 2)]);
    }

    /// [`without_nodes`] as it was before URSA-249: the kept rows listed,
    /// sorted and built into a graph. Its nodes, topology and edges.
    fn by_rows(
        topo: &Topology,
        keep: &[bool],
        within: Option<&EdgeMask>,
    ) -> (Vec<u32>, Topology, Vec<u32>) {
        let mut sub_of = vec![u32::MAX; topo.n_nodes()];
        let mut nodes = Vec::new();
        for o in 0..topo.n_nodes() as u32 {
            let v = topo.node_of_original(o);
            if keep[v as usize] {
                sub_of[v as usize] = nodes.len() as u32;
                nodes.push(v);
            }
        }
        let mut rows: Vec<(u32, u32, u32)> = Vec::new();
        for &u in &nodes {
            topo.out().for_each_neighbor_row(u, |v, e| {
                if keep[v as usize] && within.is_none_or(|m| m.keep(e)) {
                    rows.push((e, sub_of[u as usize], sub_of[v as usize]));
                }
            });
        }
        rows.sort_unstable();
        let src = rows.iter().map(|r| r.1).collect();
        let dst = rows.iter().map(|r| r.2).collect();
        let topology = Topology::build(nodes.len(), src, dst);
        (nodes, topology, rows.iter().map(|r| r.0).collect())
    }

    #[test]
    fn is_the_graph_built_from_the_kept_rows() {
        let mut state = 11u64;
        let mut next = |k: u64| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) % k
        };
        // The last is over the sizes from which passes run in parallel.
        for (case, m) in [0, 1, 40, 700, 700, 5000, 80_000].into_iter().enumerate() {
            let n = 1 + m / 6 + next(9);
            // Half the ends at a few hubs.
            let mut end = |_| match next(2) {
                0 => next(n) as u32,
                _ => next(n.min(4)) as u32,
            };
            let src: Vec<u32> = (0..m).map(&mut end).collect();
            let dst: Vec<u32> = (0..m).map(&mut end).collect();
            let mask: Vec<bool> = (0..m).map(|_| next(4) > 0).collect();
            let mask = EdgeMask::from_bools(&mask);
            let build =
                |order| Topology::build_ordered(n as usize, src.clone(), dst.clone(), order);
            // A hub, a third of the nodes, nearly all, all.
            for left_out in 0..4 {
                let keep: Vec<bool> = (0..n)
                    .map(|v| match left_out {
                        0 => v != 1,
                        1 => next(3) > 0,
                        2 => next(8) == 0,
                        _ => false,
                    })
                    .collect();
                for within in [None, Some(&mask)] {
                    for topo in [
                        build(NodeOrder::AsGiven),
                        build(NodeOrder::InDegree),
                        build(NodeOrder::InDegree).compressed(None),
                    ] {
                        let what = format!("case {case}, {left_out}, {}", within.is_some());
                        let (nodes, expect, edges) = by_rows(&topo, &keep, within);
                        let sub = without_nodes(&topo, &keep, within);
                        assert_eq!(sub.nodes, nodes, "{what}");
                        let (got, want) = (&sub.topology, &expect);
                        assert_eq!(got.n_edges(), want.n_edges(), "{what}");
                        assert_eq!(got.out().offsets, want.out().offsets, "{what}");
                        assert_eq!(got.out().targets, want.out().targets, "{what}");
                        // The transpose first: it must not need the ids held.
                        assert_eq!(got.incoming().targets, want.incoming().targets, "{what}");
                        assert_eq!(got.incoming().edge_ids, want.incoming().edge_ids, "{what}");
                        assert_eq!(got.out().edge_ids, want.out().edge_ids, "{what}");
                        assert_eq!(sub.edges(), edges, "{what}");
                        let column: Vec<u64> = (0..m).map(|e| e * 3).collect();
                        let gathered: Vec<u64> = edges.iter().map(|&e| u64::from(e) * 3).collect();
                        assert_eq!(sub.gather(&column), gathered, "{what}");
                        // The kernel that passes over the nodes instead.
                        let labels = super::super::connected_components_weak(want, None);
                        let named: Vec<u32> = labels
                            .iter()
                            .map(|&l| topo.original_id(nodes[l as usize]))
                            .collect();
                        let over = super::super::connected_components_weak_without;
                        let all = over(&topo, &keep, within);
                        let over: Vec<u32> = nodes.iter().map(|&v| all[v as usize]).collect();
                        assert_eq!(over, named, "{what}");
                    }
                }
            }
        }
    }

    #[test]
    fn honours_an_edge_mask_and_keeps_isolated_nodes() {
        let topo = Topology::build(3, vec![0, 1], vec![1, 2]);
        let mask = EdgeMask::from_bools(&[true, false]);
        let sub = without_nodes(&topo, &[false, true, true], Some(&mask));
        assert_eq!(sub.nodes, vec![1, 2]);
        assert!(sub.edges().is_empty());
        assert_eq!(sub.topology.n_nodes(), 2);
    }

    #[test]
    fn nodes_are_numbered_as_a_build_of_the_kept_rows_numbers_them() {
        // Rows over ids 0..n, interned by hand: the parent, relabelled or not,
        // and the kept rows alone.
        let intern = |rows: &[(u32, u32)]| {
            let mut ids: Vec<u32> = Vec::new();
            let mut dense = |x: u32| match ids.iter().position(|&i| i == x) {
                Some(p) => p as u32,
                None => {
                    ids.push(x);
                    ids.len() as u32 - 1
                }
            };
            let ends: Vec<(u32, u32)> = rows.iter().map(|&(s, d)| (dense(s), dense(d))).collect();
            (ids, ends)
        };
        let mut state = 7u64;
        let mut next = |k: u64| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) % k
        };
        for case in 0..60 {
            let n = 2 + next(40);
            let rows: Vec<(u32, u32)> = (0..next(120))
                .map(|_| (next(n) as u32, next(n) as u32))
                .collect();
            let keep: Vec<bool> = rows.iter().map(|_| next(3) < case % 4).collect();
            let kept: Vec<(u32, u32)> = rows
                .iter()
                .zip(&keep)
                .filter_map(|(&r, &k)| k.then_some(r))
                .collect();
            let (ids, ends) = intern(&rows);
            let (expect, _) = intern(&kept);
            let (src, dst): (Vec<u32>, Vec<u32>) = ends.into_iter().unzip();
            for order in [NodeOrder::AsGiven, NodeOrder::InDegree] {
                let topo = Topology::build_ordered(ids.len(), src.clone(), dst.clone(), order);
                let got: Vec<u32> = nodes_by_first_edge(&topo, &EdgeMask::from_bools(&keep))
                    .into_iter()
                    .map(|v| ids[topo.original_id(v) as usize])
                    .collect();
                assert_eq!(got, expect, "case {case}, {order:?}");
            }
        }
    }
}
