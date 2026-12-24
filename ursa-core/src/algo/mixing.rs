//! Who links to whom, by a label of the nodes ([`mixing_matrix`]) or by
//! their degree ([`rich_club`]); URSA-190.
//!
//! The mixing matrix reads the edges as assortativity does
//! ([`crate::catalog::stats::assortativity`]): `Out` is each kept row, from
//! its source to its target, and `Both` the simple undirected view (one edge
//! per distinct pair, self-loops dropped), each edge read from both ends.

use super::triangle::{undirected_view, UndirectedView};
use crate::topology::{Direction, EdgeMask, Topology};

/// The two ends of every edge of a graph read in a direction.
pub(crate) struct EdgeEnds<'a> {
    topo: &'a Topology,
    mask: Option<&'a EdgeMask>,
    /// The undirected view, for `Both`.
    view: Option<UndirectedView<'a>>,
}

impl<'a> EdgeEnds<'a> {
    pub(crate) fn new(topo: &'a Topology, mask: Option<&'a EdgeMask>, dir: Direction) -> Self {
        let view = (dir == Direction::Both).then(|| undirected_view(topo, mask));
        EdgeEnds { topo, mask, view }
    }

    /// Calls `f` with the source and target of each row, or with both ends
    /// of each undirected edge twice, once from each, in node order.
    pub(crate) fn for_each(&self, mut f: impl FnMut(u32, u32)) {
        let n = self.topo.n_nodes() as u32;
        match &self.view {
            Some(view) => {
                let adj = view.get();
                for u in 0..n {
                    for &v in adj.neighbors(u) {
                        f(u, v);
                    }
                }
            }
            None => {
                for u in 0..n {
                    self.topo
                        .for_each_neighbor(u, Direction::Out, self.mask, |v| f(u, v));
                }
            }
        }
    }

    /// The edges that `calls` calls of [`Self::for_each`]'s function are.
    pub(crate) fn edges(&self, calls: u64) -> u64 {
        match self.view {
            Some(_) => calls / 2,
            None => calls,
        }
    }
}

/// The edges between each pair of labels, in the order of the pairs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Mixing {
    pub source: Vec<u32>,
    pub target: Vec<u32>,
    /// The edges from a node labelled `source` to one labelled `target`. For
    /// `Both` each edge is read from both ends, so one between two nodes of
    /// one label counts twice, as in `nx.attribute_mixing_matrix` of an
    /// undirected graph.
    pub count: Vec<u64>,
    /// The edges with an end that has no label, which are in no pair.
    pub left_out: u64,
    /// The edges, those left out included.
    pub edges: u64,
}

/// The edges `mask` keeps between each ordered pair of the labels `0..k`,
/// one row per pair that has any. `labels` is one label per node, below `k`,
/// or `None`. The counts are integers, so they do not depend on the order
/// they are added in.
pub fn mixing_matrix(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    labels: &[Option<u32>],
    k: usize,
    dir: Direction,
) -> Mixing {
    assert_eq!(labels.len(), topo.n_nodes(), "one label per node");
    let ends = EdgeEnds::new(topo, mask, dir);
    let (mut calls, mut left_out) = (0u64, 0u64);
    // Calls `f` with the pair of labels of each edge, as one number.
    let mut pairs = |f: &mut dyn FnMut(u64)| {
        ends.for_each(|u, v| {
            calls += 1;
            match (labels[u as usize], labels[v as usize]) {
                (Some(a), Some(b)) => f(u64::from(a) * k as u64 + u64::from(b)),
                _ => left_out += 1,
            }
        })
    };
    let mut out = Mixing::default();
    let mut push = |pair: u64, count: u64| {
        out.source.push((pair / k as u64) as u32);
        out.target.push((pair % k as u64) as u32);
        out.count.push(count);
    };
    // A count per possible pair while those are no more than the edges; else
    // (a label per node, say) the pairs themselves, sorted.
    let cells = (k as u64).saturating_mul(k as u64);
    if cells <= (topo.n_edges() as u64).max(1 << 12) {
        let mut counts = vec![0u64; cells as usize];
        pairs(&mut |pair| counts[pair as usize] += 1);
        for (pair, &count) in counts.iter().enumerate().filter(|(_, &c)| c > 0) {
            push(pair as u64, count);
        }
    } else {
        let mut all: Vec<u64> = Vec::new();
        pairs(&mut |pair| all.push(pair));
        #[cfg(feature = "rayon")]
        {
            use crate::parallel::*;
            all.par_sort_unstable();
        }
        #[cfg(not(feature = "rayon"))]
        all.sort_unstable();
        for run in all.chunk_by(|a, b| a == b) {
            push(run[0], run.len() as u64);
        }
    }
    out.left_out = ends.edges(left_out);
    out.edges = ends.edges(calls);
    out
}

