//! PageRank — a fixpoint, by pull or by propagation blocking.
//!
//! Each iteration, every node sums the rank shares of its *in*-neighbours.
//! Dangling nodes (out-degree 0) would leak rank, so their mass is
//! redistributed uniformly each iteration.
//!
//! **One summation order** (URSA-69, URSA-86). A node's contributions are
//! added by ascending source and, among the parallel edges of one source,
//! by ascending edge row: whatever the layout, the threads or the memory at
//! hand, and whether the edges are all of a graph's or those a mask keeps.
//! So the scores are a function of the kept edges, their weights and the
//! parameters alone: a view over a parent graph scores exactly as the graph
//! built from its kept rows does (with the same node numbering), unweighted
//! or weighted. The edges of one source to one target are in row order in
//! the forward adjacency of every layout (a plain segment is in row order,
//! a compressed one by target and then row), so "by source, then slot" is
//! that order, and it is what each way of running gives:
//!
//! - a graph whose shares fit in cache is pulled over in-neighbours sorted
//!   by source: the kernel's own copy of them on the plain layout
//!   ([`Gathered`]), whose transpose is in row order, and the transpose on
//!   the compressed one, where it is sorted by source and then row;
//! - a larger one is pushed over the forward adjacency by propagation
//!   blocking ([`super::propagation`]), in bounded memory: no random read of
//!   the shares per edge.
//!
//! On the plain layout no run builds or reads the reverse adjacency. The
//! pull over the transpose in its segments' order is kept as
//! [`pagerank_pull`]: over in-segments sorted by source it gives the scores
//! above bit for bit, which is how they are checked.
//!
//! **Weighted** ([`pagerank_weighted`]), a node's rank is split among its
//! out-edges in proportion to their weights: an edge of weight `w` from `v`
//! adds `w * (rank[v] / out_strength[v])`, the division done once per node.
//! `out_strength[v]` is the sum of `v`'s kept out-edges' weights by
//! ascending edge row, on every layout. With every weight 1 that is the
//! unweighted arithmetic, so the scores are [`pagerank`]'s bit for bit.
//! The weights are per edge row; a run reads them by slot, in step with the
//! neighbours, not through the edge ids at every edge of every iteration
//! (URSA-41, see [`super::slot_weights`]).
//!
//! The Rayon parallel sweep over vertex ranges is the shape every fixpoint
//! kernel shares.
//!
//! **Multiplicity:** parallel `(u, v)` edges are kept as distinct CSR slots, so an
//! unweighted run pulls rank once per parallel edge (multiplicity-is-rows) — a
//! multigraph's scores differ from collapsing parallels to one edge.
//!
//! **Isolated nodes** (no kept edge) all hold one value, so a graph with many
//! runs over its linked nodes only and carries the isolated ones as that one
//! value, to the same bits (see [`Isolated`], #326).

use std::borrow::Cow;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use crate::parallel::*;

use super::linked::{add_repeated, Linked, ISOLATED_SHARE};
use super::propagation::{Carried, Pushed, BUDGET};
use super::slot_weights::{slot_mask, slot_weights, SlotMask};
use super::trace::{self, Stopwatch};
use crate::blocks::{for_each_task, Blocks};
use crate::topology::{Adjacency, EdgeMask, Topology};

/// PageRank parameters, as SQL's `pagerank(g, ...)` takes them. The defaults are
/// NetworkX's (`alpha=0.85, max_iter=100, tol=1e-06`). The stop is the
/// field's common one, not NetworkX's: a run has converged once the L1
/// change of an iteration, over scores that sum to 1, is under `tol`, as in
/// cuGraph, graph-tool and the GAP benchmark. NetworkX (and rustworkx) stop
/// under `n * tol`, which loosens as the graph grows; `tol` here bounds the
/// distance left to the fixpoint at about `tol * d / (1 - d)` whatever `n`.
#[derive(Debug, Clone, Copy)]
pub struct PageRankParams {
    pub damping: f64,
    pub max_iter: u32,
    pub tol: f64,
}

impl Default for PageRankParams {
    fn default() -> Self {
        PageRankParams {
            damping: 0.85,
            max_iter: 100,
            tol: 1e-6,
        }
    }
}

/// What a PageRank run gives: the scores, and how it stopped (URSA-132).
#[derive(Debug, Clone, PartialEq)]
pub struct PageRank {
    /// `scores[u]` is the score of dense node `u`.
    pub scores: Vec<f64>,
    /// The iterations run.
    pub iterations: u32,
    /// Whether the last iteration's L1 change was under `tol`: `false`
    /// when the run stopped at `max_iter` (NetworkX raises
    /// `PowerIterationFailedConvergence` there). An empty graph has nothing
    /// to iterate and has converged.
    pub converged: bool,
}

impl PageRank {
    /// The result for a graph of no nodes.
    pub(super) fn empty() -> PageRank {
        PageRank {
            scores: Vec::new(),
            iterations: 0,
            converged: true,
        }
    }
}

/// The node count of one [`l1_delta`] chunk.
const DELTA_CHUNK: usize = 8192;

/// Deterministic L1 delta `Σ |a[i] - b[i]|`. Rayon's default `sum()` reduces in a
/// work-stealing-dependent order, so its result varies at the ULP level run to
/// run — which can flip `delta < tol` near threshold and change the iteration
/// count (and thus the output). Fixed-size chunks summed sequentially and combined
/// in order give the same value every run at any thread count, while staying
/// parallel across chunks.
pub(super) fn l1_delta(a: &[f64], b: &[f64]) -> f64 {
    a.par_chunks(DELTA_CHUNK)
        .zip(b.par_chunks(DELTA_CHUNK))
        .map(|(ac, bc)| ac.iter().zip(bc).map(|(x, y)| (x - y).abs()).sum::<f64>())
        .collect::<Vec<f64>>()
        .iter()
        .sum()
}

/// The empty `f64` sum, which every `sum()` starts from.
pub(super) fn empty_sum() -> f64 {
    std::iter::empty::<f64>().sum()
}

/// The isolated nodes of a compact PageRank run (#326), and how they enter its
/// two sums.
///
/// An isolated node has no in-edge, so it pulls nothing, and no out-edge, so
/// it is dangling. Every iteration therefore sets it to exactly
/// `base + d · 0.0 = base`, the same for every isolated node: at iteration `t`
/// each holds `r_t`, with `r_0 = 1/n` and `r_(t+1) = base_t`, where
///
/// ```text
/// base_t = (1 - d)/n + d · (D_t + k · r_t)/n
/// ```
///
/// `n` counts every node, `k` the isolated ones and `D_t` the rank on the
/// linked dangling nodes: an isolated node's score is its teleport share plus
/// its share of the dangling mass, its own included. So the kernel keeps one
/// `r_t` for all of them. To give the full computation's bits, it adds their
/// rank into the dangling mass, and their `|r_(t+1) - r_t|` into the L1 delta,
/// at the positions the full computation adds them, a run of equal values at
/// a time ([`add_repeated`]).
struct Isolated<'a> {
    linked: &'a Linked,
    /// The isolated nodes just before each linked dangling node in node order,
    /// since the previous one; then the count after the last.
    gaps: Vec<u64>,
    tail: u64,
    /// For each [`l1_delta`] chunk of the full node order, the compact range of
    /// its linked nodes.
    chunks: Vec<(usize, usize)>,
}

impl<'a> Isolated<'a> {
    fn new(linked: &'a Linked, dangling: &[usize]) -> Self {
        let nodes = linked.nodes();
        // The isolated nodes below compact node c: its node id less c.
        let before = |c: usize| (nodes[c] as usize - c) as u64;
        let mut prev = 0u64;
        let gaps = dangling
            .iter()
            .map(|&c| {
                let b = before(c);
                b - std::mem::replace(&mut prev, b)
            })
            .collect();
        let tail = linked.n_isolated() as u64 - prev;
        let n = linked.n();
        let chunks = (0..n.div_ceil(DELTA_CHUNK))
            .map(|i| {
                let lo = i * DELTA_CHUNK;
                let hi = (lo + DELTA_CHUNK).min(n);
                (
                    nodes.partition_point(|&v| (v as usize) < lo),
                    nodes.partition_point(|&v| (v as usize) < hi),
                )
            })
            .collect();
        Isolated {
            linked,
            gaps,
            tail,
            chunks,
        }
    }

    /// The full computation's dangling mass: the dangling nodes' rank summed
    /// in node order, the isolated ones holding `iso` each.
    fn dangling_mass(&self, dangling: &[usize], rank: &[f64], iso: f64) -> f64 {
        let mut s = empty_sum();
        for (&c, &gap) in dangling.iter().zip(&self.gaps) {
            s = add_repeated(s, iso, gap);
            s += rank[c];
        }
        add_repeated(s, iso, self.tail)
    }

