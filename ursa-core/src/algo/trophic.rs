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
//! the same bits.
//!
//! What is slow for it is a long way that runs both ways, such as a path of ten
//! thousand nodes joined to and fro: a level spreads by a few nodes an
//! iteration. So a component that takes more than [`SLOW`] iterations goes to
//! [`Elimination`], which solves a path, a tree or a narrow strip exactly and
//! leaves less of anything else, and the iterations go on over what is left,
//! with a second level in the preconditioner ([`Coarse`]) for what is slow in a
//! wide grid. One that is well on its way at [`SLOW`] gets as many again first.
//!
//! **When it stops.** `A` has a nonnegative inverse and `b` is at least 1
//! everywhere, so the inverse's row sums are at most the levels, and the error
//! of any `x` is at most its largest residual times the largest level. The
//! solve stops when the largest residual is at most `tol`, so every level is
//! within `tol` times the largest level of its component, or at the rounding
//! error of computing a residual if that is larger.

use super::hierarchy::{node_blocks, Condensation};
use super::trophic_eliminate::{Elimination, Factor, Row, FEW};
use crate::parallel::*;
use crate::topology::{Direction, EdgeMask, Topology};

/// Rows of a component's system swept, multiplied and summed together.
const BLOCK: usize = if cfg!(test) { 8 } else { 1 << 14 };

/// A component not solved in so many iterations goes to [`Elimination`], or in
/// twice as many if it is on course. Most take fewer than 20.
const SLOW: u32 = 100;

/// Nodes to a group of [`Coarse`].
const GROUP: usize = 32;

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
    levels_within(topo, weights, mask, max_iter, tol, SLOW)
}

fn levels_within(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    max_iter: u32,
    tol: f64,
    slow: u32,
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
        let run = solve_or_eliminate(system, max_iter, tol, slow);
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
                let (mut total, mut own, mut outside, mut exit) = (0.0, 0.0, 0.0, 0.0);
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
                        exit += w;
                    }
                });
                block.ends.push(block.columns.len());
                block.scale.push(1.0 / total);
                block.diagonal.push(1.0 - own / total);
                block.known.push(1.0 + outside / total);
                block.exit.push(exit / total);
            }
            block
        });
        let system = System::new(order.len(), rows);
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
    /// The share of a row's weight that is on edges from outside.
    exit: Vec<f64>,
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
    coarse: Option<Coarse>,
}

/// The second level of the preconditioner, for what [`Elimination`] leaves:
/// the error that is about the same over many nodes, which a sweep, passing it
/// on by a node or so, hardly changes. The nodes are put in groups of
/// neighbours, a group's equations added up into one and its levels moved
/// together, and the groups' equations solved exactly.
struct Coarse {
    /// The group of each node.
    of: Vec<u32>,
    /// What each equation is multiplied by before they are added: the weight
    /// into the node, which makes the system of a graph walked both ways
    /// symmetric.
    weight: Vec<f64>,
    groups: usize,
    factor: Factor,
}

impl Coarse {
    /// Of `rows`, equation `v` being taken `total[v]` times.
    fn of(rows: &[Row], total: &[f64]) -> Option<Coarse> {
        // Small groups, or if edges go everywhere and those are too many to
        // eliminate, larger ones.
        [GROUP, 8 * GROUP, rows.len().div_ceil(FEW / 2)]
            .into_iter()
            .find_map(|size| {
                let (of, groups) = groups(rows, size);
                let mut sums: Vec<Row> = (0..groups).map(|_| Row::default()).collect();
                for ((row, &g), &total) in rows.iter().zip(&of).zip(total) {
                    let sum = &mut sums[g as usize];
                    sum.exit += total * row.exit;
                    let others = row.others.iter().map(|&(u, w)| (of[u as usize], total * w));
                    sum.others.extend(others.filter(|o| o.0 != g));
                }
                sums.iter_mut().for_each(|sum| add_up(&mut sum.others));
                Some(Coarse {
                    factor: Factor::of(sums)?,
                    weight: rows.iter().zip(total).map(|(r, t)| r.steps * t).collect(),
                    of,
                    groups,
                })
            })
    }