/// How densely the nodes above each degree are joined: index `k` is the
/// nodes with more than `k` neighbours.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RichClub {
    /// How many nodes have more than `k` neighbours; at least 2.
    pub nodes: Vec<u64>,
    /// The edges with both ends among them.
    pub edges: Vec<u64>,
    /// The share of their pairs that are joined, `2E / (N(N - 1))`.
    pub coefficient: Vec<f64>,
}

/// The rich-club coefficient at every degree `k` from 0 for as long as two
/// nodes have more neighbours than that, over the simple undirected view:
/// `nx.rich_club_coefficient(U, normalized=False)`. Linear in the edges.
pub fn rich_club(topo: &Topology, mask: Option<&EdgeMask>) -> RichClub {
    let n = topo.n_nodes() as u32;
    let view = undirected_view(topo, mask);
    let adj = view.get();
    let degree = |v: u32| adj.degree(v);
    let top = (0..n).map(degree).max().unwrap_or(0);
    // Per degree: the nodes of it, and the edges whose lesser end has it.
    let (mut nodes, mut edges) = (vec![0u64; top + 1], vec![0u64; top + 1]);
    for u in 0..n {
        let du = degree(u);
        nodes[du] += 1;
        for &v in adj.neighbors(u) {
            if v > u {
                edges[du.min(degree(v))] += 1;
            }
        }
    }
    // An edge is among the nodes above `k` when its lesser end is.
    let (mut n_above, mut e_above) = (nodes.iter().sum::<u64>(), edges.iter().sum::<u64>());
    let mut out = RichClub::default();
    for k in 0..=top {
        n_above -= nodes[k];
        e_above -= edges[k];
        if n_above < 2 {
            break;
        }
        out.nodes.push(n_above);
        out.edges.push(e_above);
        let pairs = n_above as f64 * (n_above - 1) as f64;
        out.coefficient.push(2.0 * e_above as f64 / pairs);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 0 -> 1 twice, 1 -> 0, 1 -> 2, 2 -> 2, 2 -> 3, and 4 alone.
    fn graph() -> Topology {
        Topology::build(5, vec![0, 0, 1, 1, 2, 2], vec![1, 1, 0, 2, 2, 3])
    }

    fn rows(m: &Mixing) -> Vec<(u32, u32, u64)> {
        (0..m.count.len())
            .map(|i| (m.source[i], m.target[i], m.count[i]))
            .collect()
    }

    #[test]
    fn mixing_counts_rows_or_edges_from_both_ends() {
        let labels = [Some(0), Some(0), Some(1), None, Some(1)];
        let out = mixing_matrix(&graph(), None, &labels, 2, Direction::Out);
        assert_eq!(rows(&out), [(0, 0, 3), (0, 1, 1), (1, 1, 1)]);
        assert_eq!((out.left_out, out.edges), (1, 6));
        let both = mixing_matrix(&graph(), None, &labels, 2, Direction::Both);
        assert_eq!(rows(&both), [(0, 0, 2), (0, 1, 1), (1, 0, 1)]);
        assert_eq!((both.left_out, both.edges), (1, 3));
    }

    /// Many labels are counted by sorting the pairs: the same counts.
    #[test]
    fn sorted_pairs_count_as_cells_do() {
        let labels = [Some(0), Some(0), Some(1), None, Some(1)];
        for dir in [Direction::Out, Direction::Both] {
            let few = mixing_matrix(&graph(), None, &labels, 2, dir);
            let many = mixing_matrix(&graph(), None, &labels, 1000, dir);
            assert_eq!(few, many);
        }
    }

    #[test]
    fn mixing_of_nothing() {
        let empty = Topology::build(0, vec![], vec![]);
        assert_eq!(
            mixing_matrix(&empty, None, &[], 0, Direction::Out),
            Mixing::default()
        );
        let none = mixing_matrix(&graph(), None, &[None; 5], 0, Direction::Out);
        assert_eq!((none.count.len(), none.left_out), (0, 6));
    }

    #[test]
    fn rich_club_of_a_tailed_triangle() {
        // A triangle 0-1-2 with a tail 2-3, and 4 alone: degrees 2 2 3 1 0.
        let t = Topology::build(5, vec![0, 1, 2, 2, 3], vec![1, 2, 0, 3, 3]);
        let r = rich_club(&t, None);
        assert_eq!(r.nodes, [4, 3]);
        assert_eq!(r.edges, [4, 3]);
        assert_eq!(r.coefficient, [4.0 / 6.0, 1.0]);
        let empty = Topology::build(3, vec![], vec![]);
        assert_eq!(rich_club(&empty, None), RichClub::default());
    }
}
