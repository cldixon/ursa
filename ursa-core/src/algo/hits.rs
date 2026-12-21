//! HITS hubs and authorities, and the average degree of a node's
//! neighbours.
//!
//! **HITS** (Kleinberg) gives every node two scores: a good *authority* is
//! pointed to by good hubs, and a good *hub* points to good authorities.
//! Each round, every node's authority is the sum of the hub scores of the
//! nodes pointing to it (`a = A^T h`, over the in-edges), and every node's
//! hub score the sum of the authorities it points to (`h = A a`, over the
//! out-edges), each times the weight of the row that joins them. The hub
//! vector is then scaled to a maximum of 1. That is NetworkX's
//! `hits(G)` (power iteration) step for step: the run starts from the
//! uniform hub vector, stops once a round changes the hub scores by less
//! than `tol` in total (L1, NetworkX's own stop here, unscaled), and both
//! vectors are scaled to sum to 1 at the end. The authorities are the ones
//! computed from the hub scores before the last round's, as NetworkX's are.
//!
//! **Average neighbour degree** is NetworkX's
//! `average_neighbor_degree(G, source=dir, target=dir, weight=...)`: the
//! mean degree (in the same direction) of the nodes a node reaches over its
//! rows in `dir`, each neighbour once per row. Weighted, each neighbour's
//! degree counts by the weight of the row, over the node's strength (Barrat
//! et al.'s `k_nn,i^w`); the neighbours' degrees stay unweighted. A node with
//! no row (or a strength of 0) scores 0. The undirected form runs over the
//! symmetric view in `Out`.
//!
//! **One summation order.** Each node's sum runs over its adjacency in slot
//! order and is its own, so the scores are the same bits on any thread
//! count. The maxima, sums and the change are folded serially, in node
//! order.

use crate::parallel::*;
use crate::topology::{Direction, EdgeMask, Topology};

/// The result of a HITS run.
#[derive(Debug, Clone, PartialEq)]
pub struct Hits {
    /// Hub scores, dense order, summing to 1 (all 0 with no edge).
    pub hubs: Vec<f64>,
    /// Authority scores, dense order, summing to 1 (all 0 with no edge).
    pub authorities: Vec<f64>,
    /// Rounds run.
    pub iterations: u32,
    /// Whether the last round's L1 change was under `tol`.
    pub converged: bool,
}

/// HITS over the kept rows of `topo`, each weighing `weights[e]` (1
/// unweighted). See the module docs.
pub fn hits(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    max_iter: u32,
    tol: f64,
) -> Hits {
    let n = topo.n_nodes();
    if n == 0 {
        return Hits {
            hubs: Vec::new(),
            authorities: Vec::new(),
            iterations: 0,
            converged: true,
        };
    }
    topo.out().edge_ids.get();
    topo.incoming().edge_ids.get();
    let weight = |e: u32| weights.map_or(1.0, |w| w[e as usize]);
    let kept = |e: u32| mask.is_none_or(|m| m.keep(e));
    let mut h = vec![1.0 / n as f64; n];
    let mut a = vec![0.0f64; n];
    let mut next = vec![0.0f64; n];
    let mut run = Hits {
        hubs: Vec::new(),
        authorities: Vec::new(),
        iterations: max_iter,
        converged: false,
    };
    for it in 1..=max_iter {
        a.par_iter_mut().enumerate().for_each(|(v, s)| {
            let mut sum = 0.0;
            topo.incoming().for_each_neighbor_row(v as u32, |u, e| {
                if kept(e) {
                    sum += h[u as usize] * weight(e);
                }
            });
            *s = sum;
        });
        next.par_iter_mut().enumerate().for_each(|(u, s)| {
            let mut sum = 0.0;
            topo.out().for_each_neighbor_row(u as u32, |v, e| {
                if kept(e) {
                    sum += a[v as usize] * weight(e);
                }
            });
            *s = sum;
        });
        let max = next.iter().copied().fold(0.0f64, f64::max);
        if max > 0.0 {
            next.iter_mut().for_each(|x| *x /= max);
        }
        let change: f64 = next.iter().zip(&h).map(|(p, q)| (p - q).abs()).sum();
        std::mem::swap(&mut h, &mut next);
        if change < tol {
            run.iterations = it;
            run.converged = true;
            break;
        }
    }
    scale_to_sum_one(&mut h);
    scale_to_sum_one(&mut a);
    run.hubs = h;
    run.authorities = a;
    run
}

/// Scales `x` to sum to 1; a vector of zeros stays zeros.
fn scale_to_sum_one(x: &mut [f64]) {
    let sum: f64 = x.iter().sum();
    if sum > 0.0 {
        x.iter_mut().for_each(|v| *v /= sum);
    }
}

