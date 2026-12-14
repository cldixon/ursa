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

#[cfg(test)]
mod tests {
    use super::*;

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
}
