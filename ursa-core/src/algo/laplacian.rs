//! The spectrum of the graph Laplacian (URSA-201): `algebraic_connectivity`
//! and `fiedler`.
//!
//! `L = D - A` is the Laplacian of the undirected graph: `A` holds the total
//! weight of the rows between two nodes, either way (1 a row unweighted), and
//! `D` each node's sum of them. A self-loop cancels out. Its smallest
//! eigenvalue is 0, for the constant vector; the second-smallest is the
//! algebraic connectivity (Fiedler 1973), above 0 exactly when the graph is
//! connected, and its eigenvector is the Fiedler vector.
//!
//! **Solver.** LOBPCG (Knyazev 2001), over [`B`] vectors at once and with the
//! constant vector projected out. An iteration multiplies the residuals'
//! preconditioned directions by `L` once, a pass over the edges, and takes the
//! lowest [`B`] eigenvectors within the span of the vectors, those directions
//! and the last steps. It needs no matrix but the adjacency, and a fixed 6
//! blocks of vectors where Lanczos keeps one more for each step or restarts.
//! The extra vectors make the rate that of the gap to eigenvalue `B + 2`, not
//! to the third, which is often close.
//!
//! What it takes depends on the preconditioner. Dividing by the degree is
//! enough for a random graph or a social network, whose gap is wide: some 20
//! to 70 iterations at a million nodes. On a grid or a path the gap closes
//! with size (about 4,000 iterations on 1000 x 1000), so a sparse graph, or
//! one that after [`PATIENCE`] iterations looks to need many more, gets a
//! smoothed aggregation [`Multigrid`]: about 16 there. It works in `f32`, and
//! the directions it gives are kept so; the vectors and all that is measured
//! on them are `f64`.
//!
//! **Convergence.** `|L x - a x| <= tol * a` for the unit vector `x` and its
//! Rayleigh quotient `a`. Then an eigenvalue lies within `tol * a` of `a` (in
//! practice far nearer: the error goes with the square), and `x` is within
//! about `tol * a / gap` of its eigenvector. Where `a` is so small beside the
//! largest degree that doubles cannot get there, as near as they can.
//!
//! **Repeated eigenvalues.** On a square grid, a cycle or a star the lowest
//! eigenvalue belongs to a space of vectors. The value is what it is; the
//! vector is some unit vector of that space, fixed by the seed, and another
//! seed, or another version of this solver, may give another.
//!
//! **Determinism.** Node `v`'s start values come from a stream keyed by the
//! seed and `v`'s original number; a node's sum runs in slot order, and a sum
//! over the nodes by chunks of [`CHUNK`], added in order. So the result is the
//! same to the bit on any number of threads.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Arc;

use super::components::connected_components_weak;
use super::rng::{SplitMix64, DEFAULT_SEED};
use super::undirected::added_weights;
use crate::blocks::Blocks;
use crate::parallel::*;
use crate::topology::{EdgeMask, Topology, UndirectedCsr};

/// The solver's parameters.
#[derive(Debug, Clone, Copy)]
pub struct SpectralParams {
    /// The most iterations for one component.
    pub max_iter: u32,
    /// Converged once `|L x - a x| <= tol * a`, `x` of unit length.
    pub tol: f64,
    pub seed: Option<u64>,
}

/// The vectors solved for at once.
const B: usize = 4;
/// A row of the block of vectors: node `v`'s entry of each.
type Row = [f64; B];

/// The nodes one task sums: fixed, so a sum's order is the same on any
/// number of threads.
const CHUNK: usize = 1 << 11;

/// Up to this many nodes the problem is solved whole, by [`symmetric_eigen`].
const SMALL: usize = 32;

/// The Laplacian of a connected simple graph.
struct Laplacian {
    adj: Arc<UndirectedCsr>,
    /// One per slot, or `None` when every edge weighs 1.
    weights: Option<Vec<f64>>,
    /// Each node's weighted degree.
    degree: Vec<f64>,
}

impl Laplacian {
    fn new(adj: UndirectedCsr, weights: Option<Vec<f64>>) -> Laplacian {
        let n = adj.offsets.len() - 1;
        let span = |v: usize| adj.offsets[v] as usize..adj.offsets[v + 1] as usize;
        let mut degree = vec![0.0; n];
        degree
            .par_iter_mut()
            .enumerate()
            .for_each(|(v, d)| match &weights {
                Some(w) => *d = w[span(v)].iter().sum(),
                None => *d = span(v).len() as f64,
            });
        Laplacian {
            adj: Arc::new(adj),
            weights,
            degree,
        }
    }

    fn n(&self) -> usize {
        self.degree.len()
    }

    /// Node `v`'s slots.
    #[inline(always)]
    fn span(&self, v: usize) -> std::ops::Range<usize> {
        self.adj.offsets[v] as usize..self.adj.offsets[v + 1] as usize
    }

    /// Slot `k`'s weight.
    #[inline(always)]
    fn weight(&self, k: usize) -> f64 {
        self.weights.as_ref().map_or(1.0, |w| w[k])
    }

    /// Whether slot `k` of node `v` is at least a quarter of the heaviest at
    /// both its ends.
    fn strong(&self, heaviest: &Option<Vec<f64>>, v: usize, k: usize) -> bool {
        heaviest.as_ref().is_none_or(|most| {
            4.0 * self.weight(k) >= most[v].max(most[self.adj.targets[k] as usize])
        })
    }

    /// `y = L x`. Each node sums its differences from its neighbours, which
    /// loses less than `degree * x - sum` when neighbours differ little.
    fn apply<T: Copy + Into<f64> + Sync>(&self, blocks: &Blocks, x: &[[T; B]], y: &mut [Row]) {
        blocks.for_each_mut(y, |nodes, y| {
            for (v, y) in nodes.zip(y) {
                let span = self.adj.offsets[v] as usize..self.adj.offsets[v + 1] as usize;
                let near = &self.adj.targets[span.clone()];
                let here = x[v].map(Into::into);
                let mut sum = [0.0; B];
                match &self.weights {
                    None => {
                        for &u in near {
                            let there = &x[u as usize];
                            for j in 0..B {
                                sum[j] += here[j] - there[j].into();
                            }
                        }
                    }
                    Some(w) => {
                        for (&u, &w) in near.iter().zip(&w[span]) {
                            let there = &x[u as usize];
                            for j in 0..B {
                                sum[j] += w * (here[j] - there[j].into());
                            }
                        }
                    }
                }
                *y = sum;
            }
        });
    }

    /// `x^T L x` of the first vector, as the sum over the edges of their
    /// weight times the square of the difference across. Nothing cancels in
    /// it, so a tiny eigenvalue keeps its digits.
    fn energy(&self, x: &[Row]) -> f64 {
        let part = |c: usize| {
            let mut sum = 0.0;
            for v in c * CHUNK..((c + 1) * CHUNK).min(self.n()) {
                for k in self.adj.offsets[v] as usize..self.adj.offsets[v + 1] as usize {
                    let across = x[v][0] - x[self.adj.targets[k] as usize][0];
                    sum += self.weights.as_ref().map_or(1.0, |w| w[k]) * across * across;
                }
            }
            sum
        };
        let parts = (0..self.n().div_ceil(CHUNK)).into_par_iter().map(part);
        // Each edge is seen from both its ends.
        parts.collect::<Vec<f64>>().iter().sum::<f64>() / 2.0
    }
}

/// A row of the vectors that need no more digits: the search directions, and
/// all that [`Multigrid`] does to find them. Half the memory to go through is
/// most of the time.
type Short = [f32; B];

/// A `B x B` matrix.
type Small = [[f64; B]; B];

/// `sum += a^T b` for a row of each.
#[inline(always)]
fn outer(sum: &mut Small, a: &Row, b: &Row) {
    for i in 0..B {
        for j in 0..B {
            sum[i][j] += a[i] * b[j];
        }
    }
}

/// The sum of `part` over the chunks of `n` nodes, in order.
fn over_chunks<const K: usize>(
    n: usize,
    part: impl Fn(std::ops::Range<usize>) -> [Small; K] + Sync + Send,
) -> [Small; K] {
    let parts: Vec<_> = (0..n.div_ceil(CHUNK))
        .into_par_iter()
        .map(|c| part(c * CHUNK..((c + 1) * CHUNK).min(n)))
        .collect();
    total(parts)
}

fn total<const K: usize>(parts: Vec<[Small; K]>) -> [Small; K] {
    let mut total = [[[0.0; B]; B]; K];
    for part in parts {
        for (total, part) in total
            .iter_mut()
            .flatten()
            .flatten()
            .zip(part.iter().flatten().flatten())
        {
            *total += part;
        }
    }
    total
}

