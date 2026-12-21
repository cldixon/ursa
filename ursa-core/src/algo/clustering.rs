//! Local clustering coefficient — derived from triangles and undirected degree.
//!
//! For node `u` with undirected degree `k(u)` and `T(u)` triangles through it,
//! the local clustering coefficient is
//!
//! ```text
//! C(u) = 2 * T(u) / (k(u) * (k(u) - 1))
//! ```
//!
//! the fraction of `u`'s neighbour pairs that are themselves connected. Nodes
//! with degree < 2 have no pairs and are defined to 0.0. Reuses the per-node
//! triangle counts and undirected degrees from [`super::triangle`], so it costs
//! essentially one extra pass over the (already computed) counts.

use crate::parallel::*;

use super::triangle::triangles_and_degrees;
use crate::topology::{EdgeMask, Topology, UndirectedCsr};

/// Local clustering coefficient from per-node triangle counts already computed
/// over the *same* undirected adjacency.
///
/// Split out from [`clustering_coefficient`] because the triangle pass is the
/// expensive half and `triangle_count` computes exactly the same thing: a query
/// naming both kernels resolves the view and counts triangles once, then calls
/// this. `triangles` must be indexed by the same dense node ids as `adj` — pair it
/// with `per_node_triangles(adj)`, not with counts from a different view.
pub fn clustering_from_triangles(adj: &UndirectedCsr, triangles: &[u64]) -> Vec<f64> {
    clustering_of(|u| adj.degree(u) as f64, triangles)
}

/// [`clustering_from_triangles`] from the undirected degrees alone, as
/// [`super::triangles_and_degrees`] returns them with the counts: the same
/// coefficients, bit for bit, without the undirected adjacency (URSA-43).
pub fn clustering_from_degrees(degree: &[u32], triangles: &[u64]) -> Vec<f64> {
    clustering_of(|u| f64::from(degree[u as usize]), triangles)
}

/// The coefficient of each node, whose undirected degree is `degree(u)`.
fn clustering_of(degree: impl Fn(u32) -> f64 + Sync + Send, triangles: &[u64]) -> Vec<f64> {
    (0..triangles.len())
        .into_par_iter()
        .map(|u| {
            let k = degree(u as u32);
            if k < 2.0 {
                0.0
            } else {
                2.0 * triangles[u] as f64 / (k * (k - 1.0))
            }
        })
        .collect()
}

/// Per-node local clustering coefficient, dense-indexed (`0.0..=1.0`). A subgraph
/// `mask` restricts both the triangles and the degree to kept edges (as over
/// the masked undirected view, which is not built: see
/// [`super::triangles_and_degrees`]).
pub fn clustering_coefficient(topo: &Topology, mask: Option<&EdgeMask>) -> Vec<f64> {
    if topo.n_nodes() == 0 {
        return Vec::new();
    }
    let (triangles, degree) = triangles_and_degrees(topo, mask);
    clustering_from_degrees(&degree, &triangles)
}

