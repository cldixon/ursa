//! Trophic levels (Levine 1980) and trophic incoherence (Johnson et al.
//! 2014): where each node sits in a hierarchy that need not be free of cycles.
//!
//! A node with no in-edge is **basal**, at level 1. Every other node is 1
//! above the mean level of its in-neighbours, each counted by the weight of
//! the row that joins them:
//!
//! ```text
//! x(v) = 1 + sum over rows u -> v of w x(u) / sum over rows u -> v of w
//! ```
//!
//! **Which nodes have a level.** Walk back along in-edges at random, by
//! weight: a level is 1 more than the expected number of steps to a basal
//! node. It is finite exactly when every node the walk can come to has a way
//! back to a basal node. So a node has none (`None` here) when it, or a node
//! before it, is reached from no basal node: a cycle nothing enters, a
//! self-loop on a node with no other in-edge, and all that comes after them.
//! NetworkX refuses a graph with any such node.
//!
//! **The solve** goes through the strong components in topological order
//! ([`Condensation`]), each one's equations needing only levels already known
//! and its own. A component of one node is a mean, so a graph without cycles
//! is solved exactly, in one pass. A larger one is a sparse linear system `A x
//! = b`, solved by BiCGSTAB (van der Vorst 1992) and not by repeating the
//! mean: where few edges enter the component, as in a graph of one large
//! component with a few basal nodes, the walk stays in it for tens of
//! thousands of steps, and repeating the mean needs as many rounds, while that
//! one slow direction costs a Krylov method an iteration or two. The
//! preconditioner is a Gauss-Seidel sweep with the nodes in reverse postorder
//! of a depth-first search, in which most edges run forward: exact where the
//! component is close to having no cycle, a ring for one. The sweep takes
//! [`BLOCK`] nodes at a time and leaves out the edges between two blocks, so
//! the blocks run in parallel and are the same on any thread count; but where
//! those are most of what keeps it from being exact, as in a long ring, it
//! takes all the nodes in order. Sums are added by block too, so the levels are
//! the same bits. What is slow is a long way that runs both ways, such as a
//! path of ten thousand nodes joined to and fro.
//!
//! **When it stops.** `A` has a nonnegative inverse and `b` is at least 1
//! everywhere, so the inverse's row sums are at most the levels, and the error
//! of any `x` is at most its largest residual times the largest level. The
//! solve stops when the largest residual is at most `tol`, so every level is
//! within `tol` times the largest level of its component, or at the rounding
//! error of computing a residual if that is larger.

use super::hierarchy::{node_blocks, Condensation};
use crate::parallel::*;
use crate::topology::{Direction, EdgeMask, Topology};

/// Rows of a component's system swept, multiplied and summed together.
const BLOCK: usize = if cfg!(test) { 8 } else { 1 << 14 };

/// The levels, and how the solve ended.
#[derive(Debug, Clone, PartialEq)]
pub struct TrophicLevels {
    /// One per node, dense order; `None` for a node without one (see the
    /// module docs).
    pub levels: Vec<Option<f64>>,
    /// The most iterations a component took: 0 without cycles.
    pub iterations: u32,
    /// Whether every component got under `tol` within `max_iter`.
    pub converged: bool,
}

/// [`trophic_incoherence`]'s result.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrophicIncoherence {
    /// `None` when there is no edge but self-loops, or a node has no level.
    pub value: Option<f64>,
    /// The nodes without a level.
    pub without_level: usize,
    pub iterations: u32,
    pub converged: bool,
}