/// The eigenvalues, ascending, of the symmetric `n x n` matrix `a`, and its
/// eigenvectors: number `k`'s entry `i` is `[i * n + k]`. Cyclic Jacobi.
fn symmetric_eigen(mut a: Vec<f64>, n: usize) -> (Vec<f64>, Vec<f64>) {
    let mut v = vec![0.0; n * n];
    for i in 0..n {
        v[i * n + i] = 1.0;
    }
    for _sweep in 0..60 {
        let off: f64 = (0..n)
            .flat_map(|i| (0..i).map(move |j| (i, j)))
            .map(|(i, j)| a[i * n + j] * a[i * n + j])
            .sum();
        let whole: f64 = a.iter().map(|x| x * x).sum();
        if off <= 1e-34 * whole {
            break;
        }
        for p in 0..n {
            for q in p + 1..n {
                let apq = a[p * n + q];
                if apq == 0.0 {
                    continue;
                }
                let theta = (a[q * n + q] - a[p * n + p]) / (2.0 * apq);
                let t = theta.signum() / (theta.abs() + (theta * theta + 1.0).sqrt());
                let t = if theta == 0.0 { 1.0 } else { t };
                let c = 1.0 / (t * t + 1.0).sqrt();
                let s = t * c;
                for k in 0..n {
                    let (x, y) = (a[k * n + p], a[k * n + q]);
                    a[k * n + p] = c * x - s * y;
                    a[k * n + q] = s * x + c * y;
                }
                for k in 0..n {
                    let (x, y) = (a[p * n + k], a[q * n + k]);
                    a[p * n + k] = c * x - s * y;
                    a[q * n + k] = s * x + c * y;
                }
                for k in 0..n {
                    let (x, y) = (v[k * n + p], v[k * n + q]);
                    v[k * n + p] = c * x - s * y;
                    v[k * n + q] = s * x + c * y;
                }
            }
        }
    }
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&i, &j| a[i * n + i].total_cmp(&a[j * n + j]));
    let values = order.iter().map(|&k| a[k * n + k]).collect();
    let mut vectors = vec![0.0; n * n];
    for i in 0..n {
        for (to, &from) in order.iter().enumerate() {
            vectors[i * n + to] = v[i * n + from];
        }
    }
    (values, vectors)
}

/// The basis's width: the vectors, their corrections and their last steps.
const M: usize = 3 * B;

/// Vectors with their images under the Laplacian.
struct Pair {
    v: Vec<Row>,
    lv: Vec<Row>,
}

impl Pair {
    fn zeros(n: usize) -> Pair {
        Pair {
            v: vec![[0.0; B]; n],
            lv: vec![[0.0; B]; n],
        }
    }

    fn part(&self, at: std::ops::Range<usize>) -> (&[Row], &[Row]) {
        (&self.v[at.clone()], &self.lv[at])
    }
}

/// The search space `S = [x w p]`: the vectors, the directions to correct them
/// in and the last steps.
struct Basis {
    x: Pair,
    w: Vec<Short>,
    lw: Vec<Row>,
    p: Pair,
    /// The residuals `L x - x theta`, scaled.
    r: Vec<Short>,
}

/// What [`Basis::advance`] sums up: `x^T x`, `x^T p`, `p^T p`, the same with
/// `L` between, and on a diagonal the squares of the residuals.
type Kept = [Small; 7];

/// Coefficients over the basis, by row, and what is added to every entry.
struct Mix {
    of: [Row; M],
    all: Row,
}

impl Mix {
    #[inline(always)]
    fn row(&self, x: &Row, w: &Row, p: &Row, all: &Row) -> Row {
        let mut sum = *all;
        for i in 0..B {
            for (j, sum) in sum.iter_mut().enumerate() {
                *sum +=
                    x[i] * self.of[i][j] + w[i] * self.of[B + i][j] + p[i] * self.of[2 * B + i][j];
            }
        }
        sum
    }
}

/// The products of [`Kept`] over a chunk, and its residuals.
fn keep(x: (&[Row], &[Row]), p: (&[Row], &[Row]), theta: &Row, unit: f64, r: &mut [Short]) -> Kept {
    let mut sum = [[[0.0; B]; B]; 7];
    let mut squares = [0.0; B];
    for (k, r) in r.iter_mut().enumerate() {
        let (x, lx, p, lp) = (&x.0[k], &x.1[k], &p.0[k], &p.1[k]);
        outer(&mut sum[0], x, x);
        outer(&mut sum[1], x, p);
        outer(&mut sum[2], p, p);
        outer(&mut sum[3], x, lx);
        outer(&mut sum[4], x, lp);
        outer(&mut sum[5], p, lp);
        for j in 0..B {
            let left = lx[j] - x[j] * theta[j];
            squares[j] += left * left;
            r[j] = (left * unit) as f32;
        }
    }
    (0..B).for_each(|j| sum[6][j][j] = squares[j]);
    sum
}

impl Basis {
    fn n(&self) -> usize {
        self.r.len()
    }

    /// The products and residuals of what is there.
    fn measure(&mut self, theta: &Row, unit: f64) -> Kept {
        let (x, p) = (&self.x, &self.p);
        let parts = self.r.par_chunks_mut(CHUNK).enumerate().map(|(c, r)| {
            let at = c * CHUNK..c * CHUNK + r.len();
            let (x, p) = (x.part(at.clone()), p.part(at));
            keep(x, p, theta, unit, r)
        });
        total(parts.collect())
    }

    /// Replaces `x` and `p` by their mixes of the basis, images too, and
    /// measures them, chunk by chunk.
    fn advance(&mut self, mix: &[Mix; 2], theta: &Row, unit: f64) -> Kept {
        let (w, lw) = (&self.w, &self.lw);
        let (x, p) = (&mut self.x, &mut self.p);
        let parts =
            x.v.par_chunks_mut(CHUNK)
                .zip(x.lv.par_chunks_mut(CHUNK))
                .zip(p.v.par_chunks_mut(CHUNK).zip(p.lv.par_chunks_mut(CHUNK)))
                .zip(self.r.par_chunks_mut(CHUNK))
                .enumerate()
                .map(|(c, (((x, lx), (p, lp)), r))| {
                    let at = c * CHUNK..c * CHUNK + r.len();
                    for ((x, p), w) in x.iter_mut().zip(p.iter_mut()).zip(&w[at.clone()]) {
                        let w = w.map(f64::from);
                        let next = [0, 1].map(|i: usize| mix[i].row(x, &w, p, &mix[i].all));
                        [*x, *p] = next;
                    }
                    for ((x, p), w) in lx.iter_mut().zip(lp.iter_mut()).zip(&lw[at]) {
                        let next = [0, 1].map(|i: usize| mix[i].row(x, w, p, &[0.0; B]));
                        [*x, *p] = next;
                    }
                    keep((x, lx), (p, lp), theta, unit, r)
                });
        total(parts.collect())
    }

    /// Takes from `w` its mean and its parts along `x` and `p`.
    fn deflate(&mut self) {
        let (x, p) = (&self.x.v, &self.p.v);
        let [xw, pw, [sums, ..]] = over_chunks(self.r.len(), |at| {
            let mut sum = [[[0.0; B]; B]; 3];
            for v in at {
                let w = self.w[v].map(f64::from);
                outer(&mut sum[0], &x[v], &w);
                outer(&mut sum[1], &p[v], &w);
                (0..B).for_each(|j| sum[2][0][j] += w[j]);
            }
            sum
        });
        let mean = sums.map(|s| s / self.r.len() as f64);
        self.w.par_iter_mut().enumerate().for_each(|(v, w)| {
            for j in 0..B {
                let along = |i: usize| x[v][i] * xw[i][j] + p[v][i] * pw[i][j];
                w[j] = (f64::from(w[j]) - mean[j] - (0..B).map(along).sum::<f64>()) as f32;
            }
        });
    }

    /// The Rayleigh-Ritz step over the basis, the products of its `x` and `p`
    /// being `kept`: what gives the next `x` and `p`, and the eigenvalues; and
    /// whether that is to be trusted. It is not where next to nothing of a
    /// `w` is new, unless [`Basis::deflate`] leaves only that.
    fn step(&self, kept: &Kept) -> ([Mix; 2], Row, bool) {
        let (x, p) = (&self.x.v, &self.p.v);
        let [xw, ww, pw, xlw, wlw, plw, [sums, ..]] = over_chunks(self.n(), |at| {
            let mut sum = [[[0.0; B]; B]; 7];
            for v in at {
                let (w, lw) = (self.w[v].map(f64::from), &self.lw[v]);
                outer(&mut sum[0], &x[v], &w);
                outer(&mut sum[1], &w, &w);
                outer(&mut sum[2], &p[v], &w);
                outer(&mut sum[3], &x[v], lw);
                outer(&mut sum[4], &w, lw);
                outer(&mut sum[5], &p[v], lw);
                (0..B).for_each(|j| sum[6][0][j] += w[j]);
            }
            sum
        });
        let mean = sums.map(|s| s / self.n() as f64);
        let [xx, xp, pp, xlx, xlp, plp, _] = kept;
        // `w` is first rid of its mean and its parts along `x` and `p`, on
        // paper: this column of `t` says how.
        let mut t = vec![0.0; M * M];
        (0..M).for_each(|i| t[i * M + i] = 1.0);
        for i in 0..B {
            for j in 0..B {
                t[i * M + B + j] = -xw[i][j];
                t[(2 * B + i) * M + B + j] = -pw[i][j];
            }
        }
        let flat = |upper: [[&Small; 3]; 3]| -> Vec<f64> {
            let mut m = vec![0.0; M * M];
            for i in 0..M {
                for j in 0..M {
                    let (r, c) = (i.min(j), i.max(j));
                    let one = |r: usize, c: usize| upper[r / B][c / B][r % B][c % B];
                    m[i * M + j] = match r / B == c / B {
                        true => 0.5 * (one(r, c) + one(c, r)),
                        false => one(r, c),
                    };
                }
            }
            // t^T m t
            let half: Vec<f64> = (0..M * M)
                .map(|k| (0..M).map(|i| m[k / M * M + i] * t[i * M + k % M]).sum())
                .collect();
            (0..M * M)
                .map(|k| (0..M).map(|i| t[i * M + k / M] * half[i * M + k % M]).sum())
                .collect()
        };
        let turned =
            |m: &Small| -> Small { std::array::from_fn(|i| std::array::from_fn(|j| m[j][i])) };
        let centred: Small =
            std::array::from_fn(|i| std::array::from_fn(|j| ww[i][j] - sums[i] * mean[j]));
        let (wp, wlp) = (turned(&pw), turned(&plw));
        // Only what is on or above the diagonal is read.
        let g = flat([[xx, &xw, xp], [xx, &centred, &wp], [xx, xx, pp]]);
        let a = flat([[xlx, &xlw, xlp], [xx, &wlw, &wlp], [xx, xx, plp]]);
        let sound = (0..B).all(|j| g[(B + j) * (M + 1)] >= 1e-6 * ww[j][j]);
        let (cx, cp, theta) = ritz(&g, &a);
        let mix = [cx, cp].map(|c| {
            let of = std::array::from_fn(|i| {
                std::array::from_fn(|j| (0..M).map(|k| t[i * M + k] * c[k][j]).sum())
            });
            let all = std::array::from_fn(|j| -(0..B).map(|k| mean[k] * c[B + k][j]).sum::<f64>());
            Mix { of, all }
        });
        (mix, theta, sound)
    }
}

