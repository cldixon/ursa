//! Spectral centralities and node strength: `eigenvector`, `katz` and
//! `strength`.
//!
//! **Strength** is the weighted degree: the total weight of a node's edge
//! rows in a direction, NetworkX's `G.degree(weight=...)`. Without a weight
//! every row weighs 1 and it is [`super::degree`] as a float.
//!
//! **Eigenvector and Katz** are power iterations over the in-edges: each
//! round, every node sums its in-neighbours' scores, each times the weight
//! of the row that joins them. That is NetworkX's convention for a directed
//! graph (the left eigenvector: a node is central when central nodes point
//! to it), so a caller who wants the other side runs the kernel over the
//! reversed graph, and the undirected form over the symmetric view, as
//! PageRank's directions do.
//!
//! - [`eigenvector`] iterates `x <- (A^T + I) x`, normalized to unit length
//!   (L2) after each round, from the uniform vector: NetworkX's
//!   `eigenvector_centrality`, whose `+ I` shift keeps a bipartite graph's
//!   iteration from oscillating and leaves the eigenvector unchanged.
//! - [`katz`] iterates `x <- alpha A^T x + 1` from zero, and normalizes the
//!   fixpoint to unit length: NetworkX's `katz_centrality` with `beta = 1`
//!   and `normalized=True`. It converges only when `alpha` is below
//!   `1 / lambda_max`, the largest eigenvalue's reciprocal.
//!
//! Both stop as [`super::pagerank`] does (URSA-132): once one round changes
//! the scores by less than `tol` in total (L1), not NetworkX's looser node
//! count × `tol`; NetworkX's stop is `tol => n * tol` here.
//!
//! **One summation order.** A node's sum runs over its in-adjacency in slot
//! order, and each node's sum is its own, so the scores are the same bits on
//! any thread count. The norms and the change are summed serially, in node
//! order.

use crate::parallel::*;
use crate::topology::{Direction, EdgeMask, Topology};

/// The result of a power iteration.
#[derive(Debug, Clone, PartialEq)]
pub struct PowerIteration {
    /// One score per node, dense order.
    pub scores: Vec<f64>,
    /// Rounds run.
    pub iterations: u32,
    /// Whether the last round's L1 change was under `tol`: `false` when the
    /// run stopped at `max_iter`, or diverged.
    pub converged: bool,
    /// Whether the run stopped early because the scores were growing
    /// without bound (`katz` with `alpha` at or above `1 / lambda_max`).
    pub diverged: bool,
}

/// [`katz`] stops as diverging once the change has grown this many rounds
/// in a row. From zero, a Katz round's change is `alpha^k` times the walks
/// of `k` steps, whose ratio tends to `alpha * lambda_max`: below 1 it
/// shrinks, above 1 it grows for good. Growth over this many rounds is not
/// a start-up wobble.
pub const RISING_ROUNDS: u32 = 20;

/// Per-node strength: the total weight of the node's kept edge rows in `dir`
/// (`Both`: out and in, a self-loop twice, as [`super::degree`] counts it).
/// `weights` is indexed by edge row; `None` weighs every row 1.
pub fn strength(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    dir: Direction,
) -> Vec<f64> {
    let Some(w) = weights else {
        return super::degree(topo, mask, dir)
            .into_iter()
            .map(f64::from)
            .collect();
    };
    // Build the adjacencies (and their edge ids) before the parallel loop.
    if dir != Direction::Out {
        topo.incoming().edge_ids.get();
    }
    if dir != Direction::In {
        topo.out().edge_ids.get();
    }
    let mut out = vec![0.0f64; topo.n_nodes()];
    out.par_iter_mut().enumerate().for_each(|(u, s)| {
        let mut total = 0.0;
        topo.for_each_weighted_neighbor(u as u32, w, dir, mask, |_, x| total += x);
        *s = total;
    });
    out
}

/// One round's sum over the in-edges of `v`: each in-neighbour's score times
/// the weight of its row (1 unweighted), in slot order.
#[inline]
fn pull(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    x: &[f64],
    v: u32,
) -> f64 {
    let mut sum = 0.0;
    topo.incoming().for_each_neighbor_row(v, |u, e| {
        if mask.is_none_or(|m| m.keep(e)) {
            sum += x[u as usize] * weights.map_or(1.0, |w| w[e as usize]);
        }
    });
    sum
}

fn l1_change(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(p, q)| (p - q).abs()).sum()
}

fn normalize_l2(x: &mut [f64]) {
    let norm = x.iter().map(|v| v * v).sum::<f64>().sqrt();
    // NetworkX divides by 1 when the vector is zero.
    let norm = if norm == 0.0 { 1.0 } else { norm };
    x.iter_mut().for_each(|v| *v /= norm);
}

/// Eigenvector centrality over the in-edges (see the module docs).
pub fn eigenvector(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    max_iter: u32,
    tol: f64,
) -> PowerIteration {
    let n = topo.n_nodes();
    if n == 0 {
        return PowerIteration {
            scores: Vec::new(),
            iterations: 0,
            converged: true,
            diverged: false,
        };
    }
    topo.incoming().edge_ids.get();
    let mut x = vec![1.0 / n as f64; n];
    let mut next = vec![0.0f64; n];
    for it in 1..=max_iter {
        next.par_iter_mut().enumerate().for_each(|(v, s)| {
            *s = x[v] + pull(topo, weights, mask, &x, v as u32);
        });
        normalize_l2(&mut next);
        let change = l1_change(&next, &x);
        std::mem::swap(&mut x, &mut next);
        if change < tol {
            return PowerIteration {
                scores: x,
                iterations: it,
                converged: true,
                diverged: false,
            };
        }
    }
    PowerIteration {
        scores: x,
        iterations: max_iter,
        converged: false,
        diverged: false,
    }
}