    /// The full computation's [`l1_delta`] of `next` from `rank`, the
    /// isolated nodes differing by `iso_delta` each.
    fn l1_delta(&self, next: &[f64], rank: &[f64], iso_delta: f64) -> f64 {
        let nodes = self.linked.nodes();
        let n = self.linked.n();
        self.chunks
            .par_iter()
            .enumerate()
            .map(|(i, &(clo, chi))| {
                let mut cursor = i * DELTA_CHUNK;
                let hi = (cursor + DELTA_CHUNK).min(n);
                let mut s = empty_sum();
                for c in clo..chi {
                    let v = nodes[c] as usize;
                    s = add_repeated(s, iso_delta, (v - cursor) as u64);
                    s += (next[c] - rank[c]).abs();
                    cursor = v + 1;
                }
                add_repeated(s, iso_delta, (hi - cursor) as u64)
            })
            .collect::<Vec<f64>>()
            .iter()
            .sum()
    }
}

/// What each (compact) node's rank is divided by before it goes along its
/// kept out-edges: their count, or weighted the sum of their weights.
pub(super) enum Split {
    Degrees(Vec<u32>),
    Strengths(Vec<f64>),
}

impl Split {
    /// The nodes that push nothing, ascending: no kept out-edge, or
    /// weighted no out-strength.
    fn dangling(&self) -> Vec<usize> {
        match self {
            Split::Degrees(deg) => (0..deg.len()).filter(|&u| deg[u] == 0).collect(),
            Split::Strengths(s) => (0..s.len()).filter(|&u| s[u] <= 0.0).collect(),
        }
    }
}

/// The PageRank fixpoint, shared by the pushed, pulled and weighted kernels.
///
/// `dangling` lists the zero-out-degree (or zero-out-strength) nodes, whose rank is
/// redistributed uniformly each iteration. `sweep(rank, base, next)` sets every
/// `next[u]` to `base + d * contrib`, `contrib` being node `u`'s sum over its
/// in-edges of each in-neighbour's rank share — the only part that differs
/// between the variants (see [`pull`] and [`Pushed`]). Everything else (the
/// uniform init, the deterministic L1 convergence check, the buffer swap, and
/// the early break) lives here once, so the kernels iterate through
/// byte-identical float operations.
///
/// Each iteration first computes every node's share, `rank[v] / deg[v]` or
/// `rank[v] / strength[v]` as `split` says (0 for a dangling node), and hands
/// `sweep` those shares: one division per node, not one per in-edge with a
/// second random gather into `deg`.
///
/// With `linked`, the run is compact (#326): every per-node vector, `dangling`
/// and `sweep`'s nodes are over the linked nodes, `n` still counts every
/// node, and the isolated ones are carried as one value (see [`Isolated`]).
/// The result is per node, the isolated ones filled in, and bit for bit the
/// full computation's.
///
/// The run stops once an iteration's L1 change is under `tol` (see
/// [`PageRankParams`]), or after `max_iter` iterations; the result says
/// which.
fn power_iterate(
    n: usize,
    linked: Option<&Linked>,
    params: PageRankParams,
    dangling: &[usize],
    split: &Split,
    mut sweep: impl FnMut(&[f64], f64, &mut [f64]),
) -> PageRank {
    let nf = n as f64;
    let threshold = params.tol;
    let d = params.damping;
    let isolated = linked.map(|l| Isolated::new(l, dangling));
    let width = linked.map_or(n, Linked::len);

    let mut rank = vec![1.0 / nf; width];
    let mut next = vec![0.0f64; width];
    let mut share = vec![0.0f64; width];
    // Every isolated node's rank (see `Isolated`).
    let mut iso_rank = 1.0 / nf;

    // How many iterations ran and why they stopped, said to a host that asks
    // (`trace`): a time per iteration cannot be told without the count.
    let clock = Stopwatch::start();
    let (mut iterations, mut last_delta) = (0u32, f64::NAN);

    for _iter in 0..params.max_iter {
        // Rank stranded on dangling nodes, spread uniformly to everyone. Summed over
        // this fixed ascending-index list (a parallel filter-sum is not deterministic).
        let dangling_mass: f64 = match &isolated {
            None => dangling.iter().map(|&u| rank[u]).sum(),
            Some(iso) => iso.dangling_mass(dangling, &rank, iso_rank),
        };
        let base = (1.0 - d) / nf + d * dangling_mass / nf;

        match split {
            Split::Degrees(deg) => {
                share.par_iter_mut().enumerate().for_each(|(v, slot)| {
                    *slot = if deg[v] > 0 {
                        rank[v] / deg[v] as f64
                    } else {
                        0.0
                    };
                });
            }
            Split::Strengths(strength) => {
                share.par_iter_mut().enumerate().for_each(|(v, slot)| {
                    *slot = if strength[v] > 0.0 {
                        rank[v] / strength[v]
                    } else {
                        0.0
                    };
                });
            }
        }
        sweep(&share, base, &mut next);
        // An isolated node pulls nothing: its accumulator stays at 0.0.
        let iso_next = base + d * 0.0;

        let delta = match &isolated {
            None => l1_delta(&next, &rank),
            Some(iso) => iso.l1_delta(&next, &rank, (iso_next - iso_rank).abs()),
        };

        std::mem::swap(&mut rank, &mut next);
        iso_rank = iso_next;
        (iterations, last_delta) = (iterations + 1, delta);
        if delta < threshold {
            break;
        }
    }
    let converged = last_delta < threshold;
    trace::say(|| {
        let secs = clock.secs();
        let why = match converged {
            true => format!("converged: change {last_delta:.3e} is under tol, {threshold:.3e}"),
            false => format!("stopped at max_iter; last change {last_delta:.3e}"),
        };
        format!(
            "pagerank: {iterations} iterations in {secs:.2} s ({:.3} s each; {why})",
            secs / f64::from(iterations.max(1))
        )
    });

    let scores = match linked {
        None => rank,
        Some(l) => l.expand(&rank, |_| iso_rank),
    };
    PageRank {
        scores,
        iterations,
        converged,
    }
}

/// [`power_iterate`]'s sweep by pull: `contrib(u, rank)` is node `u`'s sum
/// over its in-edges, in its in-segment's order.
///
/// `blocks` cuts the (compact) nodes by in-degree: after the in-degree
/// relabel (#541) the heavy nodes are contiguous, and a split by node count
/// gave one thread most of the edges. Each node's sum is the same in any
/// block.
pub(super) fn pull<'a>(
    blocks: &'a Blocks,
    d: f64,
    contrib: impl Fn(usize, &[f64]) -> f64 + Sync + 'a,
) -> impl FnMut(&[f64], f64, &mut [f64]) + 'a {
    move |pulled, base, next| {
        blocks.for_each_mut(next, |nodes, slots| {
            for (u, slot) in nodes.zip(slots) {
                *slot = base + d * contrib(u, pulled);
            }
        });
    }
}

/// The linked nodes a pull over the transpose runs over, when enough are
/// isolated to be worth it (see [`Linked::worth_it`]). The transpose is built
/// first: unmasked, the linked nodes are then read off the offsets.
fn linked_nodes(topo: &Topology, mask: Option<&EdgeMask>) -> Option<Linked> {
    topo.incoming();
    let linked = Linked::of(topo, mask);
    linked.worth_it().then_some(linked)
}

/// [`power_iterate`]'s blocks: the (compact) nodes by in-degree, read off
/// the transpose's offsets (a compact node's slots start where its node's
/// do, and a node's slots are pulled whether or not the mask keeps them).
fn pull_blocks(topo: &Topology, linked: Option<&Linked>) -> Blocks {
    let offsets = &topo.incoming().offsets;
    match linked {
        None => Blocks::of_offsets(offsets),
        Some(l) => {
            let nodes = l.nodes();
            let end = offsets[topo.n_nodes()];
            Blocks::new(nodes.len(), |c| {
                nodes.get(c).map_or(end, |&v| offsets[v as usize])
            })
        }
    }
}

/// Whether a compact run over `linked` reads its in-neighbours from a copy of
/// the transpose's targets as compact ids, 4 bytes per edge, rather than
/// looking each one up per iteration (a random read of the rank directory per
/// edge, several times slower than the pull itself). The copy is made when it
/// costs less than the isolated nodes' share of the per-node vectors it saves.
///
/// A compressed transpose (#173) is never copied: the copy would undo what
/// compressing it saved.
fn copies_sources(topo: &Topology, linked: &Linked) -> bool {
    !topo.incoming().is_packed() && topo.n_edges() <= 9 * linked.n_isolated()
}

/// The transpose's targets as compact ids, slot for slot (a slot of an edge
/// to a node that is not linked, masked out, holds a number never read), and
/// each compact node's slots, so a pull reads neither the rank directory nor
/// the transpose's offsets, scattered over every node.
struct Sources {
    spans: Vec<(usize, usize)>,
    targets: Vec<u32>,
}

impl Sources {
    fn new(inc: &Adjacency, linked: &Linked) -> Self {
        let spans = linked
            .nodes()
            .iter()
            .map(|&v| {
                let v = v as usize;
                (inc.offsets[v] as usize, inc.offsets[v + 1] as usize)
            })
            .collect();
        let targets = inc.targets.par_iter().map(|&v| linked.compact(v)).collect();
        Sources { spans, targets }
    }
}