/// The Rayleigh-Ritz step: the coefficients over the basis of the `B` lowest
/// eigenvectors of `a` in it (`x`), and of the steps that led there, made
/// orthonormal to them and each other (`p`); `M x B` each, by row.
/// Directions of the basis that depend on the others are dropped.
fn ritz(g: &[f64], a: &[f64]) -> ([Row; M], [Row; M], Row) {
    // Scaled to a unit diagonal, then whitened.
    let mut d = [0.0; M];
    for i in 0..M {
        let x = g[i * M + i];
        d[i] = if x > 0.0 { 1.0 / x.sqrt() } else { 0.0 };
    }
    let scaled =
        |m: &[f64]| -> Vec<f64> { (0..M * M).map(|k| m[k] * d[k / M] * d[k % M]).collect() };
    let (theta, v) = symmetric_eigen(scaled(g), M);
    let kept: Vec<usize> = (0..M).filter(|&k| theta[k] > 1e-10).collect();
    let k = kept.len();
    // White basis vector `c` over the scaled one.
    let t = |i: usize, c: usize| v[i * M + kept[c]] / theta[kept[c]].sqrt();
    let a = scaled(a);
    let mut half = vec![0.0; M * k];
    for i in 0..M {
        for c in 0..k {
            half[i * k + c] = (0..M).map(|j| a[i * M + j] * t(j, c)).sum();
        }
    }
    let mut white = vec![0.0; k * k];
    for r in 0..k {
        for c in 0..=r {
            let sum: f64 = (0..M).map(|i| t(i, r) * half[i * k + c]).sum();
            white[r * k + c] = sum;
            white[c * k + r] = sum;
        }
    }
    let (values, y) = symmetric_eigen(white, k);
    let over = |z: &dyn Fn(usize) -> f64, i: usize| -> f64 {
        d[i] * (0..k).map(|c| t(i, c) * z(c)).sum::<f64>()
    };
    let (mut cx, mut cp) = ([[0.0; B]; M], [[0.0; B]; M]);
    let wide = B.min(k);
    for (i, row) in cx.iter_mut().enumerate() {
        for (b, x) in row.iter_mut().enumerate().take(wide) {
            *x = over(&|c| y[c * k + b], i);
        }
    }
    let mut steps: Vec<Vec<f64>> = Vec::with_capacity(B);
    for b in 0..wide {
        // The step's part off `x`, in the white basis.
        let mut z: Vec<f64> = (0..k)
            .map(|c| {
                let sum: f64 = (B..M)
                    .filter(|&i| d[i] > 0.0)
                    .map(|i| v[i * M + kept[c]] * cx[i][b] / d[i])
                    .sum();
                sum * theta[kept[c]].sqrt()
            })
            .collect();
        let before = z.iter().map(|x| x * x).sum::<f64>().sqrt();
        for _twice in 0..2 {
            for e in 0..wide {
                let dot: f64 = (0..k).map(|c| z[c] * y[c * k + e]).sum();
                (0..k).for_each(|c| z[c] -= dot * y[c * k + e]);
            }
            for s in &steps {
                let dot: f64 = z.iter().zip(s).map(|(a, b)| a * b).sum();
                z.iter_mut().zip(s).for_each(|(a, b)| *a -= dot * b);
            }
        }
        let norm = z.iter().map(|x| x * x).sum::<f64>().sqrt();
        if norm > 1e-10 * before && norm > 0.0 {
            z.iter_mut().for_each(|x| *x /= norm);
            for (i, row) in cp.iter_mut().enumerate() {
                row[b] = over(&|c| z[c], i);
            }
            steps.push(z);
        }
    }
    let value = |j: usize| values.get(j).copied().unwrap_or(0.0);
    (cx, cp, std::array::from_fn(value))
}

/// The smoother's damping: below 1, what keeps it a contraction on every
/// Laplacian.
const DAMPING: f64 = 2.0 / 3.0;

/// The two steps of the smoother where the graph is sparse, each times
/// [`DAMPING`]: the Chebyshev polynomial for what lies between 0.4 and 2, the
/// most there is, of the Laplacian over the degrees.
const STEPS: [f32; 2] = [2.3648, 0.8495];

/// A graph whose coarser one would have more than this share of its nodes is
/// not coarsened further.
const STALLED: f64 = 0.8;

/// The mean degree up to which a graph gets a [`Multigrid`] from the start:
/// grids, roads, trees.
const SPARSE: usize = 8;

/// Any other graph is first given this many iterations without one. A random
/// graph converges, and its coarser graphs would be nearly as large as itself.
const PATIENCE: u32 = 30;

/// From then on it gets one once it looks to need this many more, or has had
/// [`TOO_MANY`].
const PATIENT: f64 = 80.0;
const TOO_MANY: u32 = 100;

/// A sparse matrix by row.
struct Sparse {
    offsets: Vec<u64>,
    targets: Vec<u32>,
    values: Vec<f32>,
}

impl Sparse {
    fn row(&self, i: usize) -> impl Iterator<Item = (usize, f32)> + '_ {
        let span = self.offsets[i] as usize..self.offsets[i + 1] as usize;
        let targets = self.targets[span.clone()].iter().map(|&t| t as usize);
        targets.zip(self.values[span].iter().copied())
    }

    fn slots(&self) -> usize {
        self.targets.len()
    }

    /// Row `i` times `x`, on top of `sum`.
    #[inline]
    fn add_row(&self, i: usize, x: &[Short], mut sum: Short) -> Short {
        for (t, w) in self.row(i) {
            let x = &x[t];
            for j in 0..B {
                sum[j] += w * x[j];
            }
        }
        sum
    }

    /// The rows `part` gives for each of `blocks`, in order: their lengths,
    /// targets and values.
    fn of_parts(
        blocks: &Blocks,
        part: impl Fn(std::ops::Range<usize>, &mut Rows) + Sync + Send,
    ) -> (Vec<u64>, Vec<u32>, Vec<f64>) {
        let parts = blocks.map(|nodes| {
            let mut rows = Rows::default();
            part(nodes, &mut rows);
            rows
        });
        let slots = parts.iter().map(|p| p.targets.len()).sum();
        let mut offsets = Vec::with_capacity(parts.iter().map(|p| p.ends.len()).sum::<usize>() + 1);
        offsets.push(0u64);
        let (mut targets, mut values) = (Vec::with_capacity(slots), Vec::with_capacity(slots));
        for p in parts {
            let before = targets.len() as u64;
            offsets.extend(p.ends.iter().map(|&end| before + end as u64));
            targets.extend(p.targets);
            values.extend(p.values);
        }
        (offsets, targets, values)
    }

    /// The transpose of this matrix of `columns` columns.
    fn transpose(&self, columns: usize) -> Sparse {
        let mut offsets = vec![0u64; columns + 1];
        self.targets
            .iter()
            .for_each(|&t| offsets[t as usize + 1] += 1);
        for c in 0..columns {
            offsets[c + 1] += offsets[c];
        }
        let mut next = offsets.clone();
        let mut targets = vec![0u32; self.slots()];
        let mut values = vec![0f32; self.slots()];
        for i in 0..self.offsets.len() - 1 {
            for (t, w) in self.row(i) {
                let at = next[t] as usize;
                next[t] += 1;
                (targets[at], values[at]) = (i as u32, w);
            }
        }
        Sparse {
            offsets,
            targets,
            values,
        }
    }
}

/// Consecutive rows of a sparse matrix being built.
#[derive(Default)]
struct Rows {
    ends: Vec<usize>,
    targets: Vec<u32>,
    values: Vec<f64>,
}

