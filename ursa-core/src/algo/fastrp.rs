//! FastRP node embeddings (URSA-196): Chen, Sultan, Tian, Chen and Skiena,
//! "Fast and Accurate Network Embeddings via Very Sparse Random Projection"
//! (CIKM 2019), in the variant Neo4j GDS documents as `gds.fastRP`.
//!
//! With `n` nodes and `d` dimensions:
//!
//! 1. `R` (`n x d`) is random and very sparse: each entry is `sqrt(3)` or
//!    `-sqrt(3)` with probability 1/6 each, else 0 (GDS's sparsity; the paper
//!    allows `sqrt(n)`). Node `v`'s row is scaled by
//!    `degree(v)^normalization_strength`, its number of edges in the direction
//!    read, as GDS scales it (the paper has `(degree / 2m)^beta`, a constant
//!    factor away, which step 3 divides out).
//! 2. `N_1 = A R` and `N_k = A N_{k-1}`, `A` the adjacency with each row
//!    divided by its sum: a node's row becomes the (weighted) mean of its
//!    neighbours'. It is these unscaled rows that propagate.
//! 3. The embedding is the sum over `k` of `iteration_weights[k - 1]` times
//!    `N_k` with each row divided by its L2 norm (a row of zeros stays so).
//!    As in GDS, a list of `L` weights is `L` iterations, and `R` itself is
//!    not part of the sum.
//!
//! One difference from GDS: it divides a weighted sum by the number of edges,
//! this by the sum of their weights, the paper's random-walk matrix.
//! Unweighted they agree, up to the random stream.
//!
//! **Determinism.** Node `v`'s row of `R` comes from a stream keyed by the
//! seed and `v`'s original number, and its neighbours are summed in the order
//! of theirs ([`Rows`]). So an embedding is the same to the bit on any number
//! of threads and in any layout of the topology (relabelled, compressed).
//!
//! **Memory.** Two `n x d` buffers of `f32`, the rows read and the rows
//! written, while at most two of the weights are not 0 (as by default); a
//! third holds the running sum otherwise.

use std::borrow::Cow;

use super::rng::{SplitMix64, DEFAULT_SEED};
use crate::blocks::{for_each_task, Blocks};
use crate::parallel::*;
use crate::prefetch::prefetch;
use crate::topology::{EdgeMask, Topology};

/// [`fastrp`]'s parameters.
#[derive(Debug, Clone, Copy)]
pub struct FastRpParams<'a> {
    /// The length of each embedding, at least 1.
    pub dimensions: usize,
    /// The weight of each iteration's vectors in the sum: one iteration each.
    pub iteration_weights: &'a [f64],
    /// The power of its degree a node's random vector is scaled by.
    pub normalization_strength: f64,
    pub seed: Option<u64>,
}

/// The embedding of every node of `topo` over its out-edges `mask` keeps, laid
/// end to end in node order: node `v`'s is `[v * d..(v + 1) * d]`. Parallel
/// edges each count. `weights[e]`, not negative, is edge row `e`'s share in
/// the mean. A node without an out-edge, or with none of a weight above 0, gets
/// zeros. For the undirected view pass the symmetric topology.
pub fn fastrp(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    params: FastRpParams<'_>,
) -> Vec<f32> {
    let (n, d) = (topo.n_nodes(), params.dimensions);
    assert!(d > 0, "an embedding has at least one dimension");
    // Iterations after the last with a weight change nothing.
    let last = params.iteration_weights.iter().rposition(|&w| w != 0.0);
    let Some(last) = last.filter(|_| n > 0) else {
        return vec![0.0; n * d];
    };
    let weight = |k: usize| params.iteration_weights[k] as f32;
    let rows = Rows::new(topo, weights, mask);
    // Blocks of nodes of about equal degree: after the in-degree relabel the
    // heavy nodes are together, and an even split by count left most of the
    // edges to a few threads (URSA-249).
    let blocks = Blocks::of_offsets(&rows.offsets);
    let mut from = random_rows(topo, &rows, params);
    let mut to = vec![0.0f32; n * d];
    // The sum of the iterations before the last but one, if any has a weight.
    let mut sum: Option<Vec<f32>> = None;
    for k in 0..last {
        // `from` holds iteration `k - 1` (from 0; `R` before the first).
        if k > 0 && weight(k - 1) != 0.0 {
            let sum = sum.get_or_insert_with(|| vec![0.0; n * d]);
            sum.par_chunks_mut(d)
                .zip(from.par_chunks(d))
                .for_each(|(s, row)| add_unit(s, row, weight(k - 1)));
        }
        blocks.for_each_rows_mut(&mut to, d, |nodes, out| {
            for (v, out) in nodes.zip(out.chunks_mut(d)) {
                rows.mean(v, &from, out);
            }
        });
        std::mem::swap(&mut from, &mut to);
    }
    // The last iteration's rows are not kept: each is added to the sum where
    // it is made, with the iteration before it, still in `from`.
    let before = match last {
        0 => 0.0,
        k => weight(k - 1),
    };
    blocks.for_each_rows_mut(&mut to, d, |nodes, out| {
        let mut mean = vec![0.0f32; d];
        for (v, out) in nodes.zip(out.chunks_mut(d)) {
            rows.mean(v, &from, &mut mean);
            match &sum {
                Some(sum) => out.copy_from_slice(&sum[v * d..(v + 1) * d]),
                None => out.fill(0.0),
            }
            if before != 0.0 {
                add_unit(out, &from[v * d..(v + 1) * d], before);
            }
            add_unit(out, &mean, weight(last));
        }
    });
    to
}