/// Each node's trophic level over the edges `mask` keeps (see the module
/// docs). `weights` is indexed by edge row; `None` weighs every row 1. Parallel
/// rows add up, a self-loop is an in-edge like any other, and a row of weight 0
/// is no edge.
pub fn trophic_levels(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    max_iter: u32,
    tol: f64,
) -> TrophicLevels {
    // An edge of weight 0 joins nothing: not in the mean, nor in a component.
    let positive = weights
        .filter(|w| w.contains(&0.0))
        .map(|w| EdgeMask::from_bools(&w.iter().map(|&w| w > 0.0).collect::<Vec<_>>()))
        .map(|p| mask.map_or_else(|| p.clone(), |m| p.intersect(m)));
    let mask = positive.as_ref().or(mask);
    let n = topo.n_nodes();
    let components = Condensation::of(topo, mask);
    // Built before any parallel loop reads them.
    topo.incoming();
    if weights.is_some() || mask.is_some() {
        topo.incoming().edge_ids.get();
        topo.out().edge_ids.get();
    }
    let graph = Graph {
        topo,
        weights,
        mask,
        components: &components,
    };
    // NaN: no level. It carries over to every node after one.
    let mut x = vec![f64::NAN; n];
    let mut local = Vec::new();
    let (mut iterations, mut converged) = (0, true);
    for c in 0..components.len() {
        if let [v] = *components.members(c) {
            x[v as usize] = graph.alone(&x, v);
            continue;
        }
        local.resize(n, UNSEEN);
        let Some((order, system)) = graph.system(&x, c, &mut local) else {
            continue;
        };
        let run = solve(&system, max_iter, tol);
        iterations = iterations.max(run.iterations);
        converged &= run.converged;
        for (&v, &level) in order.iter().zip(&run.x) {
            x[v as usize] = level;
        }
    }
    TrophicLevels {
        levels: x.into_iter().map(|x| (!x.is_nan()).then_some(x)).collect(),
        iterations,
        converged,
    }
}

/// The trophic incoherence of the edges `mask` keeps: the standard deviation,
/// over the edges, of the target's level less the source's. 0 when every edge
/// climbs exactly one level. Self-loops are left out before the levels are
/// found, NetworkX's `cannibalism=False`. Each row is an edge, whatever its
/// weight, which only the levels depend on.
pub fn trophic_incoherence(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    max_iter: u32,
    tol: f64,
) -> TrophicIncoherence {
    let mut keep = Vec::new();
    for u in 0..topo.n_nodes() as u32 {
        if topo.out().any_neighbor(u, |v| v == u) {
            topo.out().for_each_neighbor_row(u, |v, e| {
                if u == v {
                    keep.resize(topo.n_edges(), true);
                    keep[e as usize] = false;
                }
            });
        }
    }
    let no_loops = (!keep.is_empty()).then(|| {
        let no_loops = EdgeMask::from_bools(&keep);
        mask.map_or_else(|| no_loops.clone(), |m| no_loops.intersect(m))
    });
    let mask = no_loops.as_ref().or(mask);
    let run = trophic_levels(topo, weights, mask, max_iter, tol);
    let without_level = run.levels.iter().filter(|x| x.is_none()).count();
    let level = |v: u32| run.levels[v as usize].unwrap_or(f64::NAN);
    if mask.is_some() {
        topo.out().edge_ids.get();
    }
    // The sum of `f` of each edge's climb, and the edges.
    let sum = |f: &(dyn Fn(f64) -> f64 + Sync)| {
        let blocks = node_blocks(topo.n_nodes(), |nodes| {
            let (mut sum, mut edges) = (0.0, 0u64);
            for u in nodes {
                topo.for_each_neighbor(u, Direction::Out, mask, |v| {
                    sum += f(level(v) - level(u));
                    edges += 1;
                });
            }
            (sum, edges)
        });
        blocks
            .iter()
            .fold((0.0, 0), |(a, b), &(x, y)| (a + x, b + y))
    };
    let value = (without_level == 0)
        .then(|| sum(&|climb| climb))
        .filter(|&(_, edges)| edges > 0)
        .map(|(total, edges)| {
            let mean = total / edges as f64;
            let (squares, _) = sum(&|climb| (climb - mean) * (climb - mean));
            (squares / edges as f64).sqrt()
        });
    TrophicIncoherence {
        value,
        without_level,
        iterations: run.iterations,
        converged: run.converged,
    }
}

/// A node not yet given a place in its component's order.
const UNSEEN: u32 = u32::MAX;

struct Graph<'a> {
    topo: &'a Topology,
    weights: Option<&'a [f64]>,
    mask: Option<&'a EdgeMask>,
    components: &'a Condensation,
}