/// Sums the entries of one row at a time.
struct Sums {
    /// Each column's place in `row`, or [`Sums::NONE`].
    at: Vec<u32>,
    row: Vec<(u32, f64)>,
}

impl Sums {
    const NONE: u32 = u32::MAX;

    fn new(columns: usize) -> Sums {
        Sums {
            at: vec![Sums::NONE; columns],
            row: Vec::new(),
        }
    }

    #[inline]
    fn add(&mut self, column: u32, x: f64) {
        let at = &mut self.at[column as usize];
        if *at == Sums::NONE {
            *at = self.row.len() as u32;
            self.row.push((column, x));
        } else {
            self.row[*at as usize].1 += x;
        }
    }

    /// Ends the row: the entries `keep` maps to a value.
    fn end(&mut self, out: &mut Rows, keep: impl Fn(u32, f64) -> Option<f64>) {
        for &(c, x) in &self.row {
            self.at[c as usize] = Sums::NONE;
            if let Some(x) = keep(c, x) {
                out.targets.push(c);
                out.values.push(x);
            }
        }
        self.row.clear();
        out.ends.push(out.targets.len());
    }
}

/// A Laplacian as the cycles use it.
struct Smoother {
    adj: Arc<UndirectedCsr>,
    blocks: Blocks,
    weights: Option<Vec<f32>>,
    /// [`DAMPING`] over each degree, as good as.
    scale: Vec<f32>,
    /// Whether it takes the two [`STEPS`] and not one.
    twice: bool,
}

impl Smoother {
    fn new(l: &Laplacian) -> Smoother {
        // Half the sum of a row's absolute values: the degree, but where a
        // weight is below 0. The Laplacian over it has no eigenvalue above 2.
        let size = |v: usize| match &l.weights {
            Some(w) => 0.5 * (l.degree[v] + w[l.span(v)].iter().map(|w| w.abs()).sum::<f64>()),
            None => l.degree[v],
        };
        let blocks = Blocks::of_offsets(&l.adj.offsets);
        let mut scale = vec![0.0; l.n()];
        // Within the range of `f32`, whatever the weights.
        fill(&blocks, &mut scale, |v| {
            (DAMPING / size(v)).min(1e30) as f32
        });
        Smoother {
            adj: Arc::clone(&l.adj),
            blocks,
            weights: l
                .weights
                .as_ref()
                .map(|w| w.par_iter().map(|&w| w as f32).collect()),
            scale,
            twice: l.adj.targets.len() <= 2 * SPARSE * l.n(),
        }
    }

    /// Node `v`'s entry of `b - L x`, where `x` is given by node.
    #[inline(always)]
    fn left(&self, v: usize, b: &Short, x: impl Fn(usize) -> Short) -> Short {
        let adj = &self.adj;
        let span = adj.offsets[v] as usize..adj.offsets[v + 1] as usize;
        let near = &adj.targets[span.clone()];
        let (here, mut sum) = (x(v), *b);
        match &self.weights {
            None => {
                for &u in near {
                    let there = x(u as usize);
                    for j in 0..B {
                        sum[j] += there[j] - here[j];
                    }
                }
            }
            Some(w) => {
                for (&u, &w) in near.iter().zip(&w[span]) {
                    let there = x(u as usize);
                    for j in 0..B {
                        sum[j] += w * (there[j] - here[j]);
                    }
                }
            }
        }
        sum
    }

    /// One damped step from 0, at node `v`.
    #[inline(always)]
    fn first(&self, v: usize, b: &[Short]) -> Short {
        let scale = self.scale[v];
        b[v].map(|b| scale * b)
    }

    /// `y` = `x` and a damped step more, at node `v`.
    #[inline(always)]
    fn step(&self, v: usize, b: &[Short], x: &[Short], k: f32) -> Short {
        let left = self.left(v, &b[v], |u| x[u]);
        std::array::from_fn(|j| x[v][j] + k * self.scale[v] * left[j])
    }
}

/// `out[v] = f(v)`.
fn fill<T: Send>(blocks: &Blocks, out: &mut [T], f: impl Fn(usize) -> T + Sync + Send) {
    blocks.for_each_mut(out, |nodes, out| {
        for (v, out) in nodes.zip(out) {
            *out = f(v);
        }
    });
}

/// One level of [`Multigrid`].
struct Level {
    a: Smoother,
    /// What a vector of the next level is here, and the transpose.
    up: Sparse,
    down: Sparse,
    down_blocks: Blocks,
    /// Whether the next level is visited twice: where a step up to it is not
    /// smoothed, and it is small enough.
    again: bool,
    /// Room for a vector here, and the right side and the solution there.
    r: Vec<Short>,
    b: Vec<Short>,
    x: Vec<Short>,
}

impl Level {
    /// The level of `l`, and the Laplacian of the next, unless that would be
    /// nearly as large.
    fn new(l: &Laplacian) -> Option<(Level, Laplacian)> {
        let (group, count) = aggregate(l);
        if count as f64 > STALLED * l.n() as f64 {
            return None;
        }
        let smooth = interpolation(l, &group);
        let plain = smooth.is_none();
        let up = smooth.unwrap_or_else(|| Sparse {
            offsets: (0..=l.n() as u64).collect(),
            targets: group,
            values: vec![1.0; l.n()],
        });
        let down = up.transpose(count);
        let coarse = if plain {
            contract_plain(l, &up.targets, &down)
        } else {
            contract(l, &up, &down)
        };
        let level = Level {
            a: Smoother::new(l),
            down_blocks: Blocks::of_offsets(&down.offsets),
            again: plain && coarse.adj.targets.len() * 2 <= l.adj.targets.len() * 3 / 2,
            r: vec![[0.0; B]; l.n()],
            b: vec![[0.0; B]; count],
            x: vec![[0.0; B]; count],
            up,
            down,
        };
        Some((level, coarse))
    }
}

/// An approximate inverse of the Laplacian by smoothed aggregation multigrid
/// (Vanek, Mandel and Brezina 1996): the graph is contracted again and again,
/// each node with its neighbours, and what a level's smoother cannot reach,
/// the slow variation across the graph, is solved for on the level below.
struct Multigrid {
    levels: Vec<Level>,
    /// The coarsest level, and its inverse off the constant vector if it is
    /// small.
    last: Smoother,
    inverse: Option<Vec<f32>>,
}

impl Multigrid {
    /// `None` when `l` cannot be coarsened.
    fn new(first: &Laplacian) -> Option<Multigrid> {
        let mut levels = Vec::new();
        let mut coarser: Option<Laplacian> = None;
        loop {
            let l = coarser.as_ref().unwrap_or(first);
            let next = if l.n() > SMALL { Level::new(l) } else { None };
            let Some((level, coarse)) = next else {
                break;
            };
            levels.push(level);
            coarser = Some(coarse);
        }
        let last = coarser?;
        Some(Multigrid {
            inverse: (last.n() <= SMALL).then(|| pseudo_inverse(&last)),
            last: Smoother::new(&last),
            levels,
        })
    }

    /// `x` = about the inverse times `b`.
    fn solve(&mut self, b: &[Short], x: &mut [Short]) {
        self.cycle(0, b, x);
    }

    fn cycle(&mut self, at: usize, b: &[Short], x: &mut [Short]) {
        if at == self.levels.len() {
            let n = self.last.scale.len();
            fill(&self.last.blocks, x, |v| match &self.inverse {
                Some(inverse) => {
                    let mut sum = [0.0; B];
                    for (b, i) in b.iter().zip(&inverse[v * n..]) {
                        (0..B).for_each(|j| sum[j] += i * b[j]);
                    }
                    sum
                }
                None => self.last.first(v, b),
            });
            return;
        }
        // Lent for the call, as the levels below are borrowed too.
        let level = &mut self.levels[at];
        let (mut r, mut down, mut found) = (
            std::mem::take(&mut level.r),
            std::mem::take(&mut level.b),
            std::mem::take(&mut level.x),
        );
        let Level { a, .. } = &self.levels[at];
        let [k1, k2] = STEPS;
        let two = a.twice;
        if two {
            fill(&a.blocks, x, |v| {
                let l = a.left(v, &b[v], |u| a.first(u, b).map(|x| x * k1));
                let f = a.first(v, b);
                std::array::from_fn(|j| k1 * f[j] + k2 * a.scale[v] * l[j])
            });
            fill(&a.blocks, &mut r, |v| a.left(v, &b[v], |u| x[u]));
        } else {
            fill(&a.blocks, &mut r, |v| a.left(v, &b[v], |u| a.first(u, b)));
        }
        let level = &self.levels[at];
        fill(&level.down_blocks, &mut down, |c| {
            level.down.add_row(c, &r, [0.0; B])
        });
        self.cycle(at + 1, &down, &mut found);
        if self.levels[at].again && at + 1 < self.levels.len() {
            // Once more, on what the first visit left.
            let next = &self.levels[at + 1].a;
            let mut left = vec![[0.0; B]; down.len()];
            fill(&next.blocks, &mut left, |v| {
                next.left(v, &down[v], |u| found[u])
            });
            let mut more = vec![[0.0; B]; down.len()];
            self.cycle(at + 1, &left, &mut more);
            for (x, more) in found.iter_mut().zip(more) {
                (0..B).for_each(|j| x[j] += more[j]);
            }
        }
        let level = &self.levels[at];
        let a = &level.a;
        if two {
            a.blocks.for_each_mut(x, |nodes, x| {
                for (v, x) in nodes.zip(x) {
                    *x = level.up.add_row(v, &found, *x);
                }
            });
            fill(&a.blocks, &mut r, |v| a.step(v, b, x, k2));
            fill(&a.blocks, x, |v| a.step(v, b, &r, k1));
        } else {
            fill(&a.blocks, &mut r, |v| {
                level.up.add_row(v, &found, a.first(v, b))
            });
            fill(&a.blocks, x, |v| a.step(v, b, &r, 1.0));
        }
        let level = &mut self.levels[at];
        (level.r, level.b, level.x) = (r, down, found);
    }
}

