//! A graph with some of its nodes removed, as a topology of its own (URSA-131).
//!
//! An [`EdgeMask`] removes edges and keeps every node, which is what
//! removing edges means (NetworkX's `remove_edges_from`). Removing a node is
//! more: the node leaves the graph, so it is not an isolated node of the
//! result. That changes what node counts mean to PageRank's teleport, to
//! closeness's share of the nodes reached, to a sampled betweenness's
//! sources and to every statistic, so a mask alone is not enough.
//! [`without_nodes`] compacts the parent's index instead: one pass over the
//! kept nodes' out-slots (through the mask the caller already has, as
//! [`EdgeMask::induced`] builds it) and one CSR build, with no ids to read or
//! hash again.
//!
//! The kept nodes are numbered in the parent's original (first-seen) order,
//! and the kept edges keep the parent's edge order, so a result over the
//! compacted graph comes out in the order the parent's would, without the
//! removed rows, and ties are broken as the parent breaks them.

use crate::blocks::Blocks;
use crate::parallel::*;
use crate::topology::{EdgeMask, Topology};

/// A parent graph with nodes removed: its topology, and the way back to the
/// parent's numbering.
#[derive(Debug)]
pub struct Subgraph {
    /// The kept nodes and edges, numbered `0..nodes.len()` and
    /// `0..edges.len()`.
    pub topology: Topology,
    /// The parent's dense node behind each node of `topology`, in the
    /// parent's original (first-seen) order.
    pub nodes: Vec<u32>,
    /// The parent's edge id behind each edge id of `topology`. Ascending.
    pub edges: Vec<u32>,
}

/// `topo` without the nodes `keep` does not keep (`keep[v]`, one flag per
/// dense node) and every edge at one of them, and without the edges `within`
/// does not keep, when it is given.
pub fn without_nodes(topo: &Topology, keep: &[bool], within: Option<&EdgeMask>) -> Subgraph {
    let n = topo.n_nodes();
    assert_eq!(keep.len(), n, "one flag per node");
    let mut sub_of = vec![u32::MAX; n];
    let mut nodes = Vec::new();
    for o in 0..n as u32 {
        let v = topo.node_of_original(o);
        if keep[v as usize] {
            sub_of[v as usize] = nodes.len() as u32;
            nodes.push(v);
        }
    }
    let kept = EdgeMask::induced(topo, keep, within);
    let mut rows: Vec<(u32, u32, u32)> = Vec::with_capacity(kept.n_kept());
    let out = topo.out();
    for &u in &nodes {
        out.for_each_neighbor_row(u, |v, e| {
            if kept.keep(e) {
                rows.push((e, sub_of[u as usize], sub_of[v as usize]));
            }
        });
    }
    rows.sort_unstable_by_key(|r| r.0);
    let edges = rows.iter().map(|r| r.0).collect();
    let src = rows.iter().map(|r| r.1).collect();
    let dst = rows.iter().map(|r| r.2).collect();
    Subgraph {
        topology: Topology::build(nodes.len(), src, dst),
        nodes,
        edges,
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
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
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
        assert_eq!(sub.edges, vec![0, 3, 4]);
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

    #[test]
    fn honours_an_edge_mask_and_keeps_isolated_nodes() {
        let topo = Topology::build(3, vec![0, 1], vec![1, 2]);
        let mask = EdgeMask::from_bools(&[true, false]);
        let sub = without_nodes(&topo, &[false, true, true], Some(&mask));
        assert_eq!(sub.nodes, vec![1, 2]);
        assert!(sub.edges.is_empty());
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