impl Graph<'_> {
    /// `f(u, w)` for each kept row `u -> v` of weight `w`.
    #[inline]
    fn into(&self, v: u32, mut f: impl FnMut(u32, f64)) {
        match self.weights {
            Some(w) => self
                .topo
                .for_each_weighted_neighbor(v, w, Direction::In, self.mask, f),
            None => self
                .topo
                .for_each_neighbor(v, Direction::In, self.mask, |u| f(u, 1.0)),
        }
    }

    /// The level of `v`, a component of its own, from those before it.
    fn alone(&self, x: &[f64], v: u32) -> f64 {
        let (mut own, mut others, mut sum) = (0.0, 0.0, 0.0);
        self.into(v, |u, w| {
            if u == v {
                own += w;
            } else {
                others += w;
                sum += w * x[u as usize];
            }
        });
        if own + others == 0.0 {
            1.0
        } else if others == 0.0 {
            f64::NAN
        } else {
            // x = 1 + (own x + sum) / (own + others).
            (own + others + sum) / others
        }
    }

    /// The equations of component `c`, of several nodes, and its nodes in
    /// their order; `None` if they have no level.
    fn system(&self, x: &[f64], c: usize, local: &mut [u32]) -> Option<(Vec<u32>, System)> {
        let members = self.components.members(c);
        let of = &self.components.of;
        // The nodes an edge enters from outside, and whether from a node
        // with no level.
        let found = blocks(members.len(), |rows| {
            let mut entries = Vec::new();
            let mut undefined = false;
            for &v in &members[rows] {
                let mut entry = false;
                self.into(v, |u, _| {
                    if of[u as usize] != c as u32 {
                        entry = true;
                        undefined |= x[u as usize].is_nan();
                    }
                });
                if entry {
                    entries.push(v);
                }
            }
            (entries, undefined)
        });
        if found.iter().any(|b| b.1) || found.iter().all(|b| b.0.is_empty()) {
            return None;
        }
        let entries = found.into_iter().flat_map(|b| b.0);
        let order = self.reverse_postorder(c, entries, members.len(), local);
        let rows = blocks(order.len(), |rows| {
            let mut block = Rows::default();
            for &v in &order[rows] {
                let (mut total, mut own, mut outside) = (0.0, 0.0, 0.0);
                self.into(v, |u, w| {
                    total += w;
                    if u == v {
                        own += w;
                    } else if of[u as usize] == c as u32 {
                        block.columns.push(local[u as usize]);
                        if self.weights.is_some() {
                            block.weights.push(w);
                        }
                    } else {
                        outside += w * x[u as usize];
                    }
                });
                block.ends.push(block.columns.len());
                block.scale.push(1.0 / total);
                block.diagonal.push(1.0 - own / total);
                block.known.push(1.0 + outside / total);
            }
            block
        });
        // The edges a sweep by blocks leaves out, beside those that any sweep
        // does, which run back in the order.
        let (mut back, mut across) = (0usize, 0usize);
        for (b, block) in rows.iter().enumerate() {
            let mut from = 0;
            for (i, &end) in block.ends.iter().enumerate() {
                for &j in &block.columns[from..end] {
                    back += usize::from(j as usize > b * BLOCK + i);
                    across += usize::from((j as usize) < b * BLOCK);
                }
                from = end;
            }
        }
        let system = System {
            n: order.len(),
            rows,
            in_order: across > 8 * back,
        };
        Some((order, system))
    }

    /// The nodes of component `c`, `len` of them, in reverse postorder of a
    /// depth-first search from `entries`; `local` gets each one's place.
    fn reverse_postorder(
        &self,
        c: usize,
        entries: impl Iterator<Item = u32>,
        len: usize,
        local: &mut [u32],
    ) -> Vec<u32> {
        let out = self.topo.out();
        let mut order = Vec::with_capacity(len);
        let mut stack = Vec::new();
        for s in entries {
            if local[s as usize] != UNSEEN {
                continue;
            }
            local[s as usize] = 0;
            stack.push((s, out.cursor(s)));
            while let Some((u, cursor)) = stack.last_mut() {
                match out.advance(cursor) {
                    None => {
                        order.push(*u);
                        stack.pop();
                    }
                    Some((v, slot)) => {
                        if self.components.of[v as usize] == c as u32
                            && local[v as usize] == UNSEEN
                            && self.mask.is_none_or(|m| m.keep(out.edge_ids[slot]))
                        {
                            local[v as usize] = 0;
                            stack.push((v, out.cursor(v)));
                        }
                    }
                }
            }
        }
        debug_assert_eq!(order.len(), len, "an entry reaches its whole component");
        order.reverse();
        for (i, &v) in order.iter().enumerate() {
            local[v as usize] = i as u32;
        }
        order
    }
}

