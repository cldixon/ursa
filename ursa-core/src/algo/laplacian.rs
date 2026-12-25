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
//! one that has not converged after [`PATIENCE`] iterations, gets an
//! aggregation [`Multigrid`]: about 80 there.
//!
//! **Convergence.** `|L x - a x| <= tol * a` for the unit vector `x` and its
//! Rayleigh quotient `a`. Then an eigenvalue lies within `tol * a` of `a` (in
//! practice far nearer: the error goes with the square), and `x` is within
//! about `tol * a / gap` of its eigenvector. Where `a` is so small beside the
//! largest degree that doubles cannot get there, as near as they can.
//!
//! **Determinism.** Node `v`'s start values come from a stream keyed by the
//! seed and `v`'s original number; a node's sum runs in slot order, and a sum
//! over the nodes by chunks of [`CHUNK`], added in order. So the result is the
//! same to the bit on any number of threads.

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
const CHUNK: usize = 1 << 13;

/// Up to this many nodes the problem is solved whole, by [`symmetric_eigen`].
const SMALL: usize = 32;

/// The Laplacian of a connected simple graph.
struct Laplacian {
    adj: UndirectedCsr,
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
            adj,
            weights,
            degree,
        }
    }

    fn n(&self) -> usize {
        self.degree.len()
    }

    /// `y = L x`. Each node sums its differences from its neighbours, which
    /// loses less than `degree * x - sum` when neighbours differ little.
    fn apply(&self, blocks: &Blocks, x: &[Row], y: &mut [Row]) {
        blocks.for_each_mut(y, |nodes, y| {
            for (v, y) in nodes.zip(y) {
                let span = self.adj.offsets[v] as usize..self.adj.offsets[v + 1] as usize;
                let near = &self.adj.targets[span.clone()];
                let here = x[v];
                let mut sum = [0.0; B];
                match &self.weights {
                    None => {
                        for &u in near {
                            let there = &x[u as usize];
                            for j in 0..B {
                                sum[j] += here[j] - there[j];
                            }
                        }
                    }
                    Some(w) => {
                        for (&u, &w) in near.iter().zip(&w[span]) {
                            let there = &x[u as usize];
                            for j in 0..B {
                                sum[j] += w * (here[j] - there[j]);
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

    /// `r = b - L x`.
    fn residual(&self, blocks: &Blocks, b: &[Row], x: &[Row], r: &mut [Row]) {
        self.apply(blocks, x, r);
        blocks.for_each_mut(r, |nodes, r| {
            for (r, b) in r.iter_mut().zip(&b[nodes]) {
                (0..B).for_each(|j| r[j] = b[j] - r[j]);
            }
        });
    }
}

/// A `B x B` matrix.
type Small = [[f64; B]; B];

/// `a^T b`, summed by chunks in node order.
fn gram(a: &[Row], b: &[Row]) -> Small {
    let parts: Vec<Small> = a
        .par_chunks(CHUNK)
        .zip(b.par_chunks(CHUNK))
        .map(|(a, b)| {
            let mut sum = [[0.0; B]; B];
            for (a, b) in a.iter().zip(b) {
                for i in 0..B {
                    for j in 0..B {
                        sum[i][j] += a[i] * b[j];
                    }
                }
            }
            sum
        })
        .collect();
    let mut total = [[0.0; B]; B];
    for part in parts {
        for i in 0..B {
            for j in 0..B {
                total[i][j] += part[i][j];
            }
        }
    }
    total
}

/// The mean of each vector.
fn means(x: &[Row]) -> Row {
    let parts: Vec<Row> = x
        .par_chunks(CHUNK)
        .map(|x| {
            let mut sum = [0.0; B];
            for row in x {
                for j in 0..B {
                    sum[j] += row[j];
                }
            }
            sum
        })
        .collect();
    let mut total = [0.0; B];
    for part in parts {
        for j in 0..B {
            total[j] += part[j];
        }
    }
    total.map(|t| t / x.len() as f64)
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
}

/// `S^T S` and `S^T L S` of the basis `S = [x w p]`, `M x M` each.
fn projected(x: &Pair, w: &Pair, p: &Pair) -> (Vec<f64>, Vec<f64>) {
    let part = |c: usize| {
        let at = c * CHUNK..((c + 1) * CHUNK).min(x.v.len());
        let (mut g, mut a) = ([[0.0; M]; M], [[0.0; M]; M]);
        for v in at {
            let row = |a: &[Row], b: &[Row], c: &[Row]| -> [f64; M] {
                let mut out = [0.0; M];
                out[..B].copy_from_slice(&a[v]);
                out[B..2 * B].copy_from_slice(&b[v]);
                out[2 * B..].copy_from_slice(&c[v]);
                out
            };
            let s = row(&x.v, &w.v, &p.v);
            let ls = row(&x.lv, &w.lv, &p.lv);
            for i in 0..M {
                for j in 0..M {
                    g[i][j] += s[i] * s[j];
                    a[i][j] += s[i] * ls[j];
                }
            }
        }
        (g, a)
    };
    let parts: Vec<_> = (0..x.v.len().div_ceil(CHUNK))
        .into_par_iter()
        .map(part)
        .collect();
    let (mut g, mut a) = (vec![0.0; M * M], vec![0.0; M * M]);
    for (pg, pa) in parts {
        for i in 0..M {
            for j in 0..M {
                g[i * M + j] += pg[i][j];
                // Symmetric but for rounding.
                a[i * M + j] += 0.5 * pa[i][j];
                a[j * M + i] += 0.5 * pa[i][j];
            }
        }
    }
    (g, a)
}

/// The Rayleigh-Ritz step: the coefficients over the basis of the `B` lowest
/// eigenvectors of `a` in it (`x`), and of the steps that led there, made
/// orthonormal to them and each other (`p`); `M x B` each, by row.
/// Directions of the basis that depend on the others are dropped.
fn ritz(g: &[f64], a: &[f64]) -> ([Row; M], [Row; M]) {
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
    let (_, y) = symmetric_eigen(white, k);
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
    (cx, cp)
}

/// `x`, `p` = the basis `[x w p]` times `cx`, `cp`, images too.
fn recombine(x: &mut Pair, w: &Pair, p: &mut Pair, cx: &[Row; M], cp: &[Row; M]) {
    let both = [(&mut x.v, &w.v, &mut p.v), (&mut x.lv, &w.lv, &mut p.lv)];
    for (x, w, p) in both {
        x.par_chunks_mut(CHUNK)
            .zip(p.par_chunks_mut(CHUNK))
            .zip(w.par_chunks(CHUNK))
            .for_each(|((x, p), w)| {
                for ((x, p), w) in x.iter_mut().zip(p).zip(w) {
                    let (mut nx, mut np) = ([0.0; B], [0.0; B]);
                    for i in 0..B {
                        for j in 0..B {
                            nx[j] +=
                                x[i] * cx[i][j] + w[i] * cx[B + i][j] + p[i] * cx[2 * B + i][j];
                            np[j] +=
                                x[i] * cp[i][j] + w[i] * cp[B + i][j] + p[i] * cp[2 * B + i][j];
                        }
                    }
                    (*x, *p) = (nx, np);
                }
            });
    }
}

/// Takes from `w` its mean and its parts along `x` and `p`.
fn deflate(w: &mut [Row], x: &[Row], p: &[Row]) {
    let (mean, wx, wp) = (means(w), gram(x, w), gram(p, w));
    w.par_chunks_mut(CHUNK)
        .zip(x.par_chunks(CHUNK))
        .zip(p.par_chunks(CHUNK))
        .for_each(|((w, x), p)| {
            for ((w, x), p) in w.iter_mut().zip(x).zip(p) {
                for j in 0..B {
                    let mut along = mean[j];
                    for i in 0..B {
                        along += x[i] * wx[i][j] + p[i] * wp[i][j];
                    }
                    w[j] -= along;
                }
            }
        });
}

/// The smoother's damping: below 1, what keeps it a contraction on every
/// Laplacian.
const DAMPING: f64 = 2.0 / 3.0;

/// A graph whose coarser one would have more than this share of its nodes is
/// not coarsened further.
const STALLED: f64 = 0.8;

/// The mean degree up to which a graph gets a [`Multigrid`] from the start:
/// grids, roads, trees.
const SPARSE: usize = 8;

/// The iterations any other graph is given to converge without one. A random
/// graph does, and its coarser graphs would be nearly as large as itself.
const PATIENCE: u32 = 100;

/// One level of [`Multigrid`].
struct Level {
    l: Arc<Laplacian>,
    blocks: Blocks,
    /// Each node's node of the next level.
    up: Vec<u32>,
    /// The nodes of each node of the next level: `members[starts[c]..starts[c
    /// + 1]]`, in order.
    starts: Vec<u64>,
    members: Vec<u32>,
    below: Blocks,
    /// Whether the next level is small enough to be visited twice.
    twice: bool,
    /// The residual here, and the right side and the solution there.
    r: Vec<Row>,
    b: Vec<Row>,
    x: Vec<Row>,
}

/// An approximate inverse of the Laplacian by aggregation multigrid: the
/// graph is contracted again and again, each node with its neighbours, and
/// what a level's smoother cannot reach, the slow variation across the graph,
/// is solved for on the level below.
struct Multigrid {
    levels: Vec<Level>,
    /// The coarsest level, and its inverse off the constant vector if it is
    /// small.
    last: Arc<Laplacian>,
    last_blocks: Blocks,
    inverse: Option<Vec<f64>>,
}

impl Multigrid {
    /// `None` when `l` cannot be coarsened.
    fn new(mut l: Arc<Laplacian>) -> Option<Multigrid> {
        let mut levels = Vec::new();
        while l.n() > SMALL {
            let (up, count) = aggregate(&l);
            if count as f64 > STALLED * l.n() as f64 {
                break;
            }
            let (starts, members) = members(&up, count);
            let coarse = contract(&l, &up, &starts, &members);
            let (n, blocks) = (l.n(), Blocks::of_offsets(&l.adj.offsets));
            levels.push(Level {
                blocks,
                below: Blocks::of_offsets(&starts),
                twice: coarse.adj.targets.len() * 2 <= l.adj.targets.len() * 3 / 2,
                l,
                up,
                starts,
                members,
                r: vec![[0.0; B]; n],
                b: vec![[0.0; B]; count],
                x: vec![[0.0; B]; count],
            });
            l = Arc::new(coarse);
        }
        if levels.is_empty() {
            return None;
        }
        Some(Multigrid {
            inverse: (l.n() <= SMALL).then(|| pseudo_inverse(&l)),
            last_blocks: Blocks::of_offsets(&l.adj.offsets),
            last: l,
            levels,
        })
    }

    /// `x` = about the inverse times `b`.
    fn solve(&mut self, b: &[Row], x: &mut [Row]) {
        self.cycle(0, b, x);
    }

    fn cycle(&mut self, at: usize, b: &[Row], x: &mut [Row]) {
        if at == self.levels.len() {
            let n = self.last.n();
            match &self.inverse {
                Some(inverse) => {
                    for (v, x) in x.iter_mut().enumerate() {
                        *x = [0.0; B];
                        for (b, i) in b.iter().zip(&inverse[v * n..]) {
                            (0..B).for_each(|j| x[j] += i * b[j]);
                        }
                    }
                }
                None => jacobi(&self.last, &self.last_blocks, b, x),
            }
            return;
        }
        // Lent for the call, as the levels below are borrowed too.
        let level = &mut self.levels[at];
        let (mut r, mut down, mut found) = (
            std::mem::take(&mut level.r),
            std::mem::take(&mut level.b),
            std::mem::take(&mut level.x),
        );
        let level = &self.levels[at];
        jacobi(&level.l, &level.blocks, b, x);
        level.l.residual(&level.blocks, b, x, &mut r);
        level.below.for_each_mut(&mut down, |nodes, down| {
            for (c, down) in nodes.zip(down) {
                *down = [0.0; B];
                for &v in &level.members[level.starts[c] as usize..level.starts[c + 1] as usize] {
                    (0..B).for_each(|j| down[j] += r[v as usize][j]);
                }
            }
        });
        let twice = level.twice;
        self.cycle(at + 1, &down, &mut found);
        let add = |level: &Level, x: &mut [Row], found: &[Row]| {
            level.blocks.for_each_mut(x, |nodes, x| {
                for (v, x) in nodes.zip(x) {
                    let found = &found[level.up[v] as usize];
                    (0..B).for_each(|j| x[j] += found[j]);
                }
            });
        };
        if twice && at + 1 < self.levels.len() {
            // Once more, on what the first visit left.
            let mut left = vec![[0.0; B]; down.len()];
            let next = &self.levels[at + 1];
            next.l.residual(&next.blocks, &down, &found, &mut left);
            add(&self.levels[at], x, &found);
            self.cycle(at + 1, &left, &mut found);
        }
        let level = &self.levels[at];
        add(level, x, &found);
        level.l.residual(&level.blocks, b, x, &mut r);
        level.blocks.for_each_mut(x, |nodes, x| {
            for (v, x) in nodes.zip(x) {
                let scale = DAMPING / level.l.degree[v];
                (0..B).for_each(|j| x[j] += scale * r[v][j]);
            }
        });
        let level = &mut self.levels[at];
        (level.r, level.b, level.x) = (r, down, found);
    }
}

/// `x = b` over the degrees, damped.
fn jacobi(l: &Laplacian, blocks: &Blocks, b: &[Row], x: &mut [Row]) {
    blocks.for_each_mut(x, |nodes, x| {
        for (v, x) in nodes.zip(x) {
            let scale = DAMPING / l.degree[v];
            (0..B).for_each(|j| x[j] = scale * b[v][j]);
        }
    });
}

/// The same but for the damping, whose only effect there is a scale.
fn jacobi_in_place(l: &Laplacian, x: &mut [Row]) {
    x.par_chunks_mut(CHUNK)
        .zip(l.degree.par_chunks(CHUNK))
        .for_each(|(x, degree)| {
            for (x, d) in x.iter_mut().zip(degree) {
                x.iter_mut().for_each(|x| *x /= d);
            }
        });
}

/// Groups of a node and its neighbours: each node's group, and their number.
/// Taken in node order; a node left over joins the neighbour it is tied to
/// most. Only strong ties count, at least a quarter of the heaviest at both
/// ends.
fn aggregate(l: &Laplacian) -> (Vec<u32>, usize) {
    const NONE: u32 = u32::MAX;
    let n = l.n();
    let span = |v: usize| l.adj.offsets[v] as usize..l.adj.offsets[v + 1] as usize;
    let heaviest: Option<Vec<f64>> = l.weights.as_ref().map(|w| {
        let most = |v: usize| w[span(v)].iter().fold(0.0, |a: f64, &b| a.max(b));
        (0..n).into_par_iter().map(most).collect()
    });
    let strong = |v: usize, k: usize| match (&l.weights, &heaviest) {
        (Some(w), Some(most)) => 4.0 * w[k] >= most[v].max(most[l.adj.targets[k] as usize]),
        _ => true,
    };
    let mut group = vec![NONE; n];
    let mut count = 0u32;
    for v in 0..n {
        let free = group[v] == NONE
            && span(v).all(|k| !strong(v, k) || group[l.adj.targets[k] as usize] == NONE);
        if free {
            group[v] = count;
            for k in span(v).filter(|&k| strong(v, k)) {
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
        for k in span(v) {
            let g = first[l.adj.targets[k] as usize];
            let w = l.weights.as_ref().map_or(1.0, |w| w[k]);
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

/// The graph of the groups: the ties between two add up.
fn contract(l: &Laplacian, group: &[u32], starts: &[u64], members: &[u32]) -> Laplacian {
    let blocks = Blocks::new(starts.len() - 1, |c| starts[c]);
    let ranges: Vec<_> = blocks.ranges().collect();
    let parts: Vec<(Vec<u64>, Vec<u32>, Vec<f64>)> = ranges
        .into_par_iter()
        .map(|groups| {
            let (mut lens, mut targets, mut weights) = (Vec::new(), Vec::new(), Vec::new());
            let mut near: Vec<(u32, f64)> = Vec::new();
            for g in groups {
                near.clear();
                for &v in &members[starts[g] as usize..starts[g + 1] as usize] {
                    let v = v as usize;
                    for k in l.adj.offsets[v] as usize..l.adj.offsets[v + 1] as usize {
                        let other = group[l.adj.targets[k] as usize];
                        if other as usize != g {
                            near.push((other, l.weights.as_ref().map_or(1.0, |w| w[k])));
                        }
                    }
                }
                // Stable, so that the sums have one order.
                near.sort_by_key(|e| e.0);
                near.dedup_by(|later, kept| {
                    let same = later.0 == kept.0;
                    if same {
                        kept.1 += later.1;
                    }
                    same
                });
                lens.push(near.len() as u64);
                targets.extend(near.iter().map(|e| e.0));
                weights.extend(near.iter().map(|e| e.1));
            }
            (lens, targets, weights)
        })
        .collect();
    let mut offsets = vec![0u64];
    let (mut targets, mut weights) = (Vec::new(), Vec::new());
    for (lens, t, w) in parts {
        for len in lens {
            offsets.push(offsets[offsets.len() - 1] + len);
        }
        targets.extend(t);
        weights.extend(w);
    }
    Laplacian::new(UndirectedCsr { offsets, targets }, Some(weights))
}

/// The inverse of a small Laplacian off the constant vector.
fn pseudo_inverse(l: &Laplacian) -> Vec<f64> {
    let n = l.n();
    let (values, vectors) = small_eigen(l);
    let mut inverse = vec![0.0; n * n];
    // The last is the constant vector's.
    for k in 0..n - 1 {
        for i in 0..n {
            for j in 0..n {
                inverse[i * n + j] += vectors[i * n + k] * vectors[j * n + k] / values[k];
            }
        }
    }
    inverse
}

/// A second-lowest eigenpair of one component.
struct Solved {
    value: f64,
    vector: Vec<f64>,
    iterations: u32,
    converged: bool,
}

/// See the module docs. `key(v)` is what node `v`'s start is drawn by.
fn solve(l: &Arc<Laplacian>, params: SpectralParams, key: impl Fn(usize) -> u64 + Sync) -> Solved {
    let n = l.n();
    if n <= SMALL {
        return solve_small(l);
    }
    let seed = params.seed.unwrap_or(DEFAULT_SEED);
    let blocks = Blocks::of_offsets(&l.adj.offsets);
    let (mut x, mut w, mut p) = (Pair::zeros(n), Pair::zeros(n), Pair::zeros(n));
    let zeros = Pair::zeros(n);
    x.v.par_iter_mut().enumerate().for_each(|(v, row)| {
        let mut rng = SplitMix64::keyed(seed, key(v));
        row.iter_mut().for_each(|x| *x = rng.unit() - 0.5);
    });
    deflate(&mut x.v, &zeros.v, &zeros.v);
    l.apply(&blocks, &x.v, &mut x.lv);
    let (g, a) = projected(&x, &zeros, &zeros);
    let (cx, cp) = ritz(&g, &a);
    recombine(&mut x, &zeros, &mut p, &cx, &cp);
    drop(zeros);
    // What rounding leaves of a residual: no step gets below it.
    let floor = 16.0 * f64::EPSILON * l.degree.iter().fold(0.0, |a: f64, &b| a.max(b));
    let (mut iterations, mut fresh) = (0, true);
    let sparse = l.adj.targets.len() <= SPARSE * n;
    let patience = if sparse { 0 } else { PATIENCE };
    let mut multigrid = None;
    loop {
        // The residuals, into `w`, and the first one's length.
        let (values, sizes) = (gram(&x.v, &x.lv), gram(&x.v, &x.v));
        let value = values[0][0] / sizes[0][0];
        let squares: Vec<f64> =
            w.v.par_chunks_mut(CHUNK)
                .zip(x.v.par_chunks(CHUNK))
                .zip(x.lv.par_chunks(CHUNK))
                .map(|((r, x), lx)| {
                    let mut sum = 0.0;
                    for ((r, x), lx) in r.iter_mut().zip(x).zip(lx) {
                        for j in 0..B {
                            r[j] = lx[j] - x[j] * values[j][j] / sizes[j][j];
                        }
                        sum += r[0] * r[0];
                    }
                    sum
                })
                .collect();
        let residual = (squares.iter().sum::<f64>() / sizes[0][0]).sqrt();
        let converged = residual <= (params.tol * value).max(floor);
        // NaN, from a weight that is not finite: no round mends that.
        let stop = converged || iterations >= params.max_iter || residual.is_nan();
        if stop && fresh {
            return Solved {
                value: l.energy(&x.v) / sizes[0][0],
                vector: x.v.iter().map(|row| row[0]).collect(),
                iterations,
                converged,
            };
        }
        if stop {
            // `x.lv` was carried along by recombination: check on the thing
            // itself.
            l.apply(&blocks, &x.v, &mut x.lv);
            fresh = true;
            continue;
        }
        if iterations == patience {
            multigrid = Multigrid::new(Arc::clone(l));
        }
        match &mut multigrid {
            Some(m) => {
                m.solve(&w.v, &mut w.lv);
                std::mem::swap(&mut w.v, &mut w.lv);
            }
            None => jacobi_in_place(l, &mut w.v),
        }
        deflate(&mut w.v, &x.v, &p.v);
        l.apply(&blocks, &w.v, &mut w.lv);
        let (g, a) = projected(&x, &w, &p);
        let (cx, cp) = ritz(&g, &a);
        recombine(&mut x, &w, &mut p, &cx, &cp);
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
    let l = Arc::new(Laplacian::new(adj, weights));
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

    /// A dense graph gets its multigrid late, if it is slow: two cliques of 40
    /// joined by a long path.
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
        assert_eq!(one, on(4));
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