/// How a vector over the groups extends to the nodes: each node its group's
/// value, then smoothed by a damped step of the strong ties' Laplacian. `None`
/// where that would tie each group to very many: in a graph with no geometry
/// to speak of.
fn interpolation(l: &Laplacian, group: &[u32]) -> Option<Sparse> {
    let heaviest = heaviest(l);
    let blocks = Blocks::of_offsets(&l.adj.offsets);
    // What multiplying by `l` takes, which is known to be too much long before
    // all of a graph is done that has no use for this.
    let most = 4 * (l.adj.targets.len() + l.n()) as u64;
    let work = AtomicU64::new(0);
    let (offsets, targets, values) = Sparse::of_parts(&blocks, |nodes, out| {
        let mut row = Vec::new();
        let mut some = 0;
        for v in nodes {
            if v % 1024 == 0 && work.fetch_add(std::mem::take(&mut some), Relaxed) > most {
                return;
            }
            row.clear();
            row.push((group[v], 0.0));
            let mut all = 0.0;
            for k in l.span(v).filter(|&k| l.strong(&heaviest, v, k)) {
                let (g, w) = (group[l.adj.targets[k] as usize], l.weight(k));
                all += w;
                match row.iter_mut().find(|e| e.0 == g) {
                    Some(e) => e.1 += w,
                    None => row.push((g, w)),
                }
            }
            let scale = if all > 0.0 { DAMPING / all } else { 0.0 };
            row.iter_mut().for_each(|e| e.1 *= scale);
            row[0].1 += if all > 0.0 { 1.0 - DAMPING } else { 1.0 };
            for &(g, w) in &row {
                out.targets.push(g);
                out.values.push(w);
            }
            out.ends.push(out.targets.len());
            some += (row.len() * (l.span(v).len() + 1)) as u64;
        }
        work.fetch_add(some, Relaxed);
    });
    (work.into_inner() <= most).then(|| Sparse {
        offsets,
        targets,
        values: values.into_iter().map(|x| x as f32).collect(),
    })
}

/// The heaviest tie of each node, or `None` if all weigh 1.
fn heaviest(l: &Laplacian) -> Option<Vec<f64>> {
    l.weights.as_ref().map(|w| {
        let most = |v: usize| w[l.span(v)].iter().fold(0.0, |a: f64, &b| a.max(b));
        (0..l.n()).into_par_iter().map(most).collect()
    })
}

/// Groups of a node and its neighbours: each node's group, and their number.
/// Taken in node order; a node left over joins the neighbour it is tied to
/// most. Only strong ties count, at least a quarter of the heaviest at both
/// ends.
fn aggregate(l: &Laplacian) -> (Vec<u32>, usize) {
    const NONE: u32 = u32::MAX;
    let n = l.n();
    let heaviest = heaviest(l);
    let strong = |v: usize, k: usize| l.strong(&heaviest, v, k);
    let mut group = vec![NONE; n];
    let mut count = 0u32;
    for v in 0..n {
        let free = group[v] == NONE
            && l.span(v)
                .all(|k| group[l.adj.targets[k] as usize] == NONE || !strong(v, k));
        if free {
            group[v] = count;
            for k in l.span(v).filter(|&k| strong(v, k)) {
                group[l.adj.targets[k] as usize] = count;
            }
            count += 1;
        }
    }
    let first = group.clone();
    for v in 0..n {
        if first[v] != NONE {
            continue;
        }
        let mut best = (0.0, NONE);
        for k in l.span(v) {
            let g = first[l.adj.targets[k] as usize];
            let w = l.weight(k);
            if g != NONE && w > best.0 {
                best = (w, g);
            }
        }
        group[v] = best.1;
        if best.1 == NONE {
            group[v] = count;
            count += 1;
        }
    }
    (group, count as usize)
}

/// The nodes of each group, in order: a counting sort.
fn members(group: &[u32], count: usize) -> (Vec<u64>, Vec<u32>) {
    let mut starts = vec![0u64; count + 1];
    group.iter().for_each(|&g| starts[g as usize + 1] += 1);
    for g in 0..count {
        starts[g + 1] += starts[g];
    }
    let mut next = starts.clone();
    let mut members = vec![0u32; group.len()];
    for (v, &g) in group.iter().enumerate() {
        members[next[g as usize] as usize] = v as u32;
        next[g as usize] += 1;
    }
    (starts, members)
}

/// [`contract`] where each node is all its group's: the ties between two
/// groups add up.
fn contract_plain(l: &Laplacian, group: &[u32], down: &Sparse) -> Laplacian {
    let count = down.offsets.len() - 1;
    let (offsets, targets, weights) = Sparse::of_parts(&few(&down.offsets), |groups, out| {
        let mut sums = Sums::new(count);
        for c in groups {
            for (v, _) in down.row(c) {
                for k in l.span(v) {
                    sums.add(group[l.adj.targets[k] as usize], l.weight(k));
                }
            }
            sums.end(out, |to, x| (to as usize != c).then_some(x));
        }
    });
    Laplacian::new(UndirectedCsr { offsets, targets }, Some(weights))
}

/// Blocks of the rows of a matrix for loops that each take room for a [`Sums`].
fn few(offsets: &[u64]) -> Blocks {
    let n = offsets.len() - 1;
    let parts = (2 * current_num_threads()).min(n.div_ceil(256));
    Blocks::with_count(n, parts, |i| offsets[i])
}

/// The Laplacian of the next level, `down L up`. Its rows sum to 0 as those of
/// `l` do, since those of `up` sum to 1; a weight may be below 0.
fn contract(l: &Laplacian, up: &Sparse, down: &Sparse) -> Laplacian {
    let count = down.offsets.len() - 1;
    let (offsets, targets, values) = Sparse::of_parts(&few(&l.adj.offsets), |nodes, out| {
        let mut sums = Sums::new(count);
        for v in nodes {
            for (c, x) in up.row(v) {
                sums.add(c as u32, l.degree[v] * f64::from(x));
            }
            for k in l.span(v) {
                let w = l.weight(k);
                for (c, x) in up.row(l.adj.targets[k] as usize) {
                    sums.add(c as u32, -w * f64::from(x));
                }
            }
            sums.end(out, |_, x| Some(x));
        }
    });
    let (offsets, targets, weights) = Sparse::of_parts(&few(&down.offsets), |groups, out| {
        let mut sums = Sums::new(count);
        for c in groups {
            for (v, x) in down.row(c) {
                for k in offsets[v] as usize..offsets[v + 1] as usize {
                    sums.add(targets[k], f64::from(x) * values[k]);
                }
            }
            sums.end(out, |to, x| (to as usize != c && x != 0.0).then_some(-x));
        }
    });
    Laplacian::new(UndirectedCsr { offsets, targets }, Some(weights))
}

/// The inverse of a small Laplacian off the constant vector. An eigenvalue
/// that is but rounding counts as the least that is not.
fn pseudo_inverse(l: &Laplacian) -> Vec<f32> {
    let n = l.n();
    let (values, vectors) = small_eigen(l);
    let least = 1e-6 * values[n - 1];
    let mut inverse = vec![0.0; n * n];
    // The last is the constant vector's.
    for k in 0..n - 1 {
        for i in 0..n {
            for j in 0..n {
                inverse[i * n + j] +=
                    vectors[i * n + k] * vectors[j * n + k] / values[k].max(least);
            }
        }
    }
    inverse.into_iter().map(|x| x as f32).collect()
}

/// A second-lowest eigenpair of one component.
struct Solved {
    value: f64,
    vector: Vec<f64>,
    iterations: u32,
    converged: bool,
}