/// The in-neighbours of compact node `c` (node `u`) and, if `rows`, their
/// edge rows (else none: the edge ids are then never built, #170): as
/// compact ids from `sources`, or else as the transpose holds them.
fn pulled_from<'a>(
    inc: &'a Adjacency,
    sources: Option<&'a Sources>,
    c: usize,
    u: u32,
    rows: bool,
) -> (&'a [u32], &'a [u32]) {
    match (sources, rows) {
        (Some(s), rows) => {
            let (lo, hi) = s.spans[c];
            let ids: &[u32] = if rows { &inc.edge_ids[lo..hi] } else { &[] };
            (&s.targets[lo..hi], ids)
        }
        (None, true) => (inc.plain_neighbors(u), inc.edge_ids(u)),
        (None, false) => (inc.plain_neighbors(u), &[]),
    }
}

/// The sum of `share(v)` over the in-neighbours `v` of node `u` in the
/// compressed transpose `inc` (#173) along the edges `keep` keeps, in its
/// (sorted) slot order. `keep` is by `inc`'s slots, read in step with the
/// in-neighbours (URSA-41).
#[inline]
fn pull_packed(
    inc: &Adjacency,
    u: u32,
    keep: Option<&SlotMask>,
    share: impl Fn(u32) -> f64,
) -> f64 {
    let mut acc = 0.0;
    match keep {
        None => inc.for_each_neighbor(u, |v| acc += share(v)),
        Some(keep) => {
            let mut k = inc.offsets[u as usize] as usize;
            inc.for_each_neighbor(u, |v| {
                if keep.keep(k) {
                    acc += share(v);
                }
                k += 1;
            });
        }
    }
    acc
}

/// What an edge of weight `w` adds from a source whose share is `share`.
///
/// A source with no out-strength to split by (zero, or not a number because
/// one of its weights is not) has share 0 and adds nothing, whatever the
/// edge's weight: `NaN * 0.0` would be NaN, and one such edge would turn
/// every score into NaN. Adding 0.0 leaves a sum as skipping the edge does.
#[inline(always)]
pub(crate) fn weighted(w: f64, share: f64) -> f64 {
    if share == 0.0 {
        0.0
    } else {
        w * share
    }
}

/// Dense PageRank vector (`scores[u]` is the score of dense node `u`) and how
/// the run stopped. Scores sum to ~1.0 (up to dangling redistribution and
/// early convergence).
///
/// Every node's shares are added by ascending source (URSA-69, URSA-86):
/// one summation order on every graph, so the scores do not depend on the
/// layout, on whether the transpose happens to be built, or on the machine,
/// and a masked run gives the scores of the graph built from the rows the
/// mask keeps (see [`run`] for how).
pub fn pagerank(topo: &Topology, mask: Option<&EdgeMask>, params: PageRankParams) -> PageRank {
    run(topo, mask, None, params, BUDGET)
}

/// Unmasked [`pagerank`] by pull over the transpose, which it builds: the
/// kernel before URSA-69. Each node's shares are added in its in-segment's
/// order, so over in-segments sorted by source (the compressed layout, or
/// [`Topology::with_sorted_segments`]) the scores are [`pagerank`]'s bit for
/// bit. Kept as the reference the push is checked against.
#[doc(hidden)]
pub fn pagerank_pull(topo: &Topology, params: PageRankParams) -> PageRank {
    if topo.n_nodes() == 0 {
        return PageRank::empty();
    }
    let linked = linked_nodes(topo, None);
    let copy = linked.as_ref().is_some_and(|l| copies_sources(topo, l));
    pagerank_over(topo, None, params, linked.as_ref(), copy)
}

/// The most (compact) nodes an unmasked run pulls over: their shares
/// (32 MiB) then fit a server's cache, where a random read per edge costs
/// less than binning the edge and summing it. Measured on 4 cores sharing a
/// 260 MiB cache (`examples/pagerank_blocking.rs`), seconds per iteration,
/// sorted pull against push: 0.010 to 0.015 against 0.024 to 0.031 on 16M
/// edges over 0.6M nodes; 0.055 to 0.070 against 0.107 to 0.128 on 64M over
/// 2.4M; 0.093 to 0.097 against 0.101 to 0.107 on 64M uniform edges over
/// 4.2M. Above it the push is level or ahead and holds less: 0.31 against
/// 0.35 on 128M uniform edges over 16.8M nodes, and on 256M over 67M, where
/// the shares leave that cache, the push takes 0.87 to 0.89 against 1.32 to
/// 1.35 for a pull over the transpose.
const PULL_NODES: usize = 1 << 22;

/// The fewest bytes of bin buffers a push is given, and the bytes per
/// (compact) node it is given above that, up to the budget: every chunk
/// loads all the sums again, so a chunk should hold more than an edge per
/// node, and more buys nothing. Measured (best of a few runs on a busy
/// machine) on 256M edges over 67M nodes: an iteration takes 1.6 s with 1 or
/// 2 GiB, 2.0 s with 256 MiB, 2.3 s with 64 MiB; on 128M edges over 8.4M
/// nodes it takes the same from 16 MiB to 2 GiB.
const MIN_BUDGET: usize = 64 << 20;
const BUDGET_PER_NODE: usize = 16;

/// The bytes of bin buffers a push over `width` (compact) nodes is given out
/// of `budget`.
pub(super) fn push_budget(width: usize, budget: usize) -> usize {
    budget.min((BUDGET_PER_NODE * width).max(MIN_BUDGET))
}

/// Unmasked [`pagerank`] within `budget` bytes of working memory beside the
/// per-node vectors, rather than the default [`BUDGET`]: the scores are the
/// same bits at any budget, which the tests check down to one edge per
/// chunk (see [`run`]).
#[doc(hidden)]
pub fn pagerank_with_budget(topo: &Topology, params: PageRankParams, budget: usize) -> PageRank {
    run(topo, None, None, params, budget)
}

/// PageRank over the edges `mask` keeps (`None`: all), weighted by `weights`
/// per edge row when given, within `budget` bytes of working memory beside
/// the per-node vectors and the edges' own columns (see [`Kept`]).
///
/// Every path adds a node's contributions by ascending source and then edge
/// row, so which one runs changes no bit, and may depend on the budget:
///
/// - **Small** (at most [`PULL_NODES`] nodes, and their in-neighbours fit
///   the budget at 4 bytes per kept edge, 12 weighted): a pull over
///   in-neighbours sorted by source. On the plain layout, whose transpose is
///   in row order, they are the kernel's own copy, made from the forward
///   adjacency for the run ([`Gathered`]): no transpose is built or read,
///   there or not. On the compressed layout they are the transpose, sorted
///   as it is.
/// - **Otherwise**: propagation blocking, in chunks of the budget, or less
///   when the nodes are few ([`BUDGET_PER_NODE`]): no transpose either.
fn run(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    weights: Option<&[f64]>,
    params: PageRankParams,
    budget: usize,
) -> PageRank {
    let (n, m) = (topo.n_nodes(), topo.n_edges());
    if n == 0 {
        return PageRank::empty();
    }
    let edges = mask.map_or(m, EdgeMask::n_kept);
    let fits = |width: usize| Gathered::fits(width, edges, weights.is_some(), budget);
    if topo.is_compressed() && fits(n) {
        let linked = linked_nodes(topo, mask);
        let linked = linked.as_ref();
        return match weights {
            None => pagerank_over(topo, mask, params, linked, false),
            Some(w) => pagerank_weighted_over(topo, w, mask, params, linked),
        };
    }
    let linked = match mask {
        None => pushed_linked_nodes(topo),
        Some(_) => Some(Linked::of(topo, mask)).filter(Linked::worth_it),
    };
    let linked = linked.as_ref();
    let width = linked.map_or(n, Linked::len);
    if !topo.is_compressed() && fits(width) {
        let kept = Kept::new(topo.out(), mask, weights, false);
        return pagerank_gathered(topo, &kept, params, linked);
    }
    let kept = Kept::new(topo.out(), mask, weights, true);
    pagerank_pushed(topo, &kept, params, linked, push_budget(width, budget))
}

/// The edges a run keeps and their weights, by the forward adjacency's
/// slots (URSA-86, URSA-41): what [`Gathered`] and the push read beside the
/// targets.
///
/// A mask is copied into slot order, a bit per edge. Weights are copied
/// into slot order (8 bytes per edge, for the run) only for a push, which
/// reads them every iteration; a run that pulls reads each weight twice,
/// through the slots' rows, while it sets up, and carries them in
/// [`Gathered`]. Rows grouped by source are in slot order as they are, and
/// nothing is copied.
pub(super) struct Kept<'a> {
    keep: Option<SlotMask<'a>>,
    pub(super) weights: Option<Weights<'a>>,
}

/// A weighted run's weights.
pub(super) struct Weights<'a> {
    /// One per edge row.
    rows: &'a [f64],
    /// Each slot's row, unless slot `k` is row `k`.
    ids: Option<&'a [u32]>,
    /// One per slot, when they are in slot order or were copied into it.
    slots: Option<Cow<'a, [f64]>>,
}