/// `f` over each block of the rows `0..n`, in block order: in parallel when
/// there is more than one.
fn blocks<T: Send>(n: usize, f: impl Fn(std::ops::Range<usize>) -> T + Sync) -> Vec<T> {
    if n <= BLOCK {
        return vec![f(0..n)];
    }
    (0..n.div_ceil(BLOCK))
        .into_par_iter()
        .map(|b| f(b * BLOCK..((b + 1) * BLOCK).min(n)))
        .collect()
}

/// `f(b, block)` over each block `b` of `out`.
fn fill(out: &mut [f64], f: impl Fn(usize, &mut [f64]) + Sync) {
    if out.len() <= BLOCK {
        return f(0, out);
    }
    out.par_chunks_mut(BLOCK)
        .enumerate()
        .for_each(|(b, block)| f(b, block));
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    let sums = blocks(a.len(), |r| {
        let pairs = a[r.clone()].iter().zip(&b[r]);
        pairs.map(|(x, y)| x * y).sum::<f64>()
    });
    sums.iter().sum()
}

/// The largest absolute value; NaN if one is NaN.
fn largest(a: &[f64]) -> f64 {
    let most = |m: f64, x: f64| if x.abs() <= m { m } else { x.abs() };
    let tops = blocks(a.len(), |r| a[r].iter().copied().fold(0.0, most));
    tops.into_iter().fold(0.0, most)
}

/// A block of a component's rows. Row `i` says `diagonal[i] x[i] - scale[i]
/// (sum of weights[k] x[columns[k]]) = known[i]`, with `k` from the end of the
/// row before to `ends[i]`.
#[derive(Default)]
struct Rows {
    ends: Vec<usize>,
    columns: Vec<u32>,
    /// Empty when every row of the graph weighs 1.
    weights: Vec<f64>,
    scale: Vec<f64>,
    diagonal: Vec<f64>,
    known: Vec<f64>,
}

impl Rows {
    /// The sum of row `i`'s weights times `value` of its columns.
    #[inline(always)]
    fn sum(&self, i: usize, value: impl Fn(usize) -> f64) -> f64 {
        let row = if i == 0 { 0 } else { self.ends[i - 1] }..self.ends[i];
        let columns = &self.columns[row.clone()];
        if self.weights.is_empty() {
            columns.iter().map(|&j| value(j as usize)).sum()
        } else {
            let pairs = columns.iter().zip(&self.weights[row]);
            pairs.map(|(&j, &w)| w * value(j as usize)).sum()
        }
    }
}

/// A strong component's equations.
struct System {
    n: usize,
    /// [`BLOCK`] rows each.
    rows: Vec<Rows>,
    /// Whether to sweep every row in order, not block by block.
    in_order: bool,
}

impl System {
    /// `out = A x`.
    fn multiply(&self, x: &[f64], out: &mut [f64]) {
        fill(out, |b, out| {
            let rows = &self.rows[b];
            for (i, out) in out.iter_mut().enumerate() {
                let sum = rows.sum(i, |j| x[j]);
                *out = rows.diagonal[i] * x[b * BLOCK + i] - rows.scale[i] * sum;
            }
        });
    }

    /// `out = b - A x`.
    fn residual(&self, x: &[f64], out: &mut [f64]) {
        self.multiply(x, out);
        fill(out, |b, out| {
            for (out, known) in out.iter_mut().zip(&self.rows[b].known) {
                *out = known - *out;
            }
        });
    }