/// Weighted local clustering over the symmetric view `sym` (one row each way
/// per pair, no self-loop, neighbours in order, as
/// [`super::symmetric_view_weighted`] builds it) and its row weights `w`:
/// NetworkX's `clustering(U, weight=...)`, the geometric mean of Onnela et
/// al. Each triangle `i, j, k` through `i` adds the cube root of the product
/// of its three weights, each over the largest weight of the view; the sum,
/// twice, is over `k(i) (k(i) - 1)`. A node of degree under 2 scores 0, and
/// every node scores 0 when no weight is above 0.
///
/// Each node's sum runs over its neighbour pairs in order and is its own, so
/// the coefficients are the same bits on any thread count.
pub fn weighted_clustering(sym: &Topology, w: &[f64]) -> Vec<f64> {
    /// A node's neighbours and their scaled weights, in order.
    type Rows = Vec<(u32, f64)>;
    let n = sym.n_nodes();
    let max = w.iter().copied().fold(0.0f64, f64::max);
    if max <= 0.0 {
        return vec![0.0; n];
    }
    let adj = sym.out();
    adj.edge_ids.get();
    let rows = |u: u32, into: &mut Vec<(u32, f64)>| {
        into.clear();
        adj.for_each_neighbor_row(u, |v, e| into.push((v, w[e as usize] / max)));
    };
    (0..n)
        .into_par_iter()
        .map_init(
            || (Vec::new(), Vec::new()),
            |(mine, theirs): &mut (Rows, Rows), i| {
                rows(i as u32, mine);
                let k = mine.len();
                if k < 2 {
                    return 0.0;
                }
                let mut sum = 0.0f64;
                for (at, &(j, wij)) in mine.iter().enumerate() {
                    rows(j, theirs);
                    // The k after j among i's neighbours that are j's too.
                    let (mut a, mut b) = (at + 1, 0);
                    while a < k && b < theirs.len() {
                        let (x, wik) = mine[a];
                        let (y, wjk) = theirs[b];
                        match x.cmp(&y) {
                            std::cmp::Ordering::Less => a += 1,
                            std::cmp::Ordering::Greater => b += 1,
                            std::cmp::Ordering::Equal => {
                                sum += (wij * wjk * wik).cbrt();
                                a += 1;
                                b += 1;
                            }
                        }
                    }
                }
                let k = k as f64;
                2.0 * sum / (k * (k - 1.0))
            },
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triangle_is_fully_clustered() {
        // 0-1-2 triangle: every node's two neighbours are connected -> C = 1.0
        let t = Topology::build(3, vec![0, 0, 1, 2], vec![1, 2, 2, 0]);
        assert_eq!(clustering_coefficient(&t, None), vec![1.0, 1.0, 1.0]);
    }

    #[test]
    fn path_center_has_zero_clustering() {
        // 0-1-2 path: node 1 has two unconnected neighbours -> C(1) = 0; ends deg<2
        let t = Topology::build(3, vec![0, 1], vec![1, 2]);
        assert_eq!(clustering_coefficient(&t, None), vec![0.0, 0.0, 0.0]);
    }

    #[test]
    fn star_hub_has_zero_leaves_undefined() {
        // star: hub 0 connected to 1,2,3 (no edges among leaves) -> C(0) = 0
        let t = Topology::build(4, vec![0, 0, 0], vec![1, 2, 3]);
        let cc = clustering_coefficient(&t, None);
        assert_eq!(cc[0], 0.0); // hub: neighbours not interconnected
        assert_eq!(cc[1], 0.0); // leaf: degree 1 -> 0.0
    }

    #[test]
    fn half_clustered_node() {
        // node 0 has neighbours 1,2,3; one edge among them (1-2) -> C(0) = 2*1/(3*2) = 1/3
        let t = Topology::build(4, vec![0, 0, 0, 1], vec![1, 2, 3, 2]);
        let cc = clustering_coefficient(&t, None);
        assert!((cc[0] - 1.0 / 3.0).abs() < 1e-12);
    }

    #[test]
    fn weighted_clustering_matches_networkx() {
        // U = nx.Graph(); U.add_weighted_edges_from([(0,1,2),(0,2,4),(1,2,1),(0,3,3),(2,3,2)])
        // nx.clustering(U, weight='weight')
        let t = Topology::build(4, vec![0, 0, 1, 0, 2], vec![1, 2, 2, 3, 3]);
        let (sym, sw) = super::super::symmetric_view_weighted(&t, &[2.0, 4.0, 1.0, 3.0, 2.0], None);
        let cc = weighted_clustering(&sym, &sw);
        let want = [
            0.4070415950512347,
            0.5,
            0.4070415950512347,
            0.7211247851537042,
        ];
        for (g, w) in cc.iter().zip(want) {
            assert!((g - w).abs() < 1e-12, "{cc:?}");
        }
    }
}
