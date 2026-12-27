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
//! count. The nodes are shared among the threads by degree, not by count: the
//! in-degree relabel puts the heavy nodes together, and an even split by count
//! left most of the edges to one thread (URSA-249, see [`Blocks`]). The
//! largest hub score is a maximum, which does not depend on the order it is
//! taken in. The sums of the final scaling are folded in node order, and so,
//! as far as anything can tell, is each round's change (see [`change_below`]).
//!
//! **The in-adjacency** is the cached one or a transpose for the call
//! ([`Topology::incoming_for_call`]), and no edge ids are read unless a
//! weight or a mask needs them. Its segments must be in row order for the sums
//! to be the same bits; where ascending sources are in row order already (rows
//! grouped by source, or a compressed graph) the transpose of the targets
//! alone is that, and takes half the memory.

use super::pagerank::l1_delta;
use crate::blocks::Blocks;
use crate::parallel::*;
use crate::topology::{Adjacency, Direction, EdgeMask, Topology};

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
    let out = topo.out();
    let by_row = weights.is_some() || mask.is_some();
    let inc = match by_row {
        false if out.edge_ids.is_identity() || out.is_packed() => topo.in_neighbors_for_call(),
        _ => topo.incoming_for_call(),
    };
    if by_row {
        // Built here, not on first read inside a parallel loop.
        out.edge_ids.get();
        inc.edge_ids.get();
    }
    let (in_blocks, out_blocks) = (
        Blocks::of_offsets(&inc.offsets),
        Blocks::of_offsets(&out.offsets),
    );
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
        gather(&in_blocks, &inc, weights, mask, &h, &mut a);
        gather(&out_blocks, out, weights, mask, &a, &mut next);
        let max = next
            .par_chunks(CHUNK)
            .map(|c| c.iter().copied().fold(0.0f64, f64::max))
            .collect::<Vec<f64>>()
            .into_iter()
            .fold(0.0f64, f64::max);
        if max > 0.0 {
            divide(&mut next, max);
        }
        let stop = change_below(&next, &h, tol);
        std::mem::swap(&mut h, &mut next);
        if stop {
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

/// The nodes one task of a pass over a vector takes.
const CHUNK: usize = 1 << 13;

/// `into[v] = Σ of[u] * weight` over `v`'s kept rows in `adj`, in slot order,
/// for every node, `blocks` being `adj`'s.
fn gather(
    blocks: &Blocks,
    adj: &Adjacency,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    of: &[f64],
    into: &mut [f64],
) {
    // One loop per way to read a node's rows: unweighted and unmasked, no
    // edge id is.
    macro_rules! sums {
        ($sum:ident, $v:ident, $rows:expr) => {
            blocks.for_each_mut(into, |nodes, slots| {
                for ($v, slot) in nodes.zip(slots) {
                    let mut $sum = 0.0;
                    $rows;
                    *slot = $sum;
                }
            })
        };
    }
    match (weights, mask) {
        (None, None) => sums!(sum, v, {
            adj.for_each_neighbor(v as u32, |u| sum += of[u as usize])
        }),
        (Some(w), None) => sums!(sum, v, {
            adj.for_each_neighbor_row(v as u32, |u, e| sum += of[u as usize] * w[e as usize])
        }),
        (w, Some(m)) => sums!(sum, v, {
            adj.for_each_neighbor_row(v as u32, |u, e| {
                if m.keep(e) {
                    sum += of[u as usize] * w.map_or(1.0, |w| w[e as usize]);
                }
            })
        }),
    }
}

/// Whether the L1 change from `h` to `next`, its terms added in node order,
/// is under `tol`.
///
/// Added in chunks in parallel, the change differs from that by rounding
/// alone. Either sum of `n` terms that are not negative is within
/// `n * EPSILON` of the true one, relatively, so only a change that close to
/// `tol` is added again in node order.
fn change_below(next: &[f64], h: &[f64], tol: f64) -> bool {
    let change = l1_delta(next, h);
    let rounding = 4.0 * next.len() as f64 * f64::EPSILON * change;
    if (change - tol).abs() > rounding {
        return change < tol;
    }
    let change: f64 = next.iter().zip(h).map(|(p, q)| (p - q).abs()).sum();
    change < tol
}

/// Divides every value of `x` by `by`.
fn divide(x: &mut [f64], by: f64) {
    x.par_chunks_mut(CHUNK)
        .for_each(|c| c.iter_mut().for_each(|v| *v /= by));
}

/// Scales `x` to sum to 1; a vector of zeros stays zeros.
fn scale_to_sum_one(x: &mut [f64]) {
    let sum: f64 = x.iter().sum();
    if sum > 0.0 {
        divide(x, sum);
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
    let out = (dir != Direction::In).then(|| topo.out());
    let inc = (dir != Direction::Out).then(|| topo.incoming());
    if weights.is_some() || mask.is_some() {
        // Built here, not on first read inside the parallel loop.
        for adj in [out, inc].into_iter().flatten() {
            adj.edge_ids.get();
        }
    }
    let blocks = Blocks::new(topo.n_nodes(), |u| {
        [out, inc].into_iter().flatten().map(|a| a.offsets[u]).sum()
    });
    let mut scores = vec![0.0f64; topo.n_nodes()];
    blocks.for_each_mut(&mut scores, |nodes, slots| {
        for (u, s) in nodes.zip(slots) {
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
        }
    });
    scores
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

    /// [`hits`] as it was before URSA-249, serially: the sums, the largest and
    /// the change each in one pass in order.
    fn in_order(
        topo: &Topology,
        weights: Option<&[f64]>,
        mask: Option<&EdgeMask>,
        max_iter: u32,
        tol: f64,
    ) -> Hits {
        let n = topo.n_nodes();
        let pass = |adj: &Adjacency, of: &[f64]| -> Vec<f64> {
            let sum = |v: usize| {
                let mut sum = 0.0;
                adj.for_each_neighbor_row(v as u32, |u, e| {
                    if mask.is_none_or(|m| m.keep(e)) {
                        sum += of[u as usize] * weights.map_or(1.0, |w| w[e as usize]);
                    }
                });
                sum
            };
            (0..n).map(sum).collect()
        };
        let (mut h, mut a) = (vec![1.0 / n as f64; n], vec![0.0; n]);
        let (mut iterations, mut converged) = (max_iter, false);
        for it in 1..=max_iter {
            a = pass(topo.incoming(), &h);
            let mut next = pass(topo.out(), &a);
            let max = next.iter().copied().fold(0.0f64, f64::max);
            if max > 0.0 {
                next.iter_mut().for_each(|x| *x /= max);
            }
            let change: f64 = next.iter().zip(&h).map(|(p, q)| (p - q).abs()).sum();
            h = next;
            if change < tol {
                (iterations, converged) = (it, true);
                break;
            }
        }
        for x in [&mut h, &mut a] {
            let sum: f64 = x.iter().sum();
            if sum > 0.0 {
                x.iter_mut().for_each(|v| *v /= sum);
            }
        }
        Hits {
            hubs: h,
            authorities: a,
            iterations,
            converged,
        }
    }

    #[test]
    fn hits_is_the_serial_run_bit_for_bit() {
        let mut state = 5u64;
        let mut next = |k: u64| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) % k
        };
        let (n, m) = (20_000u64, 100_000u64);
        // Low ids are drawn more often: hubs, together in an even split.
        let mut end = |_| (next(n) * next(n) / n) as u32;
        let src: Vec<u32> = (0..m).map(&mut end).collect();
        let dst: Vec<u32> = (0..m).map(&mut end).collect();
        let weights: Vec<f64> = (0..m).map(|_| next(1000) as f64 / 7.0).collect();
        let keep: Vec<bool> = (0..m).map(|_| next(5) > 0).collect();
        let mask = EdgeMask::from_bools(&keep);
        let sorted = {
            let mut rows: Vec<(u32, u32)> = src.iter().copied().zip(dst.clone()).collect();
            rows.sort_by_key(|r| r.0);
            let (src, dst) = rows.into_iter().unzip();
            move || Topology::build(n as usize, src, dst)
        };
        let by_degree = || {
            let order = crate::topology::NodeOrder::InDegree;
            Topology::build_ordered(n as usize, src.clone(), dst.clone(), order)
        };
        for topo in [sorted(), by_degree(), by_degree().compressed(None)] {
            assert!(topo.incoming_if_built().is_none());
            for w in [None, Some(&weights[..])] {
                for m in [None, Some(&mask)] {
                    for (max_iter, tol) in [(3, 1e-8), (100, 1e-8)] {
                        // Before the oracle builds the transpose, and after.
                        let cold = hits(&topo, w, m, max_iter, tol);
                        let want = in_order(&topo, w, m, max_iter, tol);
                        assert_eq!(cold, want);
                        assert_eq!(hits(&topo, w, m, max_iter, tol), want);
                    }
                }
            }
        }
    }

    #[test]
    fn a_change_next_to_the_tolerance_is_added_in_order() {
        let h = vec![0.0; 30_000];
        let next: Vec<f64> = (0..h.len()).map(|i| 1.0 / (i + 1) as f64).collect();
        let change: f64 = next.iter().sum();
        assert!(!change_below(&next, &h, change));
        assert!(change_below(&next, &h, change.next_up()));
        assert!(change_below(&next, &h, 2.0 * change));
        assert!(!change_below(&next, &h, change / 2.0));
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
