//! What a partition of the nodes, from any algorithm or from the user's own
//! data, comes to: each community's edges inside and across its border, and
//! the scores made of them (modularity, coverage, conductance; URSA-182).
//!
//! Edges are read as undirected, as [`super::louvain`] and [`super::leiden`]
//! read them: every row counts, parallel and opposite ones add up, and a
//! self-loop is an edge inside its node's community that adds twice its
//! weight to the volume. That is NetworkX's `MultiGraph` of the rows.

use crate::topology::{EdgeMask, Topology};

/// The communities of a partition, by label.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CommunityTotals {
    /// The number of nodes.
    pub size: Vec<u64>,
    /// The weight of the edges with both ends inside, each edge once.
    pub internal: Vec<f64>,
    /// The weight of the edges with one end inside.
    pub cut: Vec<f64>,
}

/// The totals of the communities `0..k` that `labels` (one per node, each
/// below `k`) puts the nodes in, over the edges `mask` keeps. An edge weighs
/// its `weights` entry, or 1. The sums run in the topology's edge order, so
/// they are the same on any thread count.
pub fn community_totals(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    labels: &[u32],
    k: usize,
) -> CommunityTotals {
    assert_eq!(labels.len(), topo.n_nodes(), "one label per node");
    let mut totals = CommunityTotals {
        size: vec![0; k],
        internal: vec![0.0; k],
        cut: vec![0.0; k],
    };
    for &c in labels {
        totals.size[c as usize] += 1;
    }
    let out = topo.out();
    for (u, &cu) in labels.iter().enumerate() {
        let mut add = |v: u32, w: f64| {
            let cv = labels[v as usize];
            if cv == cu {
                totals.internal[cu as usize] += w;
            } else {
                totals.cut[cu as usize] += w;
                totals.cut[cv as usize] += w;
            }
        };
        // Without a mask or weights the edge ids are not read, so never
        // built (#170).
        if mask.is_none() && weights.is_none() {
            out.for_each_neighbor(u as u32, |v| add(v, 1.0));
        } else {
            out.for_each_neighbor_row(u as u32, |v, e| {
                if mask.is_none_or(|m| m.keep(e)) {
                    add(v, weights.map_or(1.0, |w| w[e as usize]));
                }
            });
        }
    }
    totals
}

impl CommunityTotals {
    /// The weighted degrees of community `c`'s nodes, summed.
    fn volume(&self, c: usize) -> f64 {
        2.0 * self.internal[c] + self.cut[c]
    }

    /// Every node's weighted degree, summed: twice the weight of the edges.
    fn total_volume(&self) -> f64 {
        (0..self.size.len()).map(|c| self.volume(c)).sum()
    }

    /// The partition's modularity at `resolution`: over the communities, the
    /// share of the edge weight inside less `resolution` times the square of
    /// the share of the volume. `None` for a graph without edge weight.
    pub fn modularity(&self, resolution: f64) -> Option<f64> {
        let m2 = self.total_volume();
        (m2 > 0.0).then(|| {
            (0..self.size.len())
                .map(|c| {
                    let share = self.volume(c) / m2;
                    2.0 * self.internal[c] / m2 - resolution * share * share
                })
                .sum()
        })
    }

    /// The share of the edge weight that is inside communities. `None` for a
    /// graph without edge weight.
    pub fn coverage(&self) -> Option<f64> {
        let m2 = self.total_volume();
        (m2 > 0.0).then(|| 2.0 * self.internal.iter().sum::<f64>() / m2)
    }

    /// Each community's conductance: the weight of its cut over the volume of
    /// the community or of the rest of the graph, whichever is less. `None`
    /// where either is 0.
    pub fn conductance(&self) -> Vec<Option<f64>> {
        let m2 = self.total_volume();
        let k = self.size.len();
        // Whether anything is outside is counted, not left to the rounding
        // of `m2 - volume`.
        let with_volume = (0..k).filter(|&c| self.volume(c) > 0.0).count();
        (0..k)
            .map(|c| {
                let volume = self.volume(c);
                (volume > 0.0 && with_volume > 1).then(|| self.cut[c] / volume.min(m2 - volume))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totals_count_every_row_and_a_loop_twice() {
        // Community 0: nodes 0, 1 (rows each way, and a loop at 1); 1: node 2;
        // 2: node 3, on no edge.
        let t = Topology::build(4, vec![0, 1, 1, 1], vec![1, 0, 1, 2]);
        let w = [1.0, 2.0, 3.0, 4.0];
        let s = community_totals(&t, Some(&w), None, &[0, 0, 1, 2], 3);
        assert_eq!(s.size, [2, 1, 1]);
        assert_eq!(s.internal, [6.0, 0.0, 0.0]);
        assert_eq!(s.cut, [4.0, 4.0, 0.0]);
        // m = 10; volumes 16, 4 and 0.
        assert!((s.modularity(1.0).unwrap() - (0.6 - 0.64 - 0.04)).abs() < 1e-15);
        assert_eq!(s.coverage(), Some(0.6));
        assert_eq!(s.conductance(), [Some(1.0), Some(1.0), None]);
        let unweighted = community_totals(&t, None, None, &[0, 0, 1, 2], 3);
        assert_eq!(unweighted.internal, [3.0, 0.0, 0.0]);
    }

    #[test]
    fn no_edge_weight_has_no_score() {
        let t = Topology::build(2, vec![0], vec![1]);
        let s = community_totals(&t, Some(&[0.0]), None, &[0, 1], 2);
        assert_eq!((s.modularity(1.0), s.coverage()), (None, None));
        assert_eq!(s.conductance(), [None, None]);
        // Everything in one community: nothing outside to compare with.
        let s = community_totals(&t, Some(&[0.1]), None, &[0, 0], 1);
        assert_eq!(s.conductance(), [None]);
        assert_eq!(s.modularity(1.0), Some(0.0));
    }
}