/// The projection matrix `R`, row per node.
///
/// A power of a degree can leave `f32`'s range, and a factor common to every
/// row changes nothing, so the powers are centred: the lowest and the highest
/// degree's are each other's inverse.
fn random_rows(topo: &Topology, rows: &Rows, params: FastRpParams<'_>) -> Vec<f32> {
    let (n, d) = (topo.n_nodes(), params.dimensions);
    let seed = params.seed.unwrap_or(DEFAULT_SEED);
    let strength = params.normalization_strength;
    let log_degree = |v: usize| (rows.degree(v).max(1) as f64).ln();
    let (low, high) = (0..n)
        .map(log_degree)
        .fold((f64::INFINITY, 0.0f64), |(l, h), x| (l.min(x), h.max(x)));
    let middle = (low + high) / 2.0;
    let mut out = vec![0.0f32; n * d];
    out.par_chunks_mut(d).enumerate().for_each(|(v, row)| {
        let scale = (strength * (log_degree(v) - middle)).exp();
        let entry = (3f64.sqrt() * scale) as f32;
        let mut rng = SplitMix64::keyed(seed, u64::from(topo.original_id(v as u32)));
        for x in row {
            *x = match rng.next_u64() % 6 {
                0 => entry,
                1 => -entry,
                _ => 0.0,
            };
        }
    });
    out
}

/// Each node's neighbours, in the order of their original numbers, so that a
/// sum over them does not depend on the topology's layout; and, with weights,
/// each edge's as a share of its row's largest. A copy, unless the topology has
/// them so, as the undirected view of nodes not relabelled does.
struct Rows<'a> {
    offsets: Cow<'a, [u64]>,
    neighbors: Cow<'a, [u32]>,
    /// With weights: one per neighbour, and each row's sum.
    shares: Option<(Vec<f32>, Vec<f32>)>,
}