/// Katz centrality over the in-edges, `beta = 1`, normalized to unit length
/// (see the module docs).
pub fn katz(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    alpha: f64,
    max_iter: u32,
    tol: f64,
) -> PowerIteration {
    let n = topo.n_nodes();
    if n == 0 {
        return PowerIteration {
            scores: Vec::new(),
            iterations: 0,
            converged: true,
            diverged: false,
        };
    }
    topo.incoming().edge_ids.get();
    let mut x = vec![0.0f64; n];
    let mut next = vec![0.0f64; n];
    let mut run = PowerIteration {
        scores: Vec::new(),
        iterations: max_iter,
        converged: false,
        diverged: false,
    };
    let (mut last, mut rising) = (f64::INFINITY, 0u32);
    for it in 1..=max_iter {
        next.par_iter_mut().enumerate().for_each(|(v, s)| {
            *s = alpha * pull(topo, weights, mask, &x, v as u32) + 1.0;
        });
        let change = l1_change(&next, &x);
        std::mem::swap(&mut x, &mut next);
        if change < tol {
            run.iterations = it;
            run.converged = true;
            break;
        }
        rising = if change > last { rising + 1 } else { 0 };
        last = change;
        if rising >= RISING_ROUNDS || !change.is_finite() {
            run.iterations = it;
            run.diverged = true;
            break;
        }
    }
    normalize_l2(&mut x);
    run.scores = x;
    run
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
    fn strength_sums_row_weights() {
        // 0->1 (2), 0->2 (3), 1->2 (5), 2->2 (7, a self-loop)
        let t = Topology::build(3, vec![0, 0, 1, 2], vec![1, 2, 2, 2]);
        let w = [2.0, 3.0, 5.0, 7.0];
        assert_eq!(
            strength(&t, Some(&w), None, Direction::Out),
            vec![5.0, 5.0, 7.0]
        );
        assert_eq!(
            strength(&t, Some(&w), None, Direction::In),
            vec![0.0, 2.0, 15.0]
        );
        assert_eq!(
            strength(&t, Some(&w), None, Direction::Both),
            vec![5.0, 7.0, 22.0]
        );
        assert_eq!(
            strength(&t, None, None, Direction::Both),
            vec![2.0, 2.0, 4.0]
        );
        let mask = EdgeMask::from_bools(&[true, false, true, true]);
        assert_eq!(
            strength(&t, Some(&w), Some(&mask), Direction::Out),
            vec![2.0, 5.0, 7.0]
        );
    }

    /// The symmetric triangle with a pendant: 0-1, 1-2, 2-0, 2-3, both ways.
    fn kite() -> Topology {
        let pairs = [(0, 1), (1, 2), (2, 0), (2, 3)];
        let (mut s, mut d) = (vec![], vec![]);
        for (a, b) in pairs {
            s.extend([a, b]);
            d.extend([b, a]);
        }
        Topology::build(4, s, d)
    }

    #[test]
    fn eigenvector_matches_networkx() {
        // nx.eigenvector_centrality(G, tol=1e-14, max_iter=10_000) on the kite.
        let run = eigenvector(&kite(), None, None, 10_000, 1e-14);
        assert!(run.converged);
        close(
            &run.scores,
            &[
                0.5227207256439792,
                0.5227207256439792,
                0.6116284573553787,
                0.2818451988548737,
            ],
            1e-9,
        );
        let norm: f64 = run.scores.iter().map(|v| v * v).sum();
        assert!((norm - 1.0).abs() < 1e-12);
    }

    #[test]
    fn katz_matches_networkx() {
        // nx.katz_centrality(G, alpha=0.1, tol=1e-14, max_iter=10_000).
        let run = katz(&kite(), None, None, 0.1, 10_000, 1e-14);
        assert!(run.converged);
        close(
            &run.scores,
            &[
                0.5012338913239196,
                0.5012338913239196,
                0.5422439369776948,
                0.4511105021915277,
            ],
            1e-9,
        );
    }

    #[test]
    fn a_cap_too_low_says_so() {
        let run = eigenvector(&kite(), None, None, 2, 0.0);
        assert!(!run.converged);
        assert_eq!(run.iterations, 2);
        assert!(!run.diverged);
        // A divergent Katz (alpha above 1 / lambda_max) stops early.
        let run = katz(&kite(), None, None, 5.0, 1000, 1e-6);
        assert!(!run.converged);
        assert!(run.diverged);
        assert!(run.iterations <= RISING_ROUNDS + 1, "{}", run.iterations);
        // Just below 1 / lambda_max (about 0.39 on the kite) it converges.
        let run = katz(&kite(), None, None, 0.35, 100_000, 1e-9);
        assert!(run.converged && !run.diverged);
    }

    #[test]
    fn weights_scale_the_pull() {
        // Doubling every weight leaves the eigenvector unchanged.
        let t = kite();
        let w1 = vec![1.0; t.n_edges()];
        let w2 = vec![2.0; t.n_edges()];
        let a = eigenvector(&t, Some(&w1), None, 10_000, 1e-14).scores;
        let b = eigenvector(&t, None, None, 10_000, 1e-14).scores;
        close(&a, &b, 1e-12);
        // The + I shift is not doubled, but the fixpoint is the same.
        let c = eigenvector(&t, Some(&w2), None, 10_000, 1e-14).scores;
        close(&c, &b, 1e-9);
    }

    #[test]
    fn empty_graph() {
        let t = Topology::build(0, vec![], vec![]);
        assert!(eigenvector(&t, None, None, 10, 1e-6).scores.is_empty());
        assert!(katz(&t, None, None, 0.1, 10, 1e-6).scores.is_empty());
        assert!(strength(&t, None, None, Direction::Out).is_empty());
    }
}