    /// The preconditioner: a Gauss-Seidel sweep of `A out = r` from zero,
    /// within each block, or over them all.
    fn sweep(&self, r: &[f64], out: &mut [f64]) {
        if self.in_order {
            for (b, rows) in self.rows.iter().enumerate() {
                for i in 0..rows.ends.len() {
                    let at = b * BLOCK + i;
                    let sum = rows.sum(i, |j| if j < at { out[j] } else { 0.0 });
                    out[at] = (r[at] + rows.scale[i] * sum) / rows.diagonal[i];
                }
            }
            return;
        }
        fill(out, |b, out| {
            let (rows, start) = (&self.rows[b], b * BLOCK);
            for i in 0..out.len() {
                // Only the rows of the block before this one: an earlier
                // block's wrap around to a large number.
                let sum = rows.sum(i, |j| {
                    let j = j.wrapping_sub(start);
                    if j < i {
                        out[j]
                    } else {
                        0.0
                    }
                });
                out[i] = (r[start + i] + rows.scale[i] * sum) / rows.diagonal[i];
            }
        });
    }

    /// The longest row.
    fn longest(&self) -> usize {
        let row = |ends: &[usize]| {
            let first = ends.first().copied().unwrap_or(0);
            ends.windows(2).map(|e| e[1] - e[0]).fold(first, usize::max)
        };
        self.rows.iter().map(|r| row(&r.ends)).max().unwrap_or(0)
    }
}

/// A cycle whose residual has grown this many times over is given up. Some
/// growth on the way down is usual.
const LOST: f64 = 1e4;

struct Solution {
    x: Vec<f64>,
    iterations: u32,
    converged: bool,
}

/// Solves `system` by BiCGSTAB, preconditioned from the right so the residual
/// it follows is the system's own. See the module docs for the stop.
fn solve(system: &System, max_iter: u32, tol: f64) -> Solution {
    let n = system.n;
    let zeros = || vec![0.0f64; n];
    // The rounding error of a residual: of a sum of a row's numbers, each up
    // to a level.
    let rounding = f64::EPSILON * (4.0 + (system.longest() as f64).sqrt());
    let small = |r: &[f64], x: &[f64]| largest(r) <= tol.max(rounding * largest(x));
    let known: Vec<f64> = system.rows.iter().flat_map(|r| &r.known).copied().collect();
    let (mut x, mut r) = (zeros(), zeros());
    system.sweep(&known, &mut x);
    drop(known);
    let (mut p, mut v, mut t) = (zeros(), zeros(), zeros());
    let (mut p_swept, mut r_swept) = (zeros(), zeros());
    let mut iterations = 0;
    // The best levels so far, and their largest residual: a cycle of the
    // method can end with worse ones than it began with.
    let (mut best, mut least) = (Vec::new(), f64::INFINITY);
    loop {
        // The residual as it is, not as the recurrence below has it.
        system.residual(&x, &mut r);
        let mut start = largest(&r);
        if start <= least {
            best.clone_from(&x);
            least = start;
        } else {
            x.copy_from_slice(&best);
            system.residual(&x, &mut r);
            if iterations < max_iter {
                // The same start would end the same way: move on by a sweep,
                // which alone converges, if slowly.
                iterations += 1;
                system.sweep(&r, &mut r_swept);
                add(&mut x, 1.0, &r_swept);
                system.residual(&x, &mut r);
            }
            start = largest(&r);
            best.copy_from_slice(&x);
            least = start;
        }
        let converged = small(&r, &x);
        if converged || iterations >= max_iter {
            return Solution {
                x,
                iterations,
                converged,
            };
        }
        let shadow = r.clone();
        let mut rho = dot(&shadow, &r);
        p.copy_from_slice(&r);
        loop {
            iterations += 1;
            system.sweep(&p, &mut p_swept);
            system.multiply(&p_swept, &mut v);
            let alpha = rho / dot(&shadow, &v);
            if !alpha.is_finite() || alpha == 0.0 {
                // It has broken down: one plain sweep, and start again.
                system.sweep(&r, &mut r_swept);
                add(&mut x, 1.0, &r_swept);
                break;
            }
            add(&mut x, alpha, &p_swept);
            add(&mut r, -alpha, &v);
            if small(&r, &x) {
                break;
            }
            system.sweep(&r, &mut r_swept);
            system.multiply(&r_swept, &mut t);
            let omega = dot(&t, &r) / dot(&t, &t);
            if !omega.is_finite() || omega == 0.0 {
                break;
            }
            add(&mut x, omega, &r_swept);
            add(&mut r, -omega, &t);
            let last = std::mem::replace(&mut rho, dot(&shadow, &r));
            let beta = rho / last * (alpha / omega);
            let lost = largest(&r) > LOST * start;
            if small(&r, &x) || iterations >= max_iter || !beta.is_finite() || beta == 0.0 || lost {
                break;
            }
            fill(&mut p, |b, p| {
                let start = b * BLOCK;
                for (i, p) in p.iter_mut().enumerate() {
                    *p = r[start + i] + beta * (*p - omega * v[start + i]);
                }
            });
        }
    }
}