impl<'a> Rows<'a> {
    fn new(topo: &'a Topology, weights: Option<&[f64]>, mask: Option<&EdgeMask>) -> Rows<'a> {
        let (n, out) = (topo.n_nodes(), topo.out());
        let as_stored = weights.is_none() && mask.is_none();
        if as_stored && topo.original_ids().is_none() && out.packed.is_none() {
            let row = |v: usize| &out.targets[out.offsets[v] as usize..out.offsets[v + 1] as usize];
            if (0..n).into_par_iter().all(|v| row(v).is_sorted()) {
                return Rows {
                    offsets: Cow::Borrowed(&out.offsets),
                    neighbors: Cow::Borrowed(&out.targets),
                    shares: None,
                };
            }
        }
        // Built before the parallel loop, not lazily inside it.
        if weights.is_some() || mask.is_some() {
            out.edge_ids.get();
        }
        // One node's neighbours and weights, in order.
        let read = |v: usize, row: &mut Vec<(u32, u32, f64)>| {
            row.clear();
            let v = v as u32;
            if weights.is_none() && mask.is_none() {
                out.for_each_neighbor(v, |u| row.push((topo.original_id(u), u, 1.0)));
            } else {
                out.for_each_neighbor_row(v, |u, e| {
                    if mask.is_none_or(|m| m.keep(e)) {
                        let w = weights.map_or(1.0, |w| w[e as usize]);
                        row.push((topo.original_id(u), u, w));
                    }
                });
            }
            row.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.2.total_cmp(&b.2)));
        };
        type Part = (Vec<usize>, Vec<u32>, Vec<f32>, Vec<f32>);
        let parts: Vec<Part> = Blocks::of_offsets(&out.offsets).map(|nodes| {
            let row = &mut Vec::new();
            let (mut lens, mut near) = (Vec::with_capacity(nodes.len()), Vec::new());
            let (mut shares, mut sums) = (Vec::new(), Vec::new());
            for v in nodes {
                read(v, row);
                lens.push(row.len());
                near.extend(row.iter().map(|r| r.1));
                if weights.is_some() {
                    let most = row.iter().map(|r| r.2).fold(0.0, f64::max);
                    let share = |w: f64| if most > 0.0 { w / most } else { 0.0 };
                    shares.extend(row.iter().map(|r| share(r.2) as f32));
                    sums.push(row.iter().map(|r| share(r.2)).sum::<f64>() as f32);
                }
            }
            (lens, near, shares, sums)
        });
        let mut offsets = Vec::with_capacity(n + 1);
        offsets.push(0);
        let mut end = 0;
        for len in parts.iter().flat_map(|p| &p.0) {
            end += *len as u64;
            offsets.push(end);
        }
        // The parts end to end, each copied and dropped by one task.
        let mut neighbors = vec![0u32; end as usize];
        let mut shares = vec![0.0f32; if weights.is_some() { end as usize } else { 0 }];
        let mut sums = Vec::new();
        let mut tasks = Vec::with_capacity(parts.len());
        let (mut to_near, mut to_shares) = (&mut neighbors[..], &mut shares[..]);
        for (_, near, share, sum) in parts {
            let (a, rest) = to_near.split_at_mut(near.len());
            let (b, rest_shares) = to_shares.split_at_mut(share.len());
            (to_near, to_shares) = (rest, rest_shares);
            sums.extend(sum);
            tasks.push((a, near, b, share));
        }
        for_each_task(tasks, |(a, near, b, share)| {
            a.copy_from_slice(&near);
            b.copy_from_slice(&share);
        });
        Rows {
            offsets: Cow::Owned(offsets),
            neighbors: Cow::Owned(neighbors),
            shares: weights.map(|_| (shares, sums)),
        }
    }

    /// How many edges node `v` has.
    fn degree(&self, v: usize) -> usize {
        (self.offsets[v + 1] - self.offsets[v]) as usize
    }

    /// The mean of the rows `from` of `v`'s neighbours, into `out`.
    fn mean(&self, v: usize, from: &[f32], out: &mut [f32]) {
        /// How many neighbours ahead a row is fetched into cache.
        const AHEAD: usize = 4;
        /// The floats in a cache line.
        const LINE: usize = 16;
        let d = out.len();
        let span = self.offsets[v] as usize..self.offsets[v + 1] as usize;
        let near = &self.neighbors[span.clone()];
        let row = |i: usize| {
            if let Some(&u) = near.get(i + AHEAD) {
                let start = u as usize * d;
                (start..start + d)
                    .step_by(LINE)
                    .for_each(|at| prefetch(from, at));
            }
            &from[near[i] as usize * d..][..d]
        };
        out.fill(0.0);
        let total = match &self.shares {
            None => {
                for i in 0..near.len() {
                    out.iter_mut().zip(row(i)).for_each(|(o, x)| *o += x);
                }
                near.len() as f32
            }
            Some((shares, sums)) => {
                for (i, &s) in shares[span].iter().enumerate() {
                    out.iter_mut().zip(row(i)).for_each(|(o, x)| *o += s * x);
                }
                sums[v]
            }
        };
        if total > 0.0 {
            let scale = 1.0 / total;
            out.iter_mut().for_each(|o| *o *= scale);
        }
    }
}