impl<'a> Kept<'a> {
    /// Every edge, unweighted.
    #[cfg(test)]
    fn all() -> Kept<'static> {
        Kept {
            keep: None,
            weights: None,
        }
    }

    /// The edges of `out` that `mask` keeps, weighted by `weights` per row.
    /// `each_iteration` says the weights are read every iteration, so are
    /// copied into slot order.
    pub(super) fn new(
        out: &'a Adjacency,
        mask: Option<&'a EdgeMask>,
        weights: Option<&'a [f64]>,
        each_iteration: bool,
    ) -> Kept<'a> {
        let weights = weights.map(|rows| {
            let ids = (!out.edge_ids.is_identity()).then(|| &out.edge_ids[..]);
            let slots = (ids.is_none() || each_iteration).then(|| slot_weights(out, rows));
            Weights { rows, ids, slots }
        });
        Kept {
            keep: mask.map(|m| slot_mask(out, m)),
            weights,
        }
    }

    /// Whether the run reads slot `k`.
    #[inline(always)]
    pub(super) fn keeps(&self, k: usize) -> bool {
        self.keep.as_ref().is_none_or(|keep| keep.keep(k))
    }

    /// `f(c, k, t)` for every kept slot `k` of the (compact) sources
    /// `sources` in the adjacency `out`, in order: `c` its source and
    /// `t` its target's place among the (compact) nodes. A target is looked
    /// up only where its slot is kept: a masked-out edge can go to a node
    /// that is not linked.
    #[inline(always)]
    fn slots(
        &self,
        out: &Adjacency,
        linked: Option<&Linked>,
        sources: std::ops::Range<usize>,
        mut f: impl FnMut(usize, usize, usize),
    ) {
        let at = |t: u32| linked.map_or(t as usize, |l| l.compact(t) as usize);
        for c in sources {
            let u = linked.map_or(c as u32, |l| l.nodes()[c]);
            let lo = out.offsets[u as usize] as usize;
            if out.is_packed() {
                let mut k = lo;
                out.for_each_neighbor(u, |t| {
                    if self.keeps(k) {
                        f(c, k, at(t));
                    }
                    k += 1;
                });
                continue;
            }
            match &self.keep {
                None => {
                    for (i, &t) in out.plain_neighbors(u).iter().enumerate() {
                        f(c, lo + i, at(t));
                    }
                }
                Some(keep) => {
                    for (i, &t) in out.plain_neighbors(u).iter().enumerate() {
                        if keep.keep(lo + i) {
                            f(c, lo + i, at(t));
                        }
                    }
                }
            }
        }
    }

    /// What the push reads: the mask and the weights in slot order.
    pub(super) fn carried(&self) -> Carried<'_> {
        Carried {
            keep: self.keep.as_ref(),
            weights: self.weights.as_ref().map(|w| {
                let slots = w.slots.as_deref();
                slots.expect("a push's weights are in slot order")
            }),
            strengths: None,
        }
    }

    /// What the (compact) nodes' ranks are divided by: the kept out-edges
    /// of each counted, or weighted their weights summed.
    pub(super) fn split(&self, out: &Adjacency, linked: Option<&Linked>) -> Split {
        let width = linked.map_or(out.offsets.len() - 1, Linked::len);
        let span = |c: usize| {
            let u = linked.map_or(c, |l| l.nodes()[c] as usize);
            (out.offsets[u] as usize, out.offsets[u + 1] as usize)
        };
        let nodes = (0..width).into_par_iter();
        match (&self.weights, &self.keep) {
            (Some(w), _) => Split::Strengths(
                nodes
                    .map_init(Vec::new, |buf, c| {
                        let (lo, hi) = span(c);
                        w.strength(buf, lo, hi, |k| self.keeps(k))
                    })
                    .collect(),
            ),
            (None, Some(keep)) => Split::Degrees(
                nodes
                    .map(|c| {
                        let (lo, hi) = span(c);
                        keep.count(lo, hi) as u32
                    })
                    .collect(),
            ),
            (None, None) => Split::Degrees(
                nodes
                    .map(|c| {
                        let (lo, hi) = span(c);
                        (hi - lo) as u32
                    })
                    .collect(),
            ),
        }
    }
}

impl Weights<'_> {
    /// The weight of slot `k`.
    #[inline(always)]
    pub(super) fn at(&self, k: usize) -> f64 {
        match (&self.slots, self.ids) {
            (Some(slots), _) => slots[k],
            (None, Some(ids)) => self.rows[ids[k] as usize],
            (None, None) => self.rows[k],
        }
    }

    /// A node's out-strength: the weights of those of its slots `lo..hi`
    /// that `keeps` keeps, summed by ascending edge row.
    ///
    /// That is slot order on the plain layout, whose segments are in row
    /// order. A segment sorted by target (the compressed layout) is summed
    /// through `buf`, by row: the sum does not depend on the layout, and a
    /// view's is the sum the graph of its kept rows gives.
    fn strength(
        &self,
        buf: &mut Vec<(u32, f64)>,
        lo: usize,
        hi: usize,
        keeps: impl Fn(usize) -> bool,
    ) -> f64 {
        let slots = (lo..hi).filter(|&k| keeps(k));
        match self.ids {
            Some(ids) if !ids[lo..hi].is_sorted() => {
                buf.clear();
                buf.extend(slots.map(|k| (ids[k], self.rows[ids[k] as usize])));
                buf.sort_unstable_by_key(|&(row, _)| row);
                buf.iter().map(|&(_, w)| w).sum()
            }
            _ => slots.map(|k| self.at(k)).sum(),
        }
    }
}

/// [`linked_nodes`] for a run that builds no transpose. Only a node with no
/// out-edge can be isolated, so when those are too few to be worth a compact
/// run, the pass over the edges that finds the linked nodes is skipped.
pub(super) fn pushed_linked_nodes(topo: &Topology) -> Option<Linked> {
    let (n, out) = (topo.n_nodes(), topo.out());
    let sinks = (0..n as u32)
        .into_par_iter()
        .filter(|&u| out.degree(u) == 0)
        .count();
    if sinks * ISOLATED_SHARE < n {
        return None;
    }
    let linked = Linked::of(topo, None);
    linked.worth_it().then_some(linked)
}

/// [`pagerank`] over `kept` by propagation blocking, compact over `linked`
/// when given: [`power_iterate`]'s arithmetic, each node's contributions
/// added by ascending source, then slot.
fn pagerank_pushed(
    topo: &Topology,
    kept: &Kept,
    params: PageRankParams,
    linked: Option<&Linked>,
    budget: usize,
) -> PageRank {
    let split = kept.split(topo.out(), linked);
    let mut pushed = Pushed::new(topo.out(), linked, kept.carried(), budget);
    let d = params.damping;
    // A dangling node's share is 0. Unweighted it has no kept out-edge, so
    // the 0 is never pushed; weighted its edges of weight 0 push it. Either
    // way the pull adds that 0 to a sum that started from 0.0, which leaves
    // its bits.
    power_iterate(
        topo.n_nodes(),
        linked,
        params,
        &split.dangling(),
        &split,
        |share, base, next| pushed.sums(share, next, |sum| base + d * sum),
    )
}

/// The most tasks [`Gathered`] is built by: each holds a count per node.
const GATHER_TASKS: usize = 8;

/// Every (compact) node's in-neighbours as (compact) ids, by ascending
/// source: the transpose with its segments sorted, made from the forward
/// adjacency for one run of a graph small enough to pull over (URSA-69).
/// Over a mask it holds the kept edges only, and weighted each one's weight
/// beside its source (URSA-86).
///
/// The topology's own transpose keeps a plain in-segment in row order, and
/// PageRank adds a node's shares by ascending source whichever way it runs.
/// This one needs no transpose, and unmasked and unweighted no edge ids:
/// the sources are cut into a few consecutive
/// runs, each run counts its edges per target, and then writes its sources
/// from where the runs before it stop in each target's segment. So it takes
/// two passes over the edges, and a count per run and node while it is made.
/// A run writes its slots in order, so the edges of one source to one
/// target are in slot order: by edge row.
pub(super) struct Gathered {
    /// Node `c`'s in-neighbours are `sources[offsets[c]..offsets[c + 1]]`.
    pub(super) offsets: Vec<u64>,
    /// Atomic only so that the runs can write it together: each slot is
    /// written once, by one run, and read after.
    pub(super) sources: Vec<AtomicU32>,
    /// Weighted: the bits of each in-edge's weight, beside its source.
    pub(super) weights: Vec<AtomicU64>,
}

impl Gathered {
    /// Whether a run over `width` (compact) nodes and `m` kept edges pulls
    /// over one, within `budget` bytes, rather than pushes.
    pub(super) fn fits(width: usize, m: usize, weighted: bool, budget: usize) -> bool {
        width <= PULL_NODES && Gathered::bytes(width, m, weighted) <= budget
    }

    /// The bytes it takes to make one over `width` nodes and `m` kept
    /// edges.
    fn bytes(width: usize, m: usize, weighted: bool) -> usize {
        m.saturating_mul(if weighted { 12 } else { 4 })
            .saturating_add(width.saturating_mul(8 + 4 * GATHER_TASKS))
    }