/// See the module docs. `key(v)` is what node `v`'s start is drawn by.
fn solve(l: &Laplacian, params: SpectralParams, key: impl Fn(usize) -> u64 + Sync) -> Solved {
    let n = l.n();
    if n <= SMALL {
        return solve_small(l);
    }
    let seed = params.seed.unwrap_or(DEFAULT_SEED);
    let blocks = Blocks::of_offsets(&l.adj.offsets);
    // Before the vectors: what building it takes is given back by then.
    let sparse = l.adj.targets.len() <= SPARSE * n;
    let mut multigrid = if sparse { Multigrid::new(l) } else { None };
    let mut basis = Basis {
        x: Pair::zeros(n),
        w: vec![[0.0; B]; n],
        lw: vec![[0.0; B]; n],
        p: Pair::zeros(n),
        r: vec![[0.0; B]; n],
    };
    basis.x.v.par_iter_mut().enumerate().for_each(|(v, row)| {
        let mut rng = SplitMix64::keyed(seed, key(v));
        row.iter_mut().for_each(|x| *x = rng.unit() - 0.5);
    });
    let [[sums, ..]] = over_chunks(n, |at| {
        let mut sum = [[[0.0; B]; B]];
        for x in &basis.x.v[at] {
            (0..B).for_each(|j| sum[0][0][j] += x[j]);
        }
        sum
    });
    let mean = sums.map(|s| s / n as f64);
    let centre = |x: &mut Row| (0..B).for_each(|j| x[j] -= mean[j]);
    basis.x.v.par_iter_mut().for_each(centre);
    l.apply(&blocks, &basis.x.v, &mut basis.x.lv);
    let kept = basis.measure(&[0.0; B], 1.0);
    let (mix, mut theta, _) = basis.step(&kept);
    let mut kept = basis.advance(&mix, &theta, 1.0);
    // What rounding leaves of a residual: no step gets below it.
    let floor = 16.0 * f64::EPSILON * l.degree.iter().fold(0.0, |a: f64, &b| a.max(b));
    let (mut iterations, mut fresh) = (0, true);
    let mut tried = sparse;
    let mut before = f64::INFINITY;
    loop {
        let (value, size) = (theta[0], kept[0][0][0]);
        let residual = (kept[6][0][0] / size).sqrt();
        let converged = residual <= (params.tol * value).max(floor);
        // NaN, from a weight that is not finite: no round mends that.
        let stop = converged || iterations >= params.max_iter || residual.is_nan();
        if stop && fresh {
            return Solved {
                value: l.energy(&basis.x.v) / size,
                vector: basis.x.v.iter().map(|row| row[0]).collect(),
                iterations,
                converged,
            };
        }
        // The residuals are kept near length 1, in the range of `f32`.
        let unit = 1.0 / (0..B).map(|j| kept[6][j][j]).sum::<f64>().sqrt();
        let unit = if unit.is_finite() { unit } else { 1.0 };
        if stop {
            // `x.lv` was carried along by recombination: check on the thing
            // itself.
            l.apply(&blocks, &basis.x.v, &mut basis.x.lv);
            kept = basis.measure(&theta, unit);
            fresh = true;
            continue;
        }
        if !tried && iterations % 10 == 0 {
            // How far it is, and how many more rounds at the last ten's rate.
            let far = (residual / (params.tol * value).max(floor)).ln();
            let more = 10.0 * far / (before - far).max(0.0);
            before = far;
            if iterations >= TOO_MANY || iterations >= PATIENCE && more > PATIENT {
                tried = true;
                multigrid = Multigrid::new(l);
            }
        }
        let Basis { w, lw, r, .. } = &mut basis;
        match &mut multigrid {
            Some(m) => m.solve(r, w),
            None => fill(&blocks, w, |v| {
                let scale = (1.0 / l.degree[v]).min(1e30) as f32;
                r[v].map(|r| scale * r)
            }),
        }
        l.apply(&blocks, w, lw);
        let (mut mix, mut values, sound) = basis.step(&kept);
        if !sound {
            basis.deflate();
            l.apply(&blocks, &basis.w, &mut basis.lw);
            (mix, values, _) = basis.step(&kept);
        }
        theta = values;
        kept = basis.advance(&mix, &theta, unit);
        iterations += 1;
        fresh = false;
    }
}

/// A component of a few nodes, solved whole.
fn solve_small(l: &Laplacian) -> Solved {
    let n = l.n();
    let (values, vectors) = small_eigen(l);
    Solved {
        value: values[0],
        vector: (0..n).map(|v| vectors[v * n]).collect(),
        iterations: 0,
        converged: true,
    }
}

/// The eigenvalues and eigenvectors of a small Laplacian, as
/// [`symmetric_eigen`], but with the constant vector last.
fn small_eigen(l: &Laplacian) -> (Vec<f64>, Vec<f64>) {
    let n = l.n();
    // The constant vector, eigenvalue 0, is moved above every other: they are
    // all at most twice the largest degree.
    let top = 4.0 * l.degree.iter().fold(0.0, |a: f64, &b| a.max(b));
    let mut a = vec![top / n as f64; n * n];
    for v in 0..n {
        a[v * n + v] += l.degree[v];
        for k in l.adj.offsets[v] as usize..l.adj.offsets[v + 1] as usize {
            let w = l.weights.as_ref().map_or(1.0, |w| w[k]);
            a[v * n + l.adj.targets[k] as usize] -= w;
        }
    }
    symmetric_eigen(a, n)
}

/// [`algebraic_connectivity`]'s result.
#[derive(Debug, Clone, PartialEq)]
pub struct AlgebraicConnectivity {
    /// `None` for a graph of fewer than two nodes.
    pub value: Option<f64>,
    pub iterations: u32,
    /// `false` when the run stopped at `max_iter`: `value` is then too large.
    pub converged: bool,
}

/// The second-smallest eigenvalue of the Laplacian (see the module docs) over
/// the rows `mask` keeps; `weights[e]`, not negative, is row `e`'s, and a row
/// of weight 0 is no edge. Exactly 0 for a graph that is not connected.
pub fn algebraic_connectivity(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    params: SpectralParams,
) -> AlgebraicConnectivity {
    let done = |value| AlgebraicConnectivity {
        value,
        iterations: 0,
        converged: true,
    };
    if topo.n_nodes() < 2 {
        return done(None);
    }
    let labels = components(topo, weights, mask);
    if labels.iter().any(|&l| l != labels[0]) {
        return done(Some(0.0));
    }
    let (adj, w) = added_weights(topo, weights, mask);
    let run = solve_scaled(adj, w, params, |v| topo.original_id(v as u32));
    AlgebraicConnectivity {
        value: Some(run.value),
        iterations: run.iterations,
        converged: run.converged,
    }
}

/// [`fiedler`]'s result.
#[derive(Debug, Clone, PartialEq)]
pub struct Fiedler {
    /// One entry per node, dense order; `None` for a node with no edge.
    pub vector: Vec<Option<f64>>,
    /// How many connected components the graph is in, each with a vector of
    /// its own.
    pub components: usize,
    /// The most iterations any component took.
    pub iterations: u32,
    /// `false` when a component's run stopped at `max_iter`.
    pub converged: bool,
}

/// The Fiedler vector: the unit eigenvector of [`algebraic_connectivity`]'s
/// eigenvalue. Each connected component of two nodes or more has its own, of
/// its own Laplacian. In each, the first node in original order whose entry is
/// not small (above a thousandth of the largest) has a positive one.
pub fn fiedler(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    params: SpectralParams,
) -> Fiedler {
    let n = topo.n_nodes();
    let mut out = Fiedler {
        vector: vec![None; n],
        components: 0,
        iterations: 0,
        converged: true,
    };
    if n == 0 {
        return out;
    }
    // Each component's nodes, in order, and each node's place among them.
    let labels = components(topo, weights, mask);
    let (starts, nodes) = members(&labels, n);
    let span = |c: usize| starts[c] as usize..starts[c + 1] as usize;
    let mut place = vec![0u32; n];
    for c in 0..n {
        for (i, &v) in nodes[span(c)].iter().enumerate() {
            place[v as usize] = i as u32;
        }
    }
    out.components = (0..n).filter(|&c| !span(c).is_empty()).count();
    let (adj, w) = added_weights(topo, weights, mask);
    let one = |c: usize, adj: UndirectedCsr, w: Option<Vec<f64>>| -> Solved {
        let original = |i: usize| topo.original_id(nodes[span(c)][i]);
        let mut run = solve_scaled(adj, w, params, original);
        orient(&mut run.vector, original);
        run
    };
    let mut keep = |c: usize, run: Solved| {
        for (&v, x) in nodes[span(c)].iter().zip(run.vector) {
            out.vector[v as usize] = Some(x);
        }
        out.iterations = out.iterations.max(run.iterations);
        out.converged &= run.converged;
    };
    if out.components == 1 && n > 1 {
        let c = labels[0] as usize;
        keep(c, one(c, adj, w));
        return out;
    }
    let part = |c: usize| {
        let mut offsets = vec![0u64];
        let (mut targets, mut weights) = (Vec::new(), w.as_ref().map(|_| Vec::new()));
        for &v in &nodes[span(c)] {
            let slots = adj.offsets[v as usize] as usize..adj.offsets[v as usize + 1] as usize;
            targets.extend(
                adj.targets[slots.clone()]
                    .iter()
                    .map(|&u| place[u as usize]),
            );
            if let (Some(to), Some(from)) = (&mut weights, &w) {
                to.extend_from_slice(&from[slots]);
            }
            offsets.push(targets.len() as u64);
        }
        one(c, UndirectedCsr { offsets, targets }, weights)
    };
    // The large ones in turn, each in parallel; the others side by side.
    const LARGE: usize = 4096;
    let (large, small): (Vec<usize>, Vec<usize>) = (0..n)
        .filter(|&c| span(c).len() > 1)
        .partition(|&c| span(c).len() > LARGE);
    for c in large {
        keep(c, part(c));
    }
    for some in small.chunks(1 << 14) {
        let runs: Vec<Solved> = some.par_iter().map(|&c| part(c)).collect();
        for (&c, run) in some.iter().zip(runs) {
            keep(c, run);
        }
    }
    out
}