/// Adds `weight` times `row` over its L2 norm to `sum`; nothing for a row of
/// zeros.
fn add_unit(sum: &mut [f32], row: &[f32], weight: f32) {
    // In `f64`, where the square of no `f32` is 0 or infinite. Four sums side
    // by side, which a compiler can vectorize.
    let mut lanes = [0.0f64; 4];
    let (fours, rest) = row.as_chunks::<4>();
    for four in fours {
        for (l, &x) in lanes.iter_mut().zip(four) {
            *l += f64::from(x) * f64::from(x);
        }
    }
    let rest: f64 = rest.iter().map(|&x| f64::from(x) * f64::from(x)).sum();
    let norm = (lanes.iter().sum::<f64>() + rest).sqrt();
    if norm > 0.0 {
        // The factor in `f64`: 1 / the norm of a tiny row can pass `f32`'s range.
        let factor = f64::from(weight) / norm;
        for (s, &x) in sum.iter_mut().zip(row) {
            *s += (f64::from(x) * factor) as f32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const D: usize = 24;

    fn params(iteration_weights: &[f64]) -> FastRpParams<'_> {
        FastRpParams {
            dimensions: D,
            iteration_weights,
            normalization_strength: 0.0,
            seed: Some(7),
        }
    }

    /// 60 nodes, the last with no edge, and 300 seeded rows among the others,
    /// parallel edges and self-loops among them; and their weights.
    fn graph() -> (Vec<u32>, Vec<u32>, Vec<f64>) {
        let mut rng = SplitMix64::keyed(1, 1);
        let mut draw = |n: u64| (rng.next_u64() % n) as u32;
        let src = (0..300).map(|_| draw(59)).collect();
        let dst = (0..300).map(|_| draw(59)).collect();
        let weights = (0..300).map(|_| f64::from(draw(5))).collect();
        (src, dst, weights)
    }

    /// The definition, in `f64`, from the kernel's own `R`: dense matrices,
    /// every iteration kept.
    fn by_definition(
        topo: &Topology,
        rows: &[(u32, u32, f64)],
        p: FastRpParams<'_>,
        weights: Option<&[f64]>,
    ) -> Vec<f64> {
        let n = topo.n_nodes();
        let random = random_rows(topo, &Rows::new(topo, weights, None), p);
        let mut now: Vec<f64> = random.iter().map(|&x| f64::from(x)).collect();
        let mut sum = vec![0.0; n * D];
        for &iteration in p.iteration_weights {
            let (mut next, mut total) = (vec![0.0; n * D], vec![0.0; n]);
            for &(u, v, w) in rows {
                total[u as usize] += w;
                for i in 0..D {
                    next[u as usize * D + i] += w * now[v as usize * D + i];
                }
            }
            for v in 0..n {
                let row = &mut next[v * D..][..D];
                if total[v] > 0.0 {
                    row.iter_mut().for_each(|x| *x /= total[v]);
                }
                let norm = row.iter().map(|x| x * x).sum::<f64>().sqrt();
                if norm > 0.0 {
                    for (s, x) in sum[v * D..].iter_mut().zip(row) {
                        *s += iteration * *x / norm;
                    }
                }
            }
            now = next;
        }
        sum
    }

    #[test]
    fn the_kernel_is_the_definition() {
        let (src, dst, w) = graph();
        let topo = Topology::build(60, src.clone(), dst.clone());
        // One, two and three buffers; zeros first, between and last.
        for iterations in [
            &[1.0][..],
            &[0.0, 1.0, 1.0],
            &[1.0, 0.5, 0.0, 2.0],
            &[0.3, 0.0, -1.0, 0.0],
            &[0.0, 0.0],
        ] {
            for weights in [None, Some(&w[..])] {
                for strength in [0.0, -0.7, 5.0] {
                    let mut p = params(iterations);
                    p.normalization_strength = strength;
                    let rows: Vec<(u32, u32, f64)> = (0..src.len())
                        .map(|e| (src[e], dst[e], weights.map_or(1.0, |w| w[e])))
                        .collect();
                    let expected = by_definition(&topo, &rows, p, weights);
                    let got = fastrp(&topo, weights, None, p);
                    for (i, (g, e)) in got.iter().zip(&expected).enumerate() {
                        assert!(
                            (f64::from(*g) - e).abs() < 1e-5,
                            "{iterations:?} strength {strength} at {i}: {g} vs {e}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn the_random_matrix_is_sparse_and_scaled_by_degree() {
        // Node 0 has 4 out-edges, 1 one.
        let topo = Topology::build(2000, vec![0, 0, 0, 0, 1], vec![1, 2, 3, 4, 0]);
        let rows = Rows::new(&topo, None, None);
        let mut p = params(&[1.0]);
        let r = random_rows(&topo, &rows, p);
        let count = |f: fn(f32) -> bool| r.iter().filter(|x| f(**x)).count() as f64;
        let entry = 3f32.sqrt();
        assert!(r.iter().all(|&x| x == 0.0 || x.abs() == entry));
        let n = r.len() as f64;
        assert!((count(|x| x > 0.0) / n - 1.0 / 6.0).abs() < 0.01);
        assert!((count(|x| x < 0.0) / n - 1.0 / 6.0).abs() < 0.01);
        p.normalization_strength = 0.5;
        let r = random_rows(&topo, &rows, p);
        let size = |v: usize| r[v * D..][..D].iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!((size(0) / size(1) - 2.0).abs() < 1e-5);
    }

    /// A relabelled topology, a compressed one, and rows in another order give
    /// the same bits.
    #[test]
    fn the_layout_does_not_change_a_bit() {
        let (src, dst, w) = graph();
        let p = params(&[1.0, 0.5, 2.0]);
        let plain = Topology::build(60, src.clone(), dst.clone());
        let expected = fastrp(&plain, Some(&w), None, p);
        let compressed = Topology::build(60, src.clone(), dst.clone()).compressed(None);
        assert_eq!(fastrp(&compressed, Some(&w), None, p), expected);
        let order = (0..60).map(|v| (v * 7 + 3) % 60).collect();
        let relabelled = Topology::build_relabelled(60, src.clone(), dst.clone(), order);
        let got = fastrp(&relabelled, Some(&w), None, p);
        for v in 0..60u32 {
            let o = relabelled.original_id(v) as usize;
            assert_eq!(got[v as usize * D..][..D], expected[o * D..][..D]);
        }
        let back = |x: &[u32]| x.iter().rev().copied().collect::<Vec<_>>();
        let reversed = Topology::build(60, back(&src), back(&dst));
        let w: Vec<f64> = w.into_iter().rev().collect();
        assert_eq!(fastrp(&reversed, Some(&w), None, p), expected);
    }

    #[cfg(feature = "rayon")]
    #[test]
    fn the_thread_count_does_not_change_a_bit() {
        let (src, dst, w) = graph();
        let topo = Topology::build(60, src, dst);
        let on = |threads: usize| {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(threads);
            pool.build()
                .unwrap()
                .install(|| fastrp(&topo, Some(&w), None, params(&[1.0, 0.5, 2.0])))
        };
        assert_eq!(on(1), on(4));
    }

    #[test]
    fn a_masked_edge_is_not_there() {
        let (src, dst, w) = graph();
        let topo = Topology::build(60, src.clone(), dst.clone());
        let keep: Vec<bool> = (0..300).map(|e| e % 3 != 0).collect();
        let kept = |x: &[u32]| {
            let kept = x.iter().zip(&keep).filter(|(_, k)| **k);
            kept.map(|(x, _)| *x).collect::<Vec<u32>>()
        };
        let without = Topology::build(60, kept(&src), kept(&dst));
        let p = params(&[0.0, 1.0, 1.0]);
        let mask = EdgeMask::from_bools(&keep);
        assert_eq!(
            fastrp(&topo, None, Some(&mask), p),
            fastrp(&without, None, None, p)
        );
        // Weights of 1 are no weights; and only their proportions count.
        let ones = vec![1.0; 300];
        assert_eq!(
            fastrp(&topo, Some(&ones), None, p),
            fastrp(&topo, None, None, p)
        );
        let huge: Vec<f64> = w.iter().map(|x| x * 2f64.powi(900)).collect();
        assert_eq!(
            fastrp(&topo, Some(&huge), None, p),
            fastrp(&topo, Some(&w), None, p)
        );
    }

    /// Neighbours that are in order already are read where they are, to the
    /// same embedding as a copy of them.
    #[test]
    fn rows_in_order_are_not_copied() {
        let (src, dst, _) = graph();
        let topo = Topology::build(60, src, dst);
        let both = topo.symmetric();
        let borrowed = |t: &Topology| {
            let rows = Rows::new(t, None, None);
            matches!(rows.neighbors, Cow::Borrowed(_))
        };
        assert!(borrowed(both));
        assert!(!borrowed(&topo));
        let ones = vec![1.0; both.n_edges()];
        let p = params(&[0.5, 1.0, 1.0]);
        assert_eq!(
            fastrp(both, None, None, p),
            fastrp(both, Some(&ones), None, p)
        );
    }

    #[test]
    fn empty_graphs() {
        let none = Topology::build(0, vec![], vec![]);
        assert!(fastrp(&none, None, None, params(&[1.0])).is_empty());
        let isolated = Topology::build(3, vec![], vec![]);
        assert_eq!(
            fastrp(&isolated, None, None, params(&[1.0, 1.0])),
            vec![0.0; 3 * D]
        );
    }
}