    /// `out`: the levels, the same over a group, that leave none of `r` when
    /// each group's is added up.
    fn solve(&self, r: &[f64], out: &mut [f64]) {
        let mut sums = vec![0.0; self.groups];
        for ((&g, &w), &r) in self.of.iter().zip(&self.weight).zip(r) {
            sums[g as usize] += w * r;
        }
        self.factor.solve(&mut sums);
        fill(out, |b, out| {
            for (out, &g) in out.iter_mut().zip(&self.of[b * BLOCK..]) {
                *out = sums[g as usize];
            }
        });
    }
}

/// Puts nodes that are near each other in one group, of `size` nodes or, where
/// what is left between others is less, a few more or fewer. Returns each one's
/// group and how many there are.
fn groups(rows: &[Row], size: usize) -> (Vec<u32>, usize) {
    let mut of = vec![UNSEEN; rows.len()];
    let mut groups = 0;
    let mut found = Vec::new();
    for s in 0..rows.len() {
        if of[s] != UNSEEN {
            continue;
        }
        // Breadth first from `s` over the nodes in no group.
        found.clear();
        found.push(s as u32);
        of[s] = groups;
        let mut next = 0;
        let mut beside = UNSEEN;
        while next < found.len() && found.len() < size {
            for &(u, _) in &rows[found[next] as usize].others {
                match of[u as usize] {
                    UNSEEN if found.len() < size => {
                        of[u as usize] = groups;
                        found.push(u);
                    }
                    g if g < groups => beside = g,
                    _ => {}
                }
            }
            next += 1;
        }
        if found.len() < size / 2 && beside != UNSEEN {
            // Too few: to the group beside them.
            found.iter().for_each(|&v| of[v as usize] = beside);
        } else {
            groups += 1;
        }
    }
    (of, groups as usize)
}

/// Makes the entries for one node one.
fn add_up(others: &mut Vec<(u32, f64)>) {
    others.sort_by_key(|o| o.0);
    others.dedup_by(|b, a| {
        let same = a.0 == b.0;
        if same {
            a.1 += b.1;
        }
        same
    });
    others.shrink_to_fit();
}

impl System {
    fn new(n: usize, rows: Vec<Rows>) -> System {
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
        System {
            n,
            rows,
            in_order: across > 8 * back,
            coarse: None,
        }
    }

    /// Its rows one by one, parallel edges as one.
    fn into_rows(self) -> Vec<Row> {
        let mut all = Vec::with_capacity(self.n);
        for block in self.rows {
            let mut from = 0;
            for (i, &end) in block.ends.iter().enumerate() {
                let weight = |k: usize| block.weights.get(k).copied().unwrap_or(1.0);
                let mut others: Vec<(u32, f64)> = (from..end)
                    .map(|k| (block.columns[k], weight(k) * block.scale[i]))
                    .collect();
                add_up(&mut others);
                all.push(Row {
                    others,
                    exit: block.exit[i],
                    known: block.known[i],
                    steps: 1.0,
                });
                from = end;
            }
        }
        all
    }

    /// The system of `rows`, each divided by its steps: every known part is
    /// then at least 1, which the stop rests on (see the module docs).
    fn of_rows(rows: Vec<Row>) -> System {
        let blocks = rows.chunks(BLOCK).map(|rows| {
            let mut block = Rows::default();
            for row in rows {
                block.columns.extend(row.others.iter().map(|o| o.0));
                block.weights.extend(row.others.iter().map(|o| o.1));
                block.ends.push(block.columns.len());
                block.scale.push(1.0 / row.steps);
                block.diagonal.push(row.diagonal() / row.steps);
                block.known.push(row.known / row.steps);
            }
            block
        });
        let blocks = blocks.collect();
        System::new(rows.len(), blocks)
    }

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

    /// A Gauss-Seidel sweep of `A out = r` from zero,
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