/// `x += a y`.
fn add(x: &mut [f64], a: f64, y: &[f64]) {
    fill(x, |b, x| {
        let start = b * BLOCK;
        let end = start + x.len();
        for (x, y) in x.iter_mut().zip(&y[start..end]) {
            *x += a * y;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn levels(t: &Topology, w: Option<&[f64]>) -> Vec<Option<f64>> {
        let run = trophic_levels(t, w, None, 1000, 1e-12);
        assert!(run.converged);
        run.levels
    }

    /// The levels satisfy their own equations, to `tol` of the largest.
    fn check(t: &Topology, w: Option<&[f64]>, tol: f64) -> f64 {
        let x = levels(t, w);
        let most = x.iter().flatten().fold(1.0f64, |m, &x| m.max(x));
        for v in 0..t.n_nodes() as u32 {
            let (mut total, mut sum, mut lost) = (0.0, 0.0, false);
            t.incoming().for_each_neighbor_row(v, |u, e| {
                let w = w.map_or(1.0, |w| w[e as usize]);
                total += w;
                match x[u as usize] {
                    Some(x) => sum += w * x,
                    None => lost = true,
                }
            });
            let want = match total {
                0.0 => 1.0,
                _ => 1.0 + sum / total,
            };
            match x[v as usize] {
                Some(x) => assert!((x - want).abs() <= tol * most, "{v}: {x} {want}"),
                None => assert!(lost, "{v} has no level"),
            }
        }
        most
    }

    fn random(n: u64, edges: usize, seed: u64, first: u64) -> Topology {
        let mut state = seed;
        let mut next = move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            state >> 33
        };
        let src = (0..edges).map(|_| (next() % n) as u32).collect();
        // Nothing enters the nodes below `first`.
        let dst = (0..edges).map(|_| (first + next() % (n - first)) as u32);
        Topology::build(n as usize, src, dst.collect())
    }

    #[test]
    fn a_path_with_a_shortcut() {
        // 0 -> 1 -> 2 -> 3 and 0 -> 3; 4 alone.
        let t = Topology::build(5, vec![0, 1, 2, 0], vec![1, 2, 3, 3]);
        let want = [1.0, 2.0, 3.0, 3.0, 1.0];
        assert_eq!(levels(&t, None), want.map(Some));
        let weighted = levels(&t, Some(&[1.0, 1.0, 3.0, 1.0]));
        assert_eq!(weighted[3], Some(3.5));
        // An edge of weight 0 is none.
        let weighted = levels(&t, Some(&[1.0, 0.0, 3.0, 1.0]));
        assert_eq!(weighted[2], Some(1.0));
    }

    #[test]
    fn a_cycle_nothing_enters_has_no_level_nor_what_follows() {
        // 0 <-> 1 -> 2 <- 3 -> 4; 5 -> 5 -> 6; 3 -> 7 -> 7.
        let t = Topology::build(
            8,
            vec![0, 1, 1, 3, 3, 5, 5, 3, 7],
            vec![1, 0, 2, 2, 4, 5, 6, 7, 7],
        );
        let (y, two, three) = (None, Some(2.0), Some(3.0));
        assert_eq!(levels(&t, None), [y, y, y, Some(1.0), two, y, y, three]);
        let r = trophic_incoherence(&t, None, None, 1000, 1e-12);
        // Without the self-loops 5 is basal, and 0, 1 and 2 are still lost.
        assert_eq!((r.value, r.without_level), (None, 3));
    }

    #[test]
    fn a_long_ring_takes_few_iterations() {
        // 0 -> 1 -> ... -> n - 1 -> 1.
        let n = 5000u32;
        let t = Topology::build(n as usize, (0..n).collect(), (1..n).chain([1]).collect());
        let run = trophic_levels(&t, None, None, 1000, 1e-12);
        assert!(run.converged && run.iterations <= 3, "{}", run.iterations);
        // x(1) = 1 + (1 + x(1) + n - 2) / 2.
        assert!((run.levels[1].unwrap() - f64::from(n + 1)).abs() < 1e-6);
    }

    #[test]
    fn random_graphs_satisfy_their_equations() {
        for seed in 0..60 {
            let n = 20 + 7 * seed;
            let t = random(n, 3 * n as usize, seed, 1 + seed % 3);
            check(&t, None, 1e-11);
            let w: Vec<f64> = (0..t.n_edges()).map(|e| (e % 5) as f64).collect();
            check(&t, Some(&w), 1e-11);
        }
    }

    #[test]
    fn one_way_into_a_large_component_converges() {
        // One basal node into 3000 others: levels in the thousands.
        let t = random(3000, 30_000, 9, 1);
        let run = trophic_levels(&t, None, None, 200, 1e-12);
        assert!(run.converged, "{}", run.iterations);
        assert!(check(&t, None, 1e-9) > 1000.0);
        // Told to stop too soon, it says so.
        let run = trophic_levels(&t, None, None, 1, 1e-12);
        assert!(!run.converged && run.iterations == 1);
    }

    /// A path walked to and fro takes thousands of iterations. Stopped before,
    /// the levels are short of the end, but never past it or below 0.
    #[test]
    fn stopped_early_the_levels_are_in_range() {
        let n = 3000u32;
        let src = (0..n - 1).chain(2..n).collect();
        let dst = (1..n).chain(1..n - 1).collect();
        let t = Topology::build(n as usize, src, dst);
        for max_iter in [5, 50, 400] {
            let run = trophic_levels(&t, None, None, max_iter, 1e-12);
            assert!(!run.converged && run.iterations == max_iter);
            // The last node's, the largest, is (n - 1)^2 + 1.
            let most = f64::from(n - 1).powi(2) + 1.0;
            for x in run.levels.iter().flatten() {
                assert!((0.0..=2.0 * most).contains(x), "{max_iter}: {x}");
            }
        }
    }

    #[test]
    fn incoherence_by_hand() {
        // The path with a shortcut climbs 1, 1, 0 and 2.
        let t = Topology::build(4, vec![0, 1, 2, 0, 2], vec![1, 2, 3, 3, 2]);
        let r = trophic_incoherence(&t, None, None, 1000, 1e-12);
        assert_eq!(r.value, Some(0.5f64.sqrt()));
        // No edge, or only a self-loop: none.
        let t = Topology::build(2, vec![0], vec![0]);
        assert_eq!(trophic_incoherence(&t, None, None, 9, 1e-12).value, None);
        let t = Topology::build(0, vec![], vec![]);
        assert_eq!(trophic_incoherence(&t, None, None, 9, 1e-12).value, None);
    }

    #[cfg(feature = "rayon")]
    #[test]
    fn the_same_bits_on_any_thread_count() {
        let t = random(3000, 12_000, 4, 5);
        let w: Vec<f64> = (0..t.n_edges()).map(|e| 0.5 + (e % 7) as f64).collect();
        let run = |threads| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap()
                .install(|| {
                    let x = trophic_levels(&t, Some(&w), None, 1000, 1e-12);
                    let q = trophic_incoherence(&t, Some(&w), None, 1000, 1e-12);
                    (x, q)
                })
        };
        assert_eq!(run(1), run(4));
    }
}