    pub(super) fn new(out: &Adjacency, linked: Option<&Linked>, kept: &Kept) -> Gathered {
        let n = out.offsets.len() - 1;
        let m = out.n_slots();
        let width = linked.map_or(n, Linked::len);
        let node = |c: usize| linked.map_or(c as u32, |l| l.nodes()[c]);
        let mut offsets = vec![0u64; width + 1];
        // No edge, or none kept (a compact run then has no node).
        if m == 0 || width == 0 {
            return Gathered {
                offsets,
                sources: Vec::new(),
                weights: Vec::new(),
            };
        }
        // Runs of sources of about equal out-edge counts: run `p` starts at
        // the first source whose slots start at or after its share.
        let tasks = current_num_threads().clamp(1, GATHER_TASKS);
        let tasks = tasks.min(m / (1 << 16) + 1);
        let bound = |p: usize| {
            let share = (m as u128 * p as u128 / tasks as u128) as u64;
            let (mut a, mut z) = (0, width);
            while a < z {
                let mid = a + (z - a) / 2;
                if out.offsets[node(mid) as usize] < share {
                    a = mid + 1;
                } else {
                    z = mid;
                }
            }
            if p == tasks {
                width
            } else {
                a
            }
        };
        let run = |p: usize| bound(p)..bound(p + 1);
        // Per run, each target's count of the run's edges; then where the
        // run writes the target's next source.
        let mut counts = vec![0u32; tasks * width];
        for_each_task(
            counts.chunks_mut(width).enumerate().collect(),
            |(p, row)| kept.slots(out, linked, run(p), |_, _, t| row[t] += 1),
        );
        for t in 0..width {
            let mut next = offsets[t];
            for p in 0..tasks {
                let slot = &mut counts[p * width + t];
                let count = std::mem::replace(slot, next as u32);
                next += u64::from(count);
            }
            offsets[t + 1] = next;
        }
        let edges = offsets[width] as usize;
        let sources: Vec<AtomicU32> = (0..edges)
            .into_par_iter()
            .map(|_| AtomicU32::new(0))
            .collect();
        let weights: Vec<AtomicU64> = (0..if kept.weights.is_some() { edges } else { 0 })
            .into_par_iter()
            .map(|_| AtomicU64::new(0))
            .collect();
        for_each_task(
            counts.chunks_mut(width).enumerate().collect(),
            |(p, row)| match &kept.weights {
                None => kept.slots(out, linked, run(p), |c, _, t| {
                    sources[row[t] as usize].store(c as u32, Relaxed);
                    row[t] += 1;
                }),
                Some(w) => kept.slots(out, linked, run(p), |c, k, t| {
                    sources[row[t] as usize].store(c as u32, Relaxed);
                    weights[row[t] as usize].store(w.at(k).to_bits(), Relaxed);
                    row[t] += 1;
                }),
            },
        );
        Gathered {
            offsets,
            sources,
            weights,
        }
    }
}

/// [`pagerank`] over `kept` by pull over [`Gathered`], compact over
/// `linked` when given: [`power_iterate`]'s arithmetic, each node's
/// contributions added by ascending source, then slot.
fn pagerank_gathered(
    topo: &Topology,
    kept: &Kept,
    params: PageRankParams,
    linked: Option<&Linked>,
) -> PageRank {
    let split = kept.split(topo.out(), linked);
    let gathered = Gathered::new(topo.out(), linked, kept);
    let blocks = Blocks::of_offsets(&gathered.offsets);
    let (offsets, sources) = (&gathered.offsets[..], &gathered.sources[..]);
    let weights = &gathered.weights[..];
    let (n, d, dangling) = (topo.n_nodes(), params.damping, split.dangling());
    if kept.weights.is_none() {
        return power_iterate(
            n,
            linked,
            params,
            &dangling,
            &split,
            pull(&blocks, d, |c, share| {
                let mut acc = 0.0;
                for v in &sources[offsets[c] as usize..offsets[c + 1] as usize] {
                    acc += share[v.load(Relaxed) as usize];
                }
                acc
            }),
        );
    }
    power_iterate(
        n,
        linked,
        params,
        &dangling,
        &split,
        pull(&blocks, d, |c, share| {
            let span = offsets[c] as usize..offsets[c + 1] as usize;
            let mut acc = 0.0;
            for (v, w) in sources[span.clone()].iter().zip(&weights[span]) {
                acc += weighted(
                    f64::from_bits(w.load(Relaxed)),
                    share[v.load(Relaxed) as usize],
                );
            }
            acc
        }),
    )
}

/// PageRank by pull over the transpose, in its segments' order, compact
/// over `linked` when given, reading the in-neighbours from [`Sources`] with
/// `copy`. In-segments sorted by source (the compressed layout, where
/// [`run`] uses it, or [`Topology::with_sorted_segments`]) give
/// [`pagerank`]'s scores.
fn pagerank_over(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    params: PageRankParams,
    linked: Option<&Linked>,
    copy: bool,
) -> PageRank {
    let n = topo.n_nodes();
    // The node of compact node `c`, and the compact node of node `v` (the
    // identity when not compact).
    let node = |c: usize| linked.map_or(c as u32, |l| l.nodes()[c]);
    let at = |v: u32| linked.map_or(v as usize, |l| l.compact(v) as usize);
    let width = linked.map_or(n, Linked::len);

    // Precompute out-degrees (rank is divided by them when pushed forward). Under a
    // subgraph mask, a node's out-degree counts only its *kept* out-edges — rank
    // splits among the edges present in the subgraph.
    let out = topo.out();
    let out_deg: Vec<u32> = match mask {
        None => (0..width).map(|c| out.degree(node(c))).collect(),
        Some(m) => (0..width)
            .map(|c| out.edge_ids(node(c)).iter().filter(|&&e| m.keep(e)).count() as u32)
            .collect(),
    };
    let inc = topo.incoming();
    let sources = linked.filter(|_| copy).map(|l| Sources::new(inc, l));
    let blocks = pull_blocks(topo, linked);
    // In-neighbours of node `u` as indexes into the per-node vectors, and
    // whether they already are (no lookup needed).
    let direct = linked.is_none() || sources.is_some();

    // Dangling nodes (out-degree 0), listed once — O(#dangling) rather than an O(n)
    // scan per iteration.
    let split = Split::Degrees(out_deg);
    let dangling_nodes = split.dangling();

    // `share[v]` is `rank[v] / out_deg[v]`, or 0 for a dangling `v` (whose rank is
    // redistributed through `base` instead). Adding that 0 leaves the non-negative
    // accumulator bit-identical to skipping the edge.
    // A compressed transpose (#173) is pulled from by a loop of its own, so
    // the plain layout's stays as it was.
    if inc.is_packed() {
        let keep = mask.map(|m| slot_mask(inc, m));
        return power_iterate(
            n,
            linked,
            params,
            &dangling_nodes,
            &split,
            pull(&blocks, params.damping, |c, share| {
                pull_packed(inc, node(c), keep.as_ref(), |v| share[at(v)])
            }),
        );
    }
    power_iterate(
        n,
        linked,
        params,
        &dangling_nodes,
        &split,
        pull(&blocks, params.damping, |c, share| {
            let u = node(c);
            let (from, edges) = pulled_from(inc, sources.as_ref(), c, u, mask.is_some());
            let mut acc = 0.0;
            match (mask, direct) {
                // Fast path: unmasked full-graph pull.
                (None, true) => {
                    for &v in from {
                        acc += share[v as usize];
                    }
                }
                (None, false) => {
                    for &v in inc.plain_neighbors(u) {
                        acc += share[at(v)];
                    }
                }
                // Subgraph pull: skip in-edges whose original row is masked out.
                (Some(m), _) => {
                    for (&v, &e) in from.iter().zip(edges) {
                        if m.keep(e) {
                            acc += share[if direct { v as usize } else { at(v) }];
                        }
                    }
                }
            }
            acc
        }),
    )
}

/// Weighted PageRank. Identical to [`pagerank`] except a node's rank is split
/// among its out-edges in proportion to the edge weights rather than
/// uniformly: each in-neighbour `v` contributes `w * (rank[v] / out_strength[v])`,
/// where `w` is the weight of the `v -> u` edge and `out_strength[v]` is `v`'s
/// total outgoing weight. A node with zero out-strength is dangling and its rank
/// is redistributed uniformly, as in the unweighted kernel.
///
/// `weights[e]` is the weight of original edge row `e`; `weights.len()` must equal
/// `topo.n_edges()`. Contributions are added in [`pagerank`]'s order, and
/// among the parallel edges of one source by edge row, so a masked run gives
/// the scores of the graph built from the kept rows and their weights, and
/// unit weights give [`pagerank`]'s scores, bit for bit (URSA-86).
pub fn pagerank_weighted(
    topo: &Topology,
    weights: &[f64],
    mask: Option<&EdgeMask>,
    params: PageRankParams,
) -> PageRank {
    if topo.n_nodes() == 0 {
        return PageRank::empty();
    }
    assert_eq!(
        weights.len(),
        topo.n_edges(),
        "weights length must equal the edge count"
    );
    run(topo, mask, Some(weights), params, BUDGET)
}

