//! Local clustering coefficients that respect direction (URSA-232), beside
//! [`super::clustering_coefficient`], which reads the graph as undirected.
//!
//! Both read the **simple directed graph**: parallel rows are one edge, and
//! self-loops are left out. With `m(u, v)` the edges between two nodes, 0, 1
//! or 2 (one each way), and `N(u)` the nodes joined to `u` either way, of
//! which there are `d(u)`:
//!
//! - [`clustering_graphalytics`], the LCC of LDBC Graphalytics on a directed
//!   graph, is the share of the ordered pairs of `N(u)` joined by an edge from
//!   the first to the second: the sum of `m(v, w)` over the pairs
//!   `{v, w}` of `N(u)`, over `d(u) (d(u) - 1)`.
//! - [`clustering_fagiolo`], `nx.clustering` of a `DiGraph` (Fagiolo 2007), is
//!   the directed triangles through `u`, the sum of `m(u, v) m(v, w) m(w, u)`,
//!   over the most its edges could close: `t (t - 1) - 2 r`, `t` its edges in
//!   and out and `r` how many of its pairs are reciprocated.
//!
//! On a graph with every edge both ways each is the undirected coefficient.
//! The sums are of integers, with one division at the end, so the bits do not
//! depend on the threads or on how the nodes are numbered.

use super::motifs::{Upper, IN, MUTUAL, OUT};
use super::triangle_corners::{codes_index, corner_sums, Corners};
use crate::topology::{EdgeMask, Topology};

/// What a triangle gives its corners, by the codes of its pairs.
fn table(of: impl Fn(u64, u64, u64) -> [u64; 3]) -> [Corners<1>; 64] {
    let mut table = [[[0]; 3]; 64];
    for ab in OUT..=MUTUAL {
        for ac in OUT..=MUTUAL {
            for bc in OUT..=MUTUAL {
                let edges = |code: u8| u64::from(code.count_ones());
                table[codes_index(ab, ac, bc)] = of(edges(ab), edges(ac), edges(bc)).map(|x| [x]);
            }
        }
    }
    table
}

/// Each node's sum over its triangles by `table`, over `pairs` of its joined
/// pairs by code; 0 for a node without a triangle.
fn coefficients(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    table: &[Corners<1>; 64],
    pairs: impl Fn([u64; 3]) -> u64,
) -> Vec<f64> {
    let upper = Upper::build(topo, mask);
    let mut ends = vec![[0u32; 3]; topo.n_nodes()];
    for (&v, at) in upper.order.iter().zip(upper.ends()) {
        ends[v as usize] = at;
    }
    let sums = corner_sums(&upper, |_, codes| &table[codes]);
    sums.into_iter()
        .zip(ends)
        .map(|([sum], ends)| match sum {
            0 => 0.0,
            // Two joined pairs or more, so there are pairs to divide by.
            _ => sum as f64 / pairs(ends.map(u64::from)) as f64,
        })
        .collect()
}

/// Per node, the share of the ordered pairs of its neighbours, in or out, that
/// an edge joins: LDBC Graphalytics' local clustering coefficient. 0 for a
/// node with fewer than two neighbours. Between 0 and 1.
pub fn clustering_graphalytics(topo: &Topology, mask: Option<&EdgeMask>) -> Vec<f64> {
    // A corner is given the edges between the two others.
    let across = table(|ab, ac, bc| [bc, ac, ab]);
    coefficients(topo, mask, &across, |ends| {
        let d: u64 = ends.iter().sum();
        d * (d - 1)
    })
}

/// Per node, the directed triangles through it over the most its edges could
/// close: Fagiolo's coefficient, as `nx.clustering` computes for a `DiGraph`.
/// 0 for a node in no triangle. Between 0 and 1.
pub fn clustering_fagiolo(topo: &Topology, mask: Option<&EdgeMask>) -> Vec<f64> {
    let through = table(|ab, ac, bc| [ab * ac * bc; 3]);
    coefficients(topo, mask, &through, |ends| {
        let mutual = ends[usize::from(MUTUAL) - 1];
        let total = ends[usize::from(OUT) - 1] + ends[usize::from(IN) - 1] + 2 * mutual;
        total * (total - 1) - 2 * mutual
    })
}

#[cfg(test)]
mod tests {
    use super::super::clustering_coefficient;
    use super::super::motifs::testing::{matrix, random_graph};
    use super::*;

    #[test]
    fn both_match_their_definitions() {
        for (n, m, seed) in [
            (4, 9, 7),
            (9, 30, 1),
            (30, 300, 3),
            (40, 900, 4),
            (150, 1_500, 5),
        ] {
            let (topo, mask) = random_graph(n, m, seed);
            for mask in [None, Some(&mask)] {
                let edge = matrix(&topo, mask);
                let n = topo.n_nodes();
                let e = |a: usize, b: usize| u64::from(edge[a][b]);
                let ways = |a: usize, b: usize| e(a, b) + e(b, a);
                let (mut ldbc, mut fagiolo) = (vec![0.0; n], vec![0.0; n]);
                for u in 0..n {
                    let near: Vec<usize> = (0..n).filter(|&v| ways(u, v) > 0).collect();
                    let (mut between, mut triangles) = (0, 0);
                    for &v in &near {
                        for &w in &near {
                            between += e(v, w);
                            triangles += ways(u, v) * ways(v, w) * ways(w, u);
                        }
                    }
                    let d = near.len() as u64;
                    let total: u64 = near.iter().map(|&v| ways(u, v)).sum();
                    let mutual = near.iter().filter(|&&v| ways(u, v) == 2).count() as u64;
                    if between > 0 {
                        ldbc[u] = between as f64 / (d * (d - 1)) as f64;
                        fagiolo[u] =
                            triangles as f64 / (2 * (total * (total - 1) - 2 * mutual)) as f64;
                    }
                }
                assert_eq!(clustering_graphalytics(&topo, mask), ldbc);
                assert_eq!(clustering_fagiolo(&topo, mask), fagiolo);
            }
        }
    }

    /// With every edge both ways, both are the undirected coefficient.
    #[test]
    fn a_symmetric_graph_has_the_undirected_coefficients() {
        let (topo, _) = random_graph(40, 200, 9);
        let sym = topo.symmetric();
        let want = clustering_coefficient(&topo, None);
        for got in [
            clustering_graphalytics(sym, None),
            clustering_fagiolo(sym, None),
        ] {
            for (g, w) in got.iter().zip(&want) {
                assert!((g - w).abs() < 1e-15, "{g} {w}");
            }
        }
    }

    #[test]
    fn no_nodes_and_no_edges() {
        for n in [0, 3] {
            let topo = Topology::build(n, vec![], vec![]);
            assert_eq!(clustering_graphalytics(&topo, None), vec![0.0; n]);
            assert_eq!(clustering_fagiolo(&topo, None), vec![0.0; n]);
        }
    }
}