    /// The preconditioner: [`System::sweep`], after [`Coarse::solve`] if there
    /// is one. `work` is overwritten.
    fn precondition(&self, r: &[f64], out: &mut [f64], work: &mut [f64]) {
        let Some(coarse) = &self.coarse else {
            return self.sweep(r, out);
        };
        let mut moved = vec![0.0; self.n];
        coarse.solve(r, &mut moved);
        self.multiply(&moved, work);
        fill(work, |b, work| {
            for (work, r) in work.iter_mut().zip(&r[b * BLOCK..]) {
                *work = r - *work;
            }
        });
        self.sweep(work, out);
        add(out, 1.0, &moved);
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

/// [`solve`], and if it gives up, for what [`Elimination`] leaves of the system.
fn solve_or_eliminate(system: System, max_iter: u32, tol: f64, slow: u32) -> Solution {
    let run = solve(&system, max_iter, tol, slow);
    if run.converged || run.iterations >= max_iter {
        return run;
    }
    let first = run.iterations;
    let mut x = run.x;
    let total = system.rows.iter().flat_map(|r| &r.scale).map(|s| 1.0 / s);
    let total: Vec<f64> = total.collect();
    let mut elimination = Elimination::of(system.into_rows());
    let (left, rows) = elimination.rest();
    let (mut iterations, mut converged) = (first, true);
    if !left.is_empty() {
        let total: Vec<f64> = left.iter().map(|&v| total[v as usize]).collect();
        let coarse = Coarse::of(&rows, &total);
        let mut system = System::of_rows(rows);
        system.coarse = coarse;
        let run = solve(&system, max_iter - first, tol, u32::MAX);
        iterations += run.iterations;
        converged = run.converged;
        for (&v, &level) in left.iter().zip(&run.x) {
            x[v as usize] = level;
        }
    }
    elimination.complete(&mut x);
    Solution {
        x,
        iterations,
        converged,
    }
}

/// Solves `system` by BiCGSTAB, preconditioned from the right so the residual
/// it follows is the system's own. See the module docs for the stop. It gives
/// up at `slow` iterations, or if it is on course then, at twice as many.
fn solve(system: &System, max_iter: u32, tol: f64, slow: u32) -> Solution {
    let n = system.n;
    let zeros = || vec![0.0f64; n];
    // The rounding error of a residual: of a sum of a row's numbers, each up
    // to a level.
    let rounding = f64::EPSILON * (4.0 + (system.longest() as f64).sqrt());
    let small = |r: &[f64], x: &[f64]| largest(r) <= tol.max(rounding * largest(x));
    let known: Vec<f64> = system.rows.iter().flat_map(|r| &r.known).copied().collect();
    let (mut x, mut r) = (zeros(), zeros());
    let mut work = if system.coarse.is_some() {
        zeros()
    } else {
        Vec::new()
    };
    system.precondition(&known, &mut x, &mut work);
    drop(known);
    let (mut p, mut v, mut t) = (zeros(), zeros(), zeros());
    let (mut p_swept, mut r_swept) = (zeros(), zeros());
    let mut iterations = 0;
    let mut most = 0.0f64;
    // Whether the residual was well on its way down at `slow` iterations: past
    // half of it on a log scale. If not, or at twice as many, it gives up.
    let (mut on_course, mut give_up) = (false, false);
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
            if iterations < max_iter && !give_up {
                // The same start would end the same way: move on by a sweep,
                // which alone converges, if slowly.
                iterations += 1;
                system.precondition(&r, &mut r_swept, &mut work);
                add(&mut x, 1.0, &r_swept);
                system.residual(&x, &mut r);
            }
            start = largest(&r);
            best.copy_from_slice(&x);
            least = start;
        }
        let converged = small(&r, &x);
        most = most.max(start);
        if converged || give_up || iterations >= max_iter {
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
            system.precondition(&p, &mut p_swept, &mut work);
            system.multiply(&p_swept, &mut v);
            let alpha = rho / dot(&shadow, &v);
            if !alpha.is_finite() || alpha == 0.0 {
                // It has broken down: one plain sweep, and start again.
                system.precondition(&r, &mut r_swept, &mut work);
                add(&mut x, 1.0, &r_swept);
                break;
            }
            add(&mut x, alpha, &p_swept);
            add(&mut r, -alpha, &v);
            if small(&r, &x) {
                break;
            }
            system.precondition(&r, &mut r_swept, &mut work);
            system.multiply(&r_swept, &mut t);
            let omega = dot(&t, &r) / dot(&t, &t);
            if !omega.is_finite() || omega == 0.0 {
                break;
            }
            add(&mut x, omega, &r_swept);
            add(&mut r, -omega, &t);
            let last = std::mem::replace(&mut rho, dot(&shadow, &r));
            let beta = rho / last * (alpha / omega);
            let now = largest(&r);
            most = most.max(now);
            let lost = now > LOST * start;
            if iterations >= slow && !on_course {
                on_course = now * now <= most * tol.max(rounding * largest(&x));
                give_up = !on_course;
            }
            give_up |= iterations >= slow.saturating_mul(2);
            if small(&r, &x)
                || give_up
                || iterations >= max_iter
                || !beta.is_finite()
                || beta == 0.0
                || lost
            {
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

    /// A grid of `rows` rows of `side` nodes walked to and fro, levels climbing
    /// from node 0, which nothing enters.
    fn to_and_fro(side: u32, rows: u32) -> Topology {
        let across = (0..side * rows)
            .filter(|v| v % side + 1 < side)
            .map(|v| (v, v + 1));
        let down = (0..side * (rows - 1)).map(|v| (v, v + side));
        let edges = across.chain(down).flat_map(|(u, v)| [(u, v), (v, u)]);
        let (src, dst) = edges.filter(|e| e.1 != 0).unzip();
        Topology::build((side * rows) as usize, src, dst)
    }

    #[test]
    fn long_ways_both_ways_converge() {
        for n in [1000u32, 3000, 20_000] {
            let run = trophic_levels(&to_and_fro(n, 1), None, None, 1000, 1e-12);
            assert!(run.converged && run.iterations <= SLOW, "{n}");
            // x(v) = v (2 n - 2 - v) + 1.
            for (v, x) in run.levels.iter().enumerate() {
                let want = v as f64 * (2.0 * f64::from(n) - 2.0 - v as f64) + 1.0;
                assert!((x.unwrap() - want).abs() <= 1e-12 * want, "{n} {v}: {x:?}");
            }
        }
        check(&to_and_fro(2000, 5), None, 1e-11);
        check(&to_and_fro(60, 60), None, 1e-11);
    }

    /// Whatever is eliminated, and whatever is left to the solver.
    #[test]
    fn elimination_gives_the_solvers_levels() {
        for seed in 0..60 {
            let n = 20 + 25 * seed;
            let t = random(n, (2 + seed as usize % 3) * n as usize, seed, 1 + seed % 3);
            let w: Vec<f64> = (0..t.n_edges()).map(|e| (e % 5) as f64).collect();
            for w in [None, Some(&w[..])] {
                let want = trophic_levels(&t, w, None, 1000, 1e-13);
                let got = levels_within(&t, w, None, 1000, 1e-13, 0);
                assert!(want.converged && got.converged);
                let most = want.levels.iter().flatten().fold(1.0f64, |m, &x| m.max(x));
                for (a, b) in want.levels.iter().zip(&got.levels) {
                    assert_eq!(a.is_some(), b.is_some());
                    let (a, b) = (a.unwrap_or(0.0), b.unwrap_or(0.0));
                    assert!((a - b).abs() <= 1e-10 * most, "{seed}: {a} {b}");
                }
            }
        }
    }

    /// Paths and grids walked to and fro are slow. Stopped before the end, the
    /// levels are short of it, but never past it or below 0: in the first
    /// iterations, and over what an elimination leaves.
    #[test]
    fn stopped_early_the_levels_are_in_range() {
        let (path, grid) = (to_and_fro(3000, 1), to_and_fro(200, 200));
        // The path's last level, the largest, is (n - 1)^2 + 1.
        let of_path = 2999f64.powi(2) + 1.0;
        // A walk's expected steps to a node are at most the edges times the
        // distance.
        let of_grid = 1.0 + grid.n_edges() as f64 * 398.0;
        for (t, most, max_iter) in [
            (&path, of_path, 5),
            (&path, of_path, 50),
            (&path, of_path, SLOW),
            (&grid, of_grid, SLOW + 1),
            (&grid, of_grid, SLOW + 20),
        ] {
            let run = trophic_levels(t, None, None, max_iter, 1e-12);
            assert!(!run.converged && run.iterations == max_iter, "{max_iter}");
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