/// Weighted PageRank by pull over the transpose, in its segments' order,
/// compact over `linked` when given. In-segments sorted by source and then
/// row (the compressed layout, where [`run`] uses it, or
/// [`Topology::with_sorted_segments`]) give [`pagerank_weighted`]'s scores.
///
/// Mask and weights are read by the transpose's slots, in step with the
/// in-neighbours (URSA-41).
fn pagerank_weighted_over(
    topo: &Topology,
    weights: &[f64],
    mask: Option<&EdgeMask>,
    params: PageRankParams,
    linked: Option<&Linked>,
) -> PageRank {
    let node = |c: usize| linked.map_or(c as u32, |l| l.nodes()[c]);
    let at = |v: u32| linked.map_or(v as usize, |l| l.compact(v) as usize);

    let split = Kept::new(topo.out(), mask, Some(weights), false).split(topo.out(), linked);
    let inc = topo.incoming();
    let keep = mask.map(|m| slot_mask(inc, m));
    let weights = slot_weights(inc, weights);
    let blocks = pull_blocks(topo, linked);
    power_iterate(
        topo.n_nodes(),
        linked,
        params,
        &split.dangling(),
        &split,
        pull(&blocks, params.damping, |c, share| {
            let u = node(c);
            let mut k = inc.offsets[u as usize] as usize;
            let mut acc = 0.0;
            inc.for_each_neighbor(u, |v| {
                // A masked-out edge can come from a node that is not
                // linked: its source is looked up only if it is kept.
                if keep.as_ref().is_none_or(|keep| keep.keep(k)) {
                    acc += weighted(weights[k], share[at(v)]);
                }
                k += 1;
            });
            acc
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scores_sum_to_one_and_rank_hub_highest() {
        // A small graph where node 2 is a sink hub: 0->2, 1->2, 3->2, 2->0
        let t = Topology::build(4, vec![0, 1, 3, 2], vec![2, 2, 2, 0]);
        let pr = pagerank(&t, None, PageRankParams::default()).scores;
        let sum: f64 = pr.iter().sum();
        assert!((sum - 1.0).abs() < 1e-6, "sum was {sum}");
        // The hub everyone points at should outrank every other node.
        let hub = pr[2];
        assert!(pr.iter().enumerate().all(|(i, &v)| i == 2 || v < hub));
    }

    /// A run says how many iterations it ran and whether it converged
    /// (URSA-132), on every path.
    #[test]
    fn a_run_says_whether_it_converged() {
        let t = Topology::build(4, vec![0, 1, 3, 2], vec![2, 2, 2, 0]);
        let w = [1.0, 2.0, 1.0, 1.0];
        for budget in [BUDGET, 0] {
            for weights in [None, Some(&w[..])] {
                let done = run(&t, None, weights, PageRankParams::default(), budget);
                assert!(done.converged && done.iterations < 100, "{done:?}");
                let capped = PageRankParams {
                    max_iter: 2,
                    ..PageRankParams::default()
                };
                let stopped = run(&t, None, weights, capped, budget);
                assert!(!stopped.converged, "{stopped:?}");
                assert_eq!(stopped.iterations, 2);
                // It stopped at the first iteration that converged.
                let loose = PageRankParams {
                    max_iter: done.iterations - 1,
                    ..PageRankParams::default()
                };
                assert!(!run(&t, None, weights, loose, budget).converged);
            }
        }
    }

    #[test]
    fn empty_graph_is_empty() {
        let t = Topology::build(0, vec![], vec![]);
        let pr = pagerank(&t, None, PageRankParams::default());
        assert!(pr.scores.is_empty());
        assert!(pr.converged);
    }

    #[test]
    fn weight_shifts_rank_toward_the_heavier_target() {
        // Node 0 splits between 1 and 2 (edge rows 0 and 1); 1 and 2 are sinks
        // pointing back at 0 so mass recirculates. Weighting the 0->2 edge far
        // heavier should make node 2 outrank node 1.
        let t = Topology::build(3, vec![0, 0, 1, 2], vec![1, 2, 0, 0]);
        let uniform =
            pagerank_weighted(&t, &[1.0, 1.0, 1.0, 1.0], None, PageRankParams::default()).scores;
        assert!(
            (uniform[1] - uniform[2]).abs() < 1e-9,
            "uniform ties 1 and 2"
        );

        // rows: 0=(0->1), 1=(0->2), 2=(1->0), 3=(2->0). Make 0->2 heavy.
        let weighted =
            pagerank_weighted(&t, &[1.0, 9.0, 1.0, 1.0], None, PageRankParams::default()).scores;
        assert!(weighted[2] > weighted[1], "heavier 0->2 lifts node 2");
        let sum: f64 = weighted.iter().sum();
        assert!((sum - 1.0).abs() < 1e-6, "sum was {sum}");
    }

    fn bits(r: &PageRank) -> Vec<u64> {
        r.scores.iter().map(|x| x.to_bits()).collect()
    }

    /// A multigraph for the push's reference check: `m` edges over `n`
    /// nodes, sources and targets skewed towards a few (hubs with more
    /// out-edges than a small chunk holds, parallel edges), one edge in
    /// eight a self-loop, and of every eight nodes two that only receive
    /// (dangling) and three that are isolated.
    fn multigraph(seed: u64, n: usize, m: usize) -> (Vec<u32>, Vec<u32>) {
        use crate::algo::linked::testing::next;
        let mut st = seed;
        let mut pick = |kinds: &[usize]| loop {
            let x = (next(&mut st) % (1 << 20)) as f64 / (1 << 20) as f64;
            let v = ((x * x * n as f64) as u64).wrapping_mul(0x9E37_79B9) % n as u64;
            if kinds.contains(&(v as usize % 8)) || n < 8 {
                return v as u32;
            }
        };
        (0..m)
            .map(|e| {
                let s = pick(&[0, 1, 2]);
                let d = if e % 8 == 3 {
                    s
                } else {
                    pick(&[0, 1, 2, 3, 4])
                };
                (s, d)
            })
            .unzip()
    }

    /// Every unmasked path gives the scores of the pull over in-segments
    /// sorted by source, bit for bit (URSA-69): the push at any budget (down
    /// to one edge per chunk), the pull over the kernel's own sorted
    /// in-neighbours, and whichever of them a budget picks; on multigraphs
    /// with self-loops, parallel edges, dangling and isolated nodes,
    /// relabelled and not, on the plain and the compressed layout, compact
    /// and not, and at a tolerance that stops the run early. And the
    /// compressed layout's scores are what they were: its own pull's.
    #[test]
    fn unmasked_runs_give_the_sorted_pull_scores() {
        use crate::topology::NodeOrder;
        let cases: &[(u64, usize, usize)] = &[
            (1, 1, 0),
            (2, 1, 3),
            (3, 9, 0),
            (4, 9, 30),
            (5, 70, 500),
            (6, 3000, 2000),
            (7, 3000, 40_000),
            (8, 150_000, 60_000),
        ];
        for &(seed, n, m) in cases {
            for order in [NodeOrder::AsGiven, NodeOrder::InDegree] {
                let build = || {
                    let (src, dst) = multigraph(seed, n, m);
                    Topology::build_ordered(n, src, dst, order)
                };
                let sorted = build().with_sorted_segments();
                let packed = build().compressed(None);
                let plain = build();
                for tol in [1e-6, 0.0] {
                    let params = PageRankParams {
                        tol,
                        max_iter: 12,
                        ..PageRankParams::default()
                    };
                    let want = bits(&pagerank_over(&sorted, None, params, None, false));
                    let what = format!("seed {seed}, {order:?}, tol {tol}");
                    let all = Kept::all();
                    assert_eq!(bits(&pagerank_pull(&sorted, params)), want, "{what}");
                    assert_eq!(bits(&pagerank_pull(&packed, params)), want, "{what}");
                    for (layout, t) in [("plain", &plain), ("packed", &packed), ("sorted", &sorted)]
                    {
                        assert_eq!(bits(&pagerank(t, None, params)), want, "{what}, {layout}");
                        let linked = Linked::of(t, None);
                        // One edge per chunk only where that is quick.
                        let budgets: &[usize] = if m <= 2000 {
                            &[0, 10, 25, 1000, BUDGET]
                        } else {
                            &[4000, 100_000, BUDGET]
                        };
                        for linked in [None, Some(&linked)] {
                            if !t.is_compressed() {
                                assert_eq!(
                                    bits(&pagerank_gathered(t, &all, params, linked)),
                                    want,
                                    "{what}, {layout}, gathered, compact {}",
                                    linked.is_some()
                                );
                            }
                        }
                        for &budget in budgets {
                            assert_eq!(
                                bits(&pagerank_with_budget(t, params, budget)),
                                want,
                                "{what}, {layout}, budget {budget}"
                            );
                            for linked in [None, Some(&linked)] {
                                assert_eq!(
                                    bits(&pagerank_pushed(t, &all, params, linked, budget)),
                                    want,
                                    "{what}, {layout}, budget {budget}, compact {}",
                                    linked.is_some()
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    /// On the plain layout an unmasked run builds no transpose, small (a
    /// pull over its own sorted in-neighbours) or not (a push), and its
    /// scores do not depend on whether one is there.
    #[test]
    fn an_unmasked_run_builds_no_transpose() {
        let params = PageRankParams::default();
        for budget in [BUDGET, 100] {
            let (src, dst) = multigraph(9, 500, 3000);
            let t = Topology::build(500, src, dst);
            let before = pagerank_with_budget(&t, params, budget);
            assert!(t.incoming_if_built().is_none());
            t.incoming();
            assert_eq!(
                bits(&pagerank_with_budget(&t, params, budget)),
                bits(&before)
            );
            assert_eq!(bits(&pagerank(&t, None, params)), bits(&before));
        }
    }

    /// The compact run (#326) gives the full run's scores, bit for bit:
    /// unweighted and weighted, masked and not, and at a tolerance that stops
    /// it early as well as one that runs every iteration.
    #[test]
    fn compact_runs_give_the_full_scores() {
        use crate::algo::linked::testing::{sparse, weights, CASES};
        for &(seed, n, m) in CASES {
            let (t, mask) = sparse(seed, n, m);
            let w = weights(seed, m);
            for tol in [1e-6, 0.0] {
                let params = PageRankParams {
                    tol,
                    ..PageRankParams::default()
                };
                for mask in [None, Some(&mask)] {
                    let linked = Linked::of(&t, mask);
                    assert!(linked.n_isolated() > 0 || n < 4);
                    let full = pagerank_over(&t, mask, params, None, false);
                    let full_w = pagerank_weighted_over(&t, &w, mask, params, None);
                    for copy in [false, true] {
                        assert_eq!(
                            bits(&pagerank_over(&t, mask, params, Some(&linked), copy)),
                            bits(&full),
                            "seed {seed}, masked {}, copy {copy}",
                            mask.is_some()
                        );
                    }
                    assert_eq!(
                        bits(&pagerank_weighted_over(&t, &w, mask, params, Some(&linked))),
                        bits(&full_w),
                        "weighted: seed {seed}, masked {}",
                        mask.is_some()
                    );
                }
            }
        }
    }

    /// Every isolated node scores the closed form: `r_0 = 1/n`, then
    /// `r_(t+1) = (1 - d)/n + d · D_t/n`, with `D_t` all the rank on dangling
    /// nodes, the isolated ones' included.
    #[test]
    fn an_isolated_node_scores_its_teleport_and_dangling_share() {
        // 0 -> 1 -> 2 -> 0, 3 -> 0 (3 dangling-free, 0..3 a cycle), 4 a sink;
        // 5..9 isolated.
        let t = Topology::build(10, vec![0, 1, 2, 3, 3], vec![1, 2, 0, 0, 4]);
        let params = PageRankParams {
            max_iter: 1,
            ..PageRankParams::default()
        };
        let (n, d) = (10.0, params.damping);
        let pr = pagerank(&t, None, params).scores;
        // After one iteration from uniform 1/n: the dangling nodes are 4 and
        // the five isolated ones, each holding 1/n.
        let want = (1.0 - d) / n + d * (6.0 / n) / n;
        for &r in &pr[5..] {
            assert!((r - want).abs() < 1e-15, "{r} != {want}");
        }
        assert!(pr[5..].iter().all(|&r| r.to_bits() == pr[5].to_bits()));
    }

    /// PageRank over `edges` (source, target and weight, in row order),
    /// straight from the definition (URSA-86): every node adds its in-edges'
    /// contributions by ascending source and then row, and a node's
    /// out-strength is its out-edges' weights added in row order. Only the
    /// fixpoint's arithmetic is shared with the kernels.
    fn by_definition(
        n: usize,
        edges: &[(u32, u32, f64)],
        weighted: bool,
        params: PageRankParams,
    ) -> PageRank {
        // A stable sort of the rows by source: by source, then row.
        let mut rows: Vec<usize> = (0..edges.len()).collect();
        rows.sort_by_key(|&e| edges[e].0);
        let mut ins: Vec<Vec<(usize, f64)>> = vec![Vec::new(); n];
        for &e in &rows {
            let (s, t, w) = edges[e];
            ins[t as usize].push((s as usize, w));
        }
        let split = if weighted {
            let mut strength = vec![0.0f64; n];
            for &(s, _, w) in edges {
                strength[s as usize] += w;
            }
            Split::Strengths(strength)
        } else {
            let mut degree = vec![0u32; n];
            for &(s, _, _) in edges {
                degree[s as usize] += 1;
            }
            Split::Degrees(degree)
        };
        let d = params.damping;
        power_iterate(
            n,
            None,
            params,
            &split.dangling(),
            &split,
            |share, base, next| {
                for (t, slot) in next.iter_mut().enumerate() {
                    let mut acc = 0.0;
                    for &(s, w) in &ins[t] {
                        acc += if weighted {
                            super::weighted(w, share[s])
                        } else {
                            share[s]
                        };
                    }
                    *slot = base + d * acc;
                }
            },
        )
    }

    /// `f(threads)` on a pool of each of `counts` threads (once, on no pool,
    /// without rayon).
    fn on_pools(counts: &[usize], f: impl Fn(usize) + Send + Sync) {
        #[cfg(feature = "rayon")]
        for &threads in counts {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .expect("a thread pool")
                .install(|| f(threads));
        }
        #[cfg(not(feature = "rayon"))]
        f(counts[0]);
    }

    /// A view scores as the graph built from its kept rows does (URSA-86):
    /// `pagerank` over a mask on a parent, and over the topology built from
    /// the kept rows with the parent's node numbering, give the same bits,
    /// and so do the weighted runs. Both are the definition's scores (by
    /// ascending source, then row), whichever way the kernel runs: by pull
    /// or by push at any budget, compact or not, on the plain and the
    /// compressed layout, relabelled or not, on 1 to 8 threads, and at a
    /// tolerance that stops the run early. The graphs are multigraphs with
    /// self-loops, parallel edges of different weights, edges of weight 0,
    /// dangling and isolated nodes; the masks keep from none to all.
    #[test]
    fn a_view_scores_as_the_graph_of_its_kept_rows() {
        use crate::algo::linked::testing::next;
        use crate::topology::NodeOrder;
        // (seed, nodes, rows, rows kept of every 8)
        let cases: &[(u64, usize, usize, u64)] = &[
            (1, 1, 3, 4),
            (2, 9, 30, 4),
            (3, 9, 30, 0),
            (4, 70, 500, 4),
            (5, 70, 500, 8),
            (6, 3000, 2000, 2),
            (7, 3000, 40_000, 4),
            (8, 150_000, 60_000, 5),
        ];
        for &(seed, n, m, of_eight) in cases {
            let (src, dst) = multigraph(seed, n, m);
            let mut st = seed ^ 0xA5A5;
            let keep: Vec<bool> = (0..m).map(|_| next(&mut st) % 8 < of_eight).collect();
            let w: Vec<f64> = (0..m)
                .map(|_| match next(&mut st) % 16 {
                    0 => 0.0,
                    _ => 0.01 + (next(&mut st) % 1000) as f64 / 7.0,
                })
                .collect();
            let mask = EdgeMask::from_bools(&keep);
            let only_kept =
                |x: &[u32]| -> Vec<u32> { (0..m).filter(|&e| keep[e]).map(|e| x[e]).collect() };
            let (kept_src, kept_dst) = (only_kept(&src), only_kept(&dst));
            let kept_w: Vec<f64> = (0..m).filter(|&e| keep[e]).map(|e| w[e]).collect();
            // All eight thread counts where that is quick.
            let pools: &[usize] = if m <= 2000 {
                &[1, 2, 3, 4, 5, 6, 7, 8]
            } else {
                &[1, 3, 8]
            };
            // One edge per chunk only where that is quick.
            let budgets: &[usize] = if m <= 2000 {
                &[0, 10, 25, 1000, BUDGET]
            } else {
                &[4000, 100_000, BUDGET]
            };
            for order in [NodeOrder::AsGiven, NodeOrder::InDegree] {
                let parent = || Topology::build_ordered(n, src.clone(), dst.clone(), order);
                let numbered = parent();
                let original: Vec<u32> = (0..n as u32).map(|v| numbered.original_id(v)).collect();
                // The kept rows as their own graph, numbered as the parent.
                let rebuilt = || {
                    Topology::build_relabelled(
                        n,
                        kept_src.clone(),
                        kept_dst.clone(),
                        original.clone(),
                    )
                };
                let edges: Vec<(u32, u32, f64)> = (0..kept_src.len())
                    .map(|e| {
                        (
                            numbered.node_of_original(kept_src[e]),
                            numbered.node_of_original(kept_dst[e]),
                            kept_w[e],
                        )
                    })
                    .collect();
                for tol in [1e-6, 0.0] {
                    let params = PageRankParams {
                        tol,
                        max_iter: 12,
                        ..PageRankParams::default()
                    };
                    let want = bits(&by_definition(n, &edges, false, params));
                    let want_w = bits(&by_definition(n, &edges, true, params));
                    for packed in [false, true] {
                        on_pools(pools, |threads| {
                            let pack = |t: Topology| if packed { t.compressed(None) } else { t };
                            // Fresh topologies: nothing built on another pool.
                            let (view, graph) = (pack(parent()), pack(rebuilt()));
                            let what = format!(
                                "seed {seed}, {order:?}, tol {tol}, packed {packed}, \
                                 {threads} threads"
                            );
                            let m = Some(&mask);
                            assert_eq!(bits(&pagerank(&view, m, params)), want, "{what}");
                            assert_eq!(bits(&pagerank(&graph, None, params)), want, "{what}");
                            assert_eq!(
                                bits(&pagerank_weighted(&view, &w, m, params)),
                                want_w,
                                "{what}"
                            );
                            assert_eq!(
                                bits(&pagerank_weighted(&graph, &kept_w, None, params)),
                                want_w,
                                "{what}"
                            );
                            let linked = Linked::of(&view, m);
                            for &budget in budgets {
                                let what = format!("{what}, budget {budget}");
                                assert_eq!(
                                    bits(&run(&view, m, None, params, budget)),
                                    want,
                                    "{what}"
                                );
                                assert_eq!(
                                    bits(&run(&graph, None, None, params, budget)),
                                    want,
                                    "{what}"
                                );
                                assert_eq!(
                                    bits(&run(&view, m, Some(&w), params, budget)),
                                    want_w,
                                    "{what}"
                                );
                                assert_eq!(
                                    bits(&run(&graph, None, Some(&kept_w), params, budget)),
                                    want_w,
                                    "{what}"
                                );
                                // The push, compact and not.
                                for linked in [None, Some(&linked)] {
                                    let what = format!("{what}, compact {}", linked.is_some());
                                    let kept = Kept::new(view.out(), m, None, true);
                                    assert_eq!(
                                        bits(&pagerank_pushed(
                                            &view, &kept, params, linked, budget
                                        )),
                                        want,
                                        "{what}"
                                    );
                                    let kept = Kept::new(view.out(), m, Some(&w), true);
                                    assert_eq!(
                                        bits(&pagerank_pushed(
                                            &view, &kept, params, linked, budget
                                        )),
                                        want_w,
                                        "{what}"
                                    );
                                }
                            }
                            // The pulls, compact and not: over the kernel's
                            // own in-neighbours on the plain layout, over
                            // the transpose on the compressed one.
                            for linked in [None, Some(&linked)] {
                                let what = format!("{what}, compact {}", linked.is_some());
                                let (pulled, pulled_w) = if packed {
                                    (
                                        pagerank_over(&view, m, params, linked, false),
                                        pagerank_weighted_over(&view, &w, m, params, linked),
                                    )
                                } else {
                                    let kept = Kept::new(view.out(), m, None, false);
                                    let kept_w = Kept::new(view.out(), m, Some(&w), false);
                                    (
                                        pagerank_gathered(&view, &kept, params, linked),
                                        pagerank_gathered(&view, &kept_w, params, linked),
                                    )
                                };
                                assert_eq!(bits(&pulled), want, "{what}");
                                assert_eq!(bits(&pulled_w), want_w, "{what}");
                            }
                        });
                    }
                    // The pull over a sorted transpose is the same order.
                    let sorted = parent().with_sorted_segments();
                    let m = Some(&mask);
                    assert_eq!(
                        bits(&pagerank_over(&sorted, m, params, None, false)),
                        want,
                        "seed {seed}, {order:?}, tol {tol}, sorted"
                    );
                    assert_eq!(
                        bits(&pagerank_weighted_over(&sorted, &w, m, params, None)),
                        want_w,
                        "seed {seed}, {order:?}, tol {tol}, sorted"
                    );
                    assert_eq!(
                        bits(&pagerank_weighted(&sorted, &w, m, params)),
                        want_w,
                        "seed {seed}, {order:?}, tol {tol}, sorted segments, gathered"
                    );
                }
            }
        }
    }

    /// With every weight 1 the weighted kernel does the unweighted one's
    /// arithmetic: the same scores bit for bit, masked or not, on both
    /// layouts, pulled or pushed.
    /// A weight that is not a number makes its source's out-strength not a
    /// number: that source adds nothing, as a source with no out-strength
    /// does, and no score is NaN. On every path, to the same bits, and on the
    /// compressed layout.
    #[test]
    fn a_nan_weight_silences_its_source_and_no_score_is_nan() {
        let (src, dst) = (vec![0, 1, 2, 3, 0, 2], vec![1, 2, 3, 0, 2, 0]);
        let weights = [f64::NAN, f64::NAN, 1.0, 1.0, 1.0, 1.0];
        let params = PageRankParams::default();
        let plain = Topology::build(4, src.clone(), dst.clone());
        let want = pagerank_weighted(&plain, &weights, None, params);
        assert!(want.scores.iter().all(|x| x.is_finite()), "{want:?}");
        // Not the scores of unit weights.
        assert_ne!(want.scores, pagerank(&plain, None, params).scores);
        for budget in [0, 10, 1000, usize::MAX] {
            let got = run(&plain, None, Some(&weights), params, budget);
            assert_eq!(bits(&got), bits(&want), "budget {budget}");
        }
        let packed = Topology::build(4, src, dst).compressed(None);
        let got = pagerank_weighted(&packed, &weights, None, params);
        assert_eq!(bits(&got), bits(&want), "compressed");
    }

    #[test]
    fn unit_weights_give_the_unweighted_scores() {
        use crate::algo::linked::testing::{sparse, CASES};
        for &(seed, n, m) in CASES {
            let ones = vec![1.0; m];
            for packed in [false, true] {
                let (t, mask) = sparse(seed, n, m);
                let t = if packed { t.compressed(None) } else { t };
                let params = PageRankParams::default();
                for mask in [None, Some(&mask)] {
                    for budget in [100, BUDGET] {
                        assert_eq!(
                            bits(&run(&t, mask, Some(&ones), params, budget)),
                            bits(&run(&t, mask, None, params, budget)),
                            "seed {seed}, packed {packed}, masked {}, budget {budget}",
                            mask.is_some()
                        );
                    }
                }
            }
        }
    }

    /// On the plain layout a masked or weighted run builds no transpose
    /// either (URSA-86), pulled or pushed, and its scores do not depend on
    /// whether one is there.
    #[test]
    fn a_masked_or_weighted_run_builds_no_transpose() {
        use crate::algo::linked::testing::weights;
        let params = PageRankParams::default();
        let (n, m) = (500, 3000);
        let w = weights(9, m);
        let keep: Vec<bool> = (0..m).map(|e| e % 3 != 0).collect();
        let mask = EdgeMask::from_bools(&keep);
        for budget in [BUDGET, 100] {
            for (mask, w) in [
                (Some(&mask), None),
                (None, Some(&w[..])),
                (Some(&mask), Some(&w[..])),
            ] {
                let (src, dst) = multigraph(9, n, m);
                let t = Topology::build(n, src, dst);
                let before = run(&t, mask, w, params, budget);
                assert!(t.incoming_if_built().is_none());
                t.incoming();
                assert_eq!(
                    bits(&run(&t, mask, w, params, budget)),
                    bits(&before),
                    "budget {budget}, masked {}, weighted {}",
                    mask.is_some(),
                    w.is_some()
                );
            }
        }
    }

    /// Parallel edges of one pair are added by edge row, on every layout:
    /// three weights whose sum depends on the order.
    #[test]
    fn parallel_edges_are_added_by_row() {
        // 0 -> 1 three times, 1 -> 0; the weights of 0's edges sum to
        // different bits in different orders, as do their contributions.
        let w = [0.1, 0.7, 0.3, 1.0];
        let (a, b, c) = (0.1f64, 0.7f64, 0.3f64);
        assert_ne!(((a + b) + c).to_bits(), ((c + b) + a).to_bits());
        let params = PageRankParams {
            max_iter: 1,
            ..PageRankParams::default()
        };
        let d = params.damping;
        let strength = (a + b) + c;
        let share = 0.5 / strength;
        let want = (1.0 - d) / 2.0 + d * (((0.0 + a * share) + b * share) + c * share);
        for packed in [false, true] {
            let t = Topology::build(2, vec![0, 0, 0, 1], vec![1, 1, 1, 0]);
            let t = if packed { t.compressed(None) } else { t };
            for budget in [BUDGET, 0] {
                let pr = run(&t, None, Some(&w), params, budget).scores;
                assert_eq!(pr[1].to_bits(), want.to_bits(), "packed {packed}, {budget}");
            }
        }
    }

    #[test]
    fn zero_weight_out_edges_are_dangling() {
        // 0 -> 1 with weight 0 makes node 0 effectively dangling (no out-strength).
        let t = Topology::build(2, vec![0], vec![1]);
        let pr = pagerank_weighted(&t, &[0.0], None, PageRankParams::default()).scores;
        let sum: f64 = pr.iter().sum();
        assert!((sum - 1.0).abs() < 1e-6, "sum was {sum}");
    }
}