/// Centres `x` and gives it unit length and its sign (see [`fiedler`]).
fn orient(x: &mut [f64], original: impl Fn(usize) -> u32) {
    let mean = x.iter().sum::<f64>() / x.len() as f64;
    x.iter_mut().for_each(|x| *x -= mean);
    let norm = x.iter().map(|x| x * x).sum::<f64>().sqrt();
    let small = 1e-3 * x.iter().fold(0.0, |a: f64, x| a.max(x.abs()));
    let first = (0..x.len())
        .filter(|&v| x[v].abs() > small)
        .min_by_key(|&v| original(v));
    let sign = match first {
        Some(v) if x[v] < 0.0 => -1.0,
        _ => 1.0,
    };
    if norm > 0.0 {
        x.iter_mut().for_each(|x| *x *= sign / norm);
    }
}

/// [`solve`], with weights first scaled by a power of 2 that brings the
/// largest degree near 1, so that no square of one leaves the range of `f64`.
fn solve_scaled(
    adj: UndirectedCsr,
    mut weights: Option<Vec<f64>>,
    params: SpectralParams,
    original: impl Fn(usize) -> u32 + Sync,
) -> Solved {
    let mut scale = 1.0;
    if let Some(w) = &mut weights {
        let most = w.iter().fold(0.0, |a: f64, &b| a.max(b));
        scale = most.log2().floor().clamp(-1000.0, 1000.0).exp2();
        w.iter_mut().for_each(|w| *w /= scale);
    }
    let l = Laplacian::new(adj, weights);
    let mut run = solve(&l, params, |v| u64::from(original(v)));
    run.value *= scale;
    run
}