/// The average degree of each node's neighbours over its kept rows in `dir`,
/// each row's neighbour weighted by `weights[e]` when given (see the module
/// docs). `Both` reads out- and in-rows together, as [`super::degree`] does;
/// for the undirected view pass the symmetric topology and `Out`.
pub fn avg_neighbor_degree(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    dir: Direction,
) -> Vec<f64> {
    let degree = super::degree(topo, mask, dir);
    if dir != Direction::Out {
        topo.incoming().edge_ids.get();
    }
    if dir != Direction::In {
        topo.out().edge_ids.get();
    }
    let mut out = vec![0.0f64; topo.n_nodes()];
    out.par_iter_mut().enumerate().for_each(|(u, s)| {
        let (mut total, mut over) = (0.0f64, 0.0f64);
        match weights {
            Some(w) => topo.for_each_weighted_neighbor(u as u32, w, dir, mask, |v, x| {
                total += x * f64::from(degree[v as usize]);
                over += x;
            }),
            None => topo.for_each_neighbor(u as u32, dir, mask, |v| {
                total += f64::from(degree[v as usize]);
                over += 1.0;
            }),
        }
        *s = if over > 0.0 { total / over } else { 0.0 };
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: &[f64], b: &[f64], eps: f64) {
        assert_eq!(a.len(), b.len());
        for (i, (x, y)) in a.iter().zip(b).enumerate() {
            assert!((x - y).abs() < eps, "node {i}: {x} vs {y}");
        }
    }

    #[test]
    fn hits_on_a_small_digraph_matches_networkx() {
        // G = nx.DiGraph([(0,1),(0,2),(1,2),(2,0),(3,2)])
        // nx.hits(G, tol=1e-14):
        let t = Topology::build(4, vec![0, 0, 1, 2, 3], vec![1, 2, 2, 0, 2]);
        let r = hits(&t, None, None, 1000, 1e-14);
        assert!(r.converged);
        // (2 and 3's 1e-15 there are NetworkX's rounding: exactly 0.)
        close(
            &r.hubs,
            &[
                0.4142135623730945,
                0.29289321881345204,
                0.0,
                0.29289321881345204,
            ],
            1e-12,
        );
        close(
            &r.authorities,
            &[0.0, 0.2928932188134515, 0.7071067811865451, 0.0],
            1e-12,
        );
    }

    #[test]
    fn hits_with_no_edge_is_zeros() {
        let t = Topology::build(3, vec![], vec![]);
        let r = hits(&t, None, None, 100, 1e-8);
        assert_eq!(r.hubs, vec![0.0; 3]);
        assert_eq!(r.authorities, vec![0.0; 3]);
    }

    #[test]
    fn a_masked_row_is_not_read() {
        let t = Topology::build(3, vec![0, 1], vec![1, 2]);
        let keep_first = EdgeMask::from_bools(&[true, false]);
        let r = hits(&t, None, Some(&keep_first), 100, 1e-12);
        close(&r.hubs, &[1.0, 0.0, 0.0], 1e-12);
        close(&r.authorities, &[0.0, 1.0, 0.0], 1e-12);
    }

    #[test]
    fn neighbour_degree_by_direction_and_weight() {
        // 0->1, 0->2, 1->2, 2->0 ; out-degrees 2, 1, 1 ; in-degrees 1, 1, 2
        let t = Topology::build(3, vec![0, 0, 1, 2], vec![1, 2, 2, 0]);
        // out: node 0 reaches 1 (out 1) and 2 (out 1): 1.0; 1 -> 2: 1.0; 2 -> 0: 2.0
        close(
            &avg_neighbor_degree(&t, None, None, Direction::Out),
            &[1.0, 1.0, 2.0],
            1e-15,
        );
        // in: 0 <- 2 (in 2): 2; 1 <- 0 (in 1): 1; 2 <- 0, 1 (in 1, 1): 1
        close(
            &avg_neighbor_degree(&t, None, None, Direction::In),
            &[2.0, 1.0, 1.0],
            1e-15,
        );
        // Weighted out: node 0's rows weigh 3 (to 1) and 1 (to 2).
        let w = [3.0, 1.0, 1.0, 1.0];
        close(
            &avg_neighbor_degree(&t, Some(&w), None, Direction::Out),
            &[1.0, 1.0, 2.0],
            1e-15,
        );
        let t2 = Topology::build(3, vec![0, 0, 1], vec![1, 2, 2]);
        // out-degrees 2, 1, 0: node 0 -> 1 (1) weight 3, -> 2 (0) weight 1: 3/4.
        close(
            &avg_neighbor_degree(&t2, Some(&[3.0, 1.0, 1.0]), None, Direction::Out),
            &[0.75, 0.0, 0.0],
            1e-15,
        );
    }
}