/// The weak components over the edges of a weight above 0.
fn components(topo: &Topology, weights: Option<&[f64]>, mask: Option<&EdgeMask>) -> Vec<u32> {
    match weights.filter(|w| w.contains(&0.0)) {
        None => connected_components_weak(topo, mask),
        Some(w) => {
            let keep: Vec<bool> = (0..w.len())
                .map(|e| w[e] > 0.0 && mask.is_none_or(|m| m.keep(e as u32)))
                .collect();
            connected_components_weak(topo, Some(&EdgeMask::from_bools(&keep)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    fn params() -> SpectralParams {
        SpectralParams {
            max_iter: 1000,
            tol: 1e-8,
            seed: None,
        }
    }

    fn graph(n: usize, edges: impl IntoIterator<Item = (u32, u32)>) -> Topology {
        let (src, dst) = edges.into_iter().unzip();
        Topology::build(n, src, dst)
    }

    fn path(n: u32) -> Topology {
        graph(n as usize, (1..n).map(|v| (v - 1, v)))
    }

    fn grid(side: u32) -> Topology {
        let across = (0..side * side).filter(move |v| v % side + 1 < side);
        let down = 0..side * (side - 1);
        let edges = across
            .map(|v| (v, v + 1))
            .chain(down.map(|v| (v, v + side)));
        graph((side * side) as usize, edges)
    }

    /// `edges` random rows between `n` nodes, on a path that connects them.
    fn random(n: u32, edges: u32, seed: u64) -> (Topology, Vec<f64>) {
        let mut rng = SplitMix64::keyed(seed, 0);
        let mut draw = |n: u32| (rng.next_u64() % u64::from(n)) as u32;
        let rows: Vec<(u32, u32)> = (1..n)
            .map(|v| (v - 1, v))
            .chain((0..edges).map(|_| (0, 0)))
            .map(|e| if e == (0, 0) { (draw(n), draw(n)) } else { e })
            .collect();
        let weights = rows.iter().map(|_| f64::from(draw(9) + 1) / 4.0).collect();
        (graph(n as usize, rows), weights)
    }

    fn value(t: &Topology, w: Option<&[f64]>) -> f64 {
        let run = algebraic_connectivity(t, w, None, params());
        assert!(run.converged);
        run.value.unwrap()
    }

    fn near(got: f64, want: f64) {
        assert!((got - want).abs() <= 1e-9 * want, "{got} for {want}");
    }

    /// Closed forms, on both sides of [`SMALL`] and up to a multigrid of
    /// several levels.
    #[test]
    fn values_of_known_graphs() {
        for n in [2, 3, 10, 32, 33, 40, 500, 20_000] {
            // 2 - 2 cos(pi / n), which itself loses digits.
            let want = 4.0 * (PI / f64::from(2 * n)).sin().powi(2);
            near(value(&path(n), None), want);
        }
        for n in [3u32, 32, 33, 1000] {
            let cycle = graph(n as usize, (0..n).map(|v| (v, (v + 1) % n)));
            let want = 2.0 - 2.0 * (2.0 * PI / f64::from(n)).cos();
            near(value(&cycle, None), want);
            let star = graph(n as usize + 1, (1..=n).map(|v| (0, v)));
            near(value(&star, None), 1.0);
        }
        for n in [2u32, 5, 32, 33, 34, 36, 100] {
            let pairs = (0..n).flat_map(|u| (0..u).map(move |v| (u, v)));
            near(value(&graph(n as usize, pairs), None), f64::from(n));
        }
        near(value(&grid(60), None), 2.0 - 2.0 * (PI / 60.0).cos());
    }

    /// The whole problem solved densely, as [`solve_small`] does a small one.
    #[test]
    fn random_graphs_match_the_dense_solution() {
        for (n, edges) in [(33, 0), (60, 30), (60, 400)] {
            for seed in 0..2 {
                let (t, w) = random(n, edges, seed);
                for w in [None, Some(&w[..])] {
                    let (adj, added) = added_weights(&t, w, None);
                    let mut want = solve_small(&Laplacian::new(adj, added));
                    orient(&mut want.vector, |v| v as u32);
                    near(value(&t, w), want.value);
                    let got = fiedler(&t, w, None, params());
                    assert!(got.converged && got.components == 1);
                    for (g, w) in got.vector.iter().zip(&want.vector) {
                        assert!((g.unwrap() - w).abs() < 1e-5, "{g:?} for {w}");
                    }
                }
            }
        }
    }

    /// A dense graph gets its multigrid late, if it is slow: two cliques of
    /// 200 joined by a long path.
    #[test]
    fn a_dense_graph_with_a_small_gap_converges() {
        let clique = |at: u32| (0..200).flat_map(move |u| (0..u).map(move |v| (at + u, at + v)));
        let link = (199..1200).map(|v| (v, v + 1));
        let t = graph(1400, clique(0).chain(clique(1200)).chain(link));
        let (adj, _) = added_weights(&t, None, None);
        assert!(adj.targets.len() > SPARSE * 1400);
        let run = algebraic_connectivity(&t, None, None, params());
        assert!(run.converged && run.iterations > PATIENCE, "{run:?}");
        let f = fiedler(&t, None, None, params());
        assert!(f.converged);
        // The middle of the path is the cut.
        let side = |v: usize| f.vector[v].unwrap() > 0.0;
        assert!(side(0) && side(600) && !side(800) && !side(1399));
    }

    #[test]
    fn rows_add_up_and_loops_and_zeros_do_not_count() {
        // The path 0 - 1 - 2 with a double tie, a loop and a row of 0.
        let t = graph(3, [(0, 1), (1, 0), (1, 2), (2, 2), (0, 2)]);
        let w = [0.5, 1.5, 3.0, 9.0, 0.0];
        // nx.laplacian: eigenvalues of [[2, -2, 0], [-2, 5, -3], [0, -3, 3]].
        near(value(&t, Some(&w)), 5.0 - 7f64.sqrt());
        let mask = EdgeMask::from_bools(&[true, true, false, true, true]);
        let run = algebraic_connectivity(&t, Some(&w), Some(&mask), params());
        assert_eq!(run.value, Some(0.0));
        // Scaled weights scale it, however large or small.
        for scale in [1e-280, 1e-3, 1e280] {
            let scaled: Vec<f64> = w.iter().map(|w| w * scale).collect();
            near(value(&t, Some(&scaled)), (5.0 - 7f64.sqrt()) * scale);
        }
    }

    #[test]
    fn each_component_has_a_vector() {
        // A path of 3, a node alone, an edge, and a path of 50.
        let long = (7..56).map(|v| (v - 1, v));
        let t = graph(56, [(2, 1), (0, 1), (4, 5)].into_iter().chain(long));
        assert_eq!(
            algebraic_connectivity(&t, None, None, params()).value,
            Some(0.0)
        );
        let f = fiedler(&t, None, None, params());
        assert_eq!(f.components, 4);
        let half = 0.5f64.sqrt();
        let want = [
            Some(half),
            Some(0.0),
            Some(-half),
            None,
            Some(half),
            Some(-half),
        ];
        for (got, want) in f.vector.iter().zip(want) {
            assert_eq!(got.is_none(), want.is_none());
            assert!((got.unwrap_or(0.0) - want.unwrap_or(0.0)).abs() < 1e-12);
        }
        let alone = fiedler(&path(50), None, None, params());
        for (a, b) in f.vector[6..].iter().zip(&alone.vector) {
            assert!((a.unwrap() - b.unwrap()).abs() < 1e-6);
        }
    }

    #[test]
    fn the_same_bits_on_any_number_of_threads() {
        let (t, w) = random(30_000, 60_000, 3);
        let on = |threads: usize| {
            let p = SpectralParams {
                tol: 1e-6,
                ..params()
            };
            #[cfg(feature = "rayon")]
            return rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap()
                .install(|| fiedler(&t, Some(&w), None, p));
            #[cfg(not(feature = "rayon"))]
            return (threads, fiedler(&t, Some(&w), None, p)).1;
        };
        let one = on(1);
        assert!(one.converged);
        for threads in [2, 3, 4, 8] {
            assert_eq!(one, on(threads), "{threads} threads");
        }
    }

    /// A square grid's lowest eigenvalue is there twice, for the cosine along
    /// the rows and that along the columns: any unit mix of the two will do.
    #[test]
    fn a_repeated_eigenvalue_gives_a_vector_of_its_space() {
        let side = 60;
        let cosine = |i: usize| (PI * (i as f64 + 0.5) / side as f64).cos();
        let unit = 1.0 / (side as f64 * side as f64 / 2.0).sqrt();
        for seed in [None, Some(1), Some(2)] {
            let run = fiedler(&grid(60), None, None, SpectralParams { seed, ..params() });
            assert!(run.converged);
            let x: Vec<f64> = run.vector.iter().map(|x| x.unwrap()).collect();
            let along = |of: &dyn Fn(usize) -> usize| -> f64 {
                (0..x.len()).map(|v| x[v] * unit * cosine(of(v))).sum()
            };
            let (a, b) = (along(&|v| v % side), along(&|v| v / side));
            assert!((a * a + b * b - 1.0).abs() < 1e-9, "{a} {b}");
        }
    }

    /// Relabelled, the start is the same, so the vector is but for rounding.
    #[test]
    fn a_relabelled_topology_agrees() {
        use crate::topology::NodeOrder;
        let (src, dst): (Vec<u32>, Vec<u32>) = (0..3000u32)
            .map(|v| (v / 2, v + 1))
            .chain((0..3000).map(|v| (v, v * 7 % 3001)))
            .unzip();
        let plain = Topology::build(3001, src.clone(), dst.clone());
        let moved = Topology::build_ordered(3001, src, dst, NodeOrder::InDegree);
        let (a, b) = (
            fiedler(&plain, None, None, params()),
            fiedler(&moved, None, None, params()),
        );
        for v in 0..3001 {
            let want = a.vector[moved.original_id(v) as usize].unwrap();
            assert!((b.vector[v as usize].unwrap() - want).abs() < 1e-6);
        }
    }

    /// Weights further apart than `f32` reaches: two halves of a path tied by
    /// next to nothing, and ties of every size.
    #[test]
    fn weights_of_every_size() {
        let n = 2000;
        for tie in [1e-3, 1e-12, 1e-60, 1e-300] {
            let w: Vec<f64> = (1..n).map(|v| if v == 700 { tie } else { 1.0 }).collect();
            let f = fiedler(&path(n), Some(&w), None, params());
            assert!(f.converged && f.iterations < 20, "{tie}: {}", f.iterations);
            let whole: f64 = f.vector.iter().map(|x| x.unwrap() * x.unwrap()).sum();
            assert!((whole - 1.0).abs() < 1e-9);
            if tie < 1e-9 {
                // One value on each side.
                assert!((0..699)
                    .all(|v| { (f.vector[v].unwrap() / f.vector[0].unwrap() - 1.0).abs() < 1e-3 }));
                assert!(f.vector[0].unwrap() * f.vector[1999].unwrap() < 0.0);
            }
        }
        let w: Vec<f64> = (1..n).map(|v| 10f64.powi(v as i32 % 300 - 250)).collect();
        let f = fiedler(&path(n), Some(&w), None, params());
        assert!(f.converged && f.vector.iter().all(|x| x.unwrap().is_finite()));
    }

    /// The operator of the next level: rows that sum to 0, the same both ways,
    /// and the fine one's energy of what it interpolates.
    #[test]
    fn a_coarse_graph_keeps_the_energy() {
        let (t, w) = random(3000, 1500, 5);
        for w in [None, Some(&w[..])] {
            let (adj, added) = added_weights(&t, w, None);
            let l = Laplacian::new(adj, added);
            let (level, coarse) = Level::new(&l).unwrap();
            assert!(level.up.slots() > l.n(), "smoothed");
            let x: Vec<Short> = (0..coarse.n())
                .map(|c| [(c * c % 17) as f32, 1.0, c as f32, 0.0])
                .collect();
            let fine: Vec<Row> = (0..l.n())
                .map(|v| level.up.add_row(v, &x, [0.0; B]).map(f64::from))
                .collect();
            assert!(fine.iter().all(|x| (x[1] - 1.0).abs() < 1e-5));
            let x: Vec<Row> = x.iter().map(|x| x.map(f64::from)).collect();
            let (got, want) = (coarse.energy(&x), l.energy(&fine));
            assert!((got - want).abs() < 1e-5 * want, "{got} for {want}");
        }
    }

    /// Directions all but within the vectors are told apart from them.
    #[test]
    fn a_direction_with_little_new_is_deflated() {
        let t = grid(40);
        let l = Laplacian::new(added_weights(&t, None, None).0, None);
        let (n, blocks) = (l.n(), Blocks::of_offsets(&l.adj.offsets));
        let unit = |v: usize, j: usize| {
            // Cosines along the rows: eigenvectors.
            let at = (v % 40) as f64 + 0.5;
            (PI * at * (j + 1) as f64 / 40.0).cos() / (n as f64 / 2.0).sqrt()
        };
        let mut basis = Basis {
            x: Pair::zeros(n),
            w: vec![[0.0; B]; n],
            lw: vec![[0.0; B]; n],
            p: Pair::zeros(n),
            r: vec![[0.0; B]; n],
        };
        for v in 0..n {
            basis.x.v[v] = std::array::from_fn(|j| unit(v, if j == 0 { 6 } else { j }));
            // Of the lowest eigenvector there is but a little.
            basis.w[v] = std::array::from_fn(|j| {
                (0.1 + unit(v, 6 + j)
                    + if j == 0 {
                        1e-3 * unit(v, 0)
                    } else {
                        unit(v, 6)
                    }) as f32
            });
        }
        l.apply(&blocks, &basis.x.v, &mut basis.x.lv);
        let kept = basis.measure(&[0.0; B], 1.0);
        l.apply(&blocks, &basis.w, &mut basis.lw);
        assert!(!basis.step(&kept).2);
        basis.deflate();
        l.apply(&blocks, &basis.w, &mut basis.lw);
        let (mix, theta, _) = basis.step(&kept);
        assert!((theta[0] / (2.0 - 2.0 * (PI / 40.0).cos()) - 1.0).abs() < 1e-3);
        let kept = basis.advance(&mix, &theta, 1.0);
        for (i, j) in (0..B).flat_map(|i| (0..B).map(move |j| (i, j))) {
            let want = if i == j { 1.0 } else { 0.0 };
            assert!((kept[0][i][j] - want).abs() < 1e-9);
            assert!((kept[3][i][j] - want * theta[i]).abs() < 1e-9);
        }
    }

    /// The short way to the next level, for an interpolation that is not
    /// smoothed, gives what the long one does.
    #[test]
    fn a_plain_contraction_is_the_product() {
        let (t, w) = random(500, 20_000, 9);
        let (adj, added) = added_weights(&t, Some(&w), None);
        let l = Laplacian::new(adj, added);
        let group: Vec<u32> = (0..500).map(|v| v * v % 41).collect();
        let up = Sparse {
            offsets: (0..=500).collect(),
            targets: group,
            values: vec![1.0; 500],
        };
        let down = up.transpose(41);
        let dense = |l: &Laplacian| {
            let mut m = vec![0.0; 41 * 41];
            for c in 0..l.n() {
                l.span(c)
                    .for_each(|k| m[c * 41 + l.adj.targets[k] as usize] += l.weight(k));
            }
            m
        };
        let short = dense(&contract_plain(&l, &up.targets, &down));
        let long = dense(&contract(&l, &up, &down));
        for (a, b) in short.iter().zip(&long) {
            assert!((a - b).abs() < 1e-9, "{a} {b}");
        }
    }

    #[test]
    fn a_cap_too_low_says_so() {
        let p = SpectralParams {
            max_iter: 2,
            ..params()
        };
        let run = algebraic_connectivity(&grid(30), None, None, p);
        assert!(!run.converged && run.iterations == 2);
        // Never below the answer.
        assert!(run.value.unwrap() > 2.0 - 2.0 * (PI / 30.0).cos());
        assert!(!fiedler(&grid(30), None, None, p).converged);
    }

    #[test]
    fn graphs_of_no_edges() {
        let none = graph(0, []);
        assert_eq!(
            algebraic_connectivity(&none, None, None, params()).value,
            None
        );
        assert!(fiedler(&none, None, None, params()).vector.is_empty());
        let one = graph(1, [(0, 0)]);
        assert_eq!(
            algebraic_connectivity(&one, None, None, params()).value,
            None
        );
        assert_eq!(fiedler(&one, None, None, params()).vector, vec![None]);
        let two = graph(2, []);
        assert_eq!(
            algebraic_connectivity(&two, None, None, params()).value,
            Some(0.0)
        );
        assert_eq!(fiedler(&two, None, None, params()).vector, vec![None; 2]);
    }
}
