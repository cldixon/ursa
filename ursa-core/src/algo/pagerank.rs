//! PageRank — a fixpoint, by pull or by propagation blocking.
//!
//! Each iteration, every node sums the rank shares of its *in*-neighbours.
//! Dangling nodes (out-degree 0) would leak rank, so their mass is
//! redistributed uniformly each iteration.
//!
//! **Unweighted and unmasked** (URSA-69), a node's shares are added by
//! ascending source, whatever the layout, the threads or the memory at hand,
//! so the scores are a function of the graph and the parameters alone, and
//! the plain layout needs no transpose (see [`pagerank_with_budget`]):
//!
//! - a graph whose shares fit in cache is pulled over in-neighbours sorted
//!   by source: the kernel's own copy of them on the plain layout
//!   ([`Gathered`]), whose transpose is in row order, and the transpose on
//!   the compressed one, where it is sorted;
//! - a larger one is pushed over the forward adjacency by propagation
//!   blocking ([`super::propagation`]), in bounded memory: no random read of
//!   the shares per edge.
//!
//! **Masked or weighted**, the kernel pulls over the transpose (CSC), in its
//! segments' order: row order on the plain layout. The unweighted, unmasked
//! pull over the transpose is kept as [`pagerank_pull`]: over in-segments
//! sorted by source it gives the scores above bit for bit, which is how
//! they are checked.
//!
//! The Rayon parallel sweep over vertex ranges is the shape every fixpoint kernel
//! shares. [`pagerank`] uses unit edge weights; [`pagerank_weighted`] gathers
//! `weight[edge_ids[k]]` per in-edge (the seam is `Adjacency::edge_ids`) and pulls
//! rank in proportion to weighted out-strength.
//!
//! **Multiplicity:** parallel `(u, v)` edges are kept as distinct CSR slots, so an
//! unweighted run pulls rank once per parallel edge (multiplicity-is-rows) — a
//! multigraph's scores differ from collapsing parallels to one edge.
//!
//! **Isolated nodes** (no kept edge) all hold one value, so a graph with many
//! runs over its linked nodes only and carries the isolated ones as that one
//! value, to the same bits (see [`Isolated`], #326).

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use crate::parallel::*;

use super::linked::{add_repeated, Linked, ISOLATED_SHARE};
use super::propagation::{Pushed, BUDGET};
use crate::blocks::{for_each_task, Blocks};
use crate::topology::{Adjacency, EdgeMask, Topology};

/// PageRank parameters, mirroring `ur.pagerank(...)`.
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
            max_iter: 30,
            tol: 1e-6,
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
fn l1_delta(a: &[f64], b: &[f64]) -> f64 {
    a.par_chunks(DELTA_CHUNK)
        .zip(b.par_chunks(DELTA_CHUNK))
        .map(|(ac, bc)| ac.iter().zip(bc).map(|(x, y)| (x - y).abs()).sum::<f64>())
        .collect::<Vec<f64>>()
        .iter()
        .sum()
}

/// The empty `f64` sum, which every `sum()` starts from.
fn empty_sum() -> f64 {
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
/// With `split_by = Some(deg)`, each iteration first computes every node's share
/// `rank[v] / deg[v]` (0 when `deg[v] == 0`) and hands `sweep` those shares
/// instead of the ranks. The unweighted kernel would otherwise repeat that same
/// division once per in-edge, with a second random gather into `deg`; dividing
/// once per node is the identical operation, so results are bit-for-bit
/// unchanged.
///
/// With `linked`, the run is compact (#326): every per-node vector, `dangling`
/// and `sweep`'s nodes are over the linked nodes, `n` still counts every
/// node, and the isolated ones are carried as one value (see [`Isolated`]).
/// The result is per node, the isolated ones filled in, and bit for bit the
/// full computation's.
fn power_iterate(
    n: usize,
    linked: Option<&Linked>,
    params: PageRankParams,
    dangling: &[usize],
    split_by: Option<&[u32]>,
    mut sweep: impl FnMut(&[f64], f64, &mut [f64]),
) -> Vec<f64> {
    let nf = n as f64;
    let d = params.damping;
    let isolated = linked.map(|l| Isolated::new(l, dangling));
    let width = linked.map_or(n, Linked::len);

    let mut rank = vec![1.0 / nf; width];
    let mut next = vec![0.0f64; width];
    let mut share = if split_by.is_some() {
        vec![0.0f64; width]
    } else {
        Vec::new()
    };
    // Every isolated node's rank (see `Isolated`).
    let mut iso_rank = 1.0 / nf;

    for _iter in 0..params.max_iter {
        // Rank stranded on dangling nodes, spread uniformly to everyone. Summed over
        // this fixed ascending-index list (a parallel filter-sum is not deterministic).
        let dangling_mass: f64 = match &isolated {
            None => dangling.iter().map(|&u| rank[u]).sum(),
            Some(iso) => iso.dangling_mass(dangling, &rank, iso_rank),
        };
        let base = (1.0 - d) / nf + d * dangling_mass / nf;

        let pulled: &[f64] = match split_by {
            Some(deg) => {
                share.par_iter_mut().enumerate().for_each(|(v, slot)| {
                    *slot = if deg[v] > 0 {
                        rank[v] / deg[v] as f64
                    } else {
                        0.0
                    };
                });
                &share
            }
            None => &rank,
        };
        sweep(pulled, base, &mut next);
        // An isolated node pulls nothing: its accumulator stays at 0.0.
        let iso_next = base + d * 0.0;

        let delta = match &isolated {
            None => l1_delta(&next, &rank),
            Some(iso) => iso.l1_delta(&next, &rank, (iso_next - iso_rank).abs()),
        };

        std::mem::swap(&mut rank, &mut next);
        iso_rank = iso_next;
        if delta < params.tol {
            break;
        }
    }

    match linked {
        None => rank,
        Some(l) => l.expand(&rank, |_| iso_rank),
    }
}

/// [`power_iterate`]'s sweep by pull: `contrib(u, rank)` is node `u`'s sum
/// over its in-edges, in its in-segment's order.
///
/// `blocks` cuts the (compact) nodes by in-degree: after the in-degree
/// relabel (#541) the heavy nodes are contiguous, and a split by node count
/// gave one thread most of the edges. Each node's sum is the same in any
/// block.
fn pull<'a>(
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

/// The linked nodes PageRank runs over, when enough are isolated to be worth
/// it (see [`Linked::worth_it`]). The kernel pulls over the transpose, so it
/// is built first: unmasked, the linked nodes are then read off the offsets.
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
/// compressed transpose `inc` (#173) along edges `mask` keeps, in its
/// (sorted) slot order.
#[inline]
fn pull_packed(
    inc: &Adjacency,
    u: u32,
    mask: Option<&EdgeMask>,
    share: impl Fn(u32) -> f64,
) -> f64 {
    let mut acc = 0.0;
    match mask {
        None => inc.for_each_neighbor(u, |v| acc += share(v)),
        Some(m) => inc.for_each_neighbor_row(u, |v, e| {
            if m.keep(e) {
                acc += share(v);
            }
        }),
    }
    acc
}

/// [`pull_packed`] for weighted PageRank: the sum of `pull(v, e)` over the
/// kept in-edges `e` from `v`, where it is one.
#[inline]
fn pull_packed_weighted(
    inc: &Adjacency,
    u: u32,
    mask: Option<&EdgeMask>,
    pull: impl Fn(u32, u32) -> Option<f64>,
) -> f64 {
    let mut acc = 0.0;
    inc.for_each_neighbor_row(u, |v, e| {
        if mask.is_none_or(|m| m.keep(e)) {
            if let Some(x) = pull(v, e) {
                acc += x;
            }
        }
    });
    acc
}

/// Dense PageRank vector; `result[u]` is the score of dense node `u`. Scores sum
/// to ~1.0 (up to dangling redistribution and early convergence).
///
/// Unmasked, every node's shares are added by ascending source (URSA-69):
/// one summation order on every graph, so the scores do not depend on the
/// layout, on whether the transpose happens to be built, or on the machine
/// (see [`pagerank_with_budget`] for how). A masked run pulls over the
/// transpose, in its segments' order.
pub fn pagerank(topo: &Topology, mask: Option<&EdgeMask>, params: PageRankParams) -> Vec<f64> {
    if mask.is_none() {
        return pagerank_with_budget(topo, params, BUDGET);
    }
    if topo.n_nodes() == 0 {
        return Vec::new();
    }
    let linked = linked_nodes(topo, mask);
    let copy = linked.as_ref().is_some_and(|l| copies_sources(topo, l));
    pagerank_over(topo, mask, params, linked.as_ref(), copy)
}

/// Unmasked [`pagerank`] by pull over the transpose, which it builds: the
/// kernel before URSA-69. Each node's shares are added in its in-segment's
/// order, so over in-segments sorted by source (the compressed layout, or
/// [`Topology::with_sorted_segments`]) the scores are [`pagerank`]'s bit for
/// bit. Kept as the reference the push is checked against.
#[doc(hidden)]
pub fn pagerank_pull(topo: &Topology, params: PageRankParams) -> Vec<f64> {
    if topo.n_nodes() == 0 {
        return Vec::new();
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

/// Unmasked [`pagerank`] within `budget` bytes of working memory beside the
/// per-node vectors, rather than the default [`BUDGET`]: the scores are the
/// same bits at any budget, which the tests check down to one edge per
/// chunk.
///
/// Every path adds a node's shares by ascending source, so which one runs
/// changes no bit, and may depend on the budget:
///
/// - **Small** (at most [`PULL_NODES`] nodes, and their in-neighbours fit
///   the budget at 4 bytes per edge): a pull over in-neighbours sorted by
///   source. On the plain layout, whose transpose is in row order, they are
///   the kernel's own copy, made from the forward adjacency for the run
///   ([`Gathered`]): no transpose is built or read, there or not. On the
///   compressed layout they are the transpose, as before URSA-69.
/// - **Otherwise**: propagation blocking, in chunks of the budget, or less
///   when the nodes are few ([`BUDGET_PER_NODE`]): no transpose either.
#[doc(hidden)]
pub fn pagerank_with_budget(topo: &Topology, params: PageRankParams, budget: usize) -> Vec<f64> {
    let (n, m) = (topo.n_nodes(), topo.n_edges());
    if n == 0 {
        return Vec::new();
    }
    let fits = |width: usize| width <= PULL_NODES && Gathered::bytes(width, m) <= budget;
    if topo.is_compressed() && fits(n) {
        return pagerank_pull(topo, params);
    }
    let linked = pushed_linked_nodes(topo);
    let linked = linked.as_ref();
    let width = linked.map_or(n, Linked::len);
    if !topo.is_compressed() && fits(width) {
        return pagerank_gathered(topo, params, linked);
    }
    let chunks = budget.min((BUDGET_PER_NODE * width).max(MIN_BUDGET));
    pagerank_pushed(topo, params, linked, chunks)
}

/// [`linked_nodes`] for a run that builds no transpose. Only a node with no
/// out-edge can be isolated, so when those are too few to be worth a compact
/// run, the pass over the edges that finds the linked nodes is skipped.
fn pushed_linked_nodes(topo: &Topology) -> Option<Linked> {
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

/// The out-degrees of the (compact) nodes and those of them with none.
fn out_degrees(topo: &Topology, linked: Option<&Linked>) -> (Vec<u32>, Vec<usize>) {
    let out = topo.out();
    let width = linked.map_or(topo.n_nodes(), Linked::len);
    let node = |c: usize| linked.map_or(c as u32, |l| l.nodes()[c]);
    let out_deg: Vec<u32> = (0..width)
        .into_par_iter()
        .map(|c| out.degree(node(c)))
        .collect();
    let dangling = (0..width).filter(|&u| out_deg[u] == 0).collect();
    (out_deg, dangling)
}

/// Unmasked [`pagerank`] by propagation blocking, compact over `linked` when
/// given: [`power_iterate`]'s arithmetic, each node's shares added by
/// ascending source.
fn pagerank_pushed(
    topo: &Topology,
    params: PageRankParams,
    linked: Option<&Linked>,
    budget: usize,
) -> Vec<f64> {
    let (out_deg, dangling_nodes) = out_degrees(topo, linked);
    let mut pushed = Pushed::new(topo.out(), linked, budget);
    let d = params.damping;
    // A dangling node has no out-edge, so its share (0) is never pushed:
    // the pull adds that 0 to a non-negative sum, which leaves its bits.
    power_iterate(
        topo.n_nodes(),
        linked,
        params,
        &dangling_nodes,
        Some(&out_deg),
        |share, base, next| pushed.sums(share, next, |sum| base + d * sum),
    )
}

/// The most tasks [`Gathered`] is built by: each holds a count per node.
const GATHER_TASKS: usize = 8;

/// Every (compact) node's in-neighbours as (compact) ids, by ascending
/// source: the transpose with its segments sorted, made from the forward
/// adjacency for one run of a graph small enough to pull over (URSA-69).
///
/// The topology's own transpose keeps a plain in-segment in row order, and
/// PageRank adds a node's shares by ascending source whichever way it runs.
/// This one needs no edge ids: the sources are cut into a few consecutive
/// runs, each run counts its edges per target, and then writes its sources
/// from where the runs before it stop in each target's segment. So it takes
/// two passes over the edges, and a count per run and node while it is made.
struct Gathered {
    /// Node `c`'s in-neighbours are `sources[offsets[c]..offsets[c + 1]]`.
    offsets: Vec<u64>,
    /// Atomic only so that the runs can write it together: each slot is
    /// written once, by one run, and read after.
    sources: Vec<AtomicU32>,
}

impl Gathered {
    /// The bytes it takes to make one over `width` nodes and `m` edges.
    fn bytes(width: usize, m: usize) -> usize {
        m.saturating_mul(4)
            .saturating_add(width.saturating_mul(8 + 4 * GATHER_TASKS))
    }

    fn new(out: &Adjacency, linked: Option<&Linked>) -> Gathered {
        let n = out.offsets.len() - 1;
        let m = out.n_slots();
        let width = linked.map_or(n, Linked::len);
        let node = |c: usize| linked.map_or(c as u32, |l| l.nodes()[c]);
        let at = |t: u32| linked.map_or(t as usize, |l| l.compact(t) as usize);
        let mut offsets = vec![0u64; width + 1];
        if m == 0 {
            return Gathered {
                offsets,
                sources: Vec::new(),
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
        // Per run, each target's count of the run's edges; then where the
        // run writes the target's next source.
        let mut counts = vec![0u32; tasks * width];
        for_each_task(
            counts.chunks_mut(width).enumerate().collect(),
            |(p, row)| {
                for c in bound(p)..bound(p + 1) {
                    for &t in out.plain_neighbors(node(c)) {
                        row[at(t)] += 1;
                    }
                }
            },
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
        let sources: Vec<AtomicU32> = (0..m).into_par_iter().map(|_| AtomicU32::new(0)).collect();
        for_each_task(
            counts.chunks_mut(width).enumerate().collect(),
            |(p, row)| {
                for c in bound(p)..bound(p + 1) {
                    for &t in out.plain_neighbors(node(c)) {
                        let next = &mut row[at(t)];
                        sources[*next as usize].store(c as u32, Relaxed);
                        *next += 1;
                    }
                }
            },
        );
        Gathered { offsets, sources }
    }
}

/// Unmasked [`pagerank`] by pull over [`Gathered`], compact over `linked`
/// when given: [`power_iterate`]'s arithmetic, each node's shares added by
/// ascending source.
fn pagerank_gathered(topo: &Topology, params: PageRankParams, linked: Option<&Linked>) -> Vec<f64> {
    let (out_deg, dangling_nodes) = out_degrees(topo, linked);
    let gathered = Gathered::new(topo.out(), linked);
    let blocks = Blocks::of_offsets(&gathered.offsets);
    let (offsets, sources) = (&gathered.offsets[..], &gathered.sources[..]);
    power_iterate(
        topo.n_nodes(),
        linked,
        params,
        &dangling_nodes,
        Some(&out_deg),
        pull(&blocks, params.damping, |c, share| {
            let mut acc = 0.0;
            for v in &sources[offsets[c] as usize..offsets[c + 1] as usize] {
                acc += share[v.load(Relaxed) as usize];
            }
            acc
        }),
    )
}

/// [`pagerank`], compact over `linked` when given, reading the in-neighbours
/// from [`Sources`] with `copy`.
fn pagerank_over(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    params: PageRankParams,
    linked: Option<&Linked>,
    copy: bool,
) -> Vec<f64> {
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
    let dangling_nodes: Vec<usize> = (0..width).filter(|&u| out_deg[u] == 0).collect();

    // `share[v]` is `rank[v] / out_deg[v]`, or 0 for a dangling `v` (whose rank is
    // redistributed through `base` instead). Adding that 0 leaves the non-negative
    // accumulator bit-identical to skipping the edge.
    // A compressed transpose (#173) is pulled from by a loop of its own, so
    // the plain layout's stays as it was.
    if inc.is_packed() {
        return power_iterate(
            n,
            linked,
            params,
            &dangling_nodes,
            Some(&out_deg),
            pull(&blocks, params.damping, |c, share| {
                pull_packed(inc, node(c), mask, |v| share[at(v)])
            }),
        );
    }
    power_iterate(
        n,
        linked,
        params,
        &dangling_nodes,
        Some(&out_deg),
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

/// Weighted PageRank (pull-based). Identical to [`pagerank`] except a node's rank
/// is split among its out-edges in proportion to the edge weights rather than
/// uniformly: each in-neighbour `v` contributes `w * rank[v] / out_strength[v]`,
/// where `w` is the weight of the `v -> u` edge and `out_strength[v]` is `v`'s
/// total outgoing weight. A node with zero out-strength is dangling and its rank
/// is redistributed uniformly, as in the unweighted kernel.
///
/// `weights[e]` is the weight of original edge row `e`; `weights.len()` must equal
/// `topo.n_edges()`. Weights are gathered per CSR slot via `Adjacency::edge_ids`.
pub fn pagerank_weighted(
    topo: &Topology,
    weights: &[f64],
    mask: Option<&EdgeMask>,
    params: PageRankParams,
) -> Vec<f64> {
    if topo.n_nodes() == 0 {
        return Vec::new();
    }
    assert_eq!(
        weights.len(),
        topo.n_edges(),
        "weights length must equal the edge count"
    );
    let linked = linked_nodes(topo, mask);
    let copy = linked.as_ref().is_some_and(|l| copies_sources(topo, l));
    pagerank_weighted_over(topo, weights, mask, params, linked.as_ref(), copy)
}

/// [`pagerank_weighted`], compact over `linked` when given, reading the
/// in-neighbours from [`Sources`] with `copy`.
fn pagerank_weighted_over(
    topo: &Topology,
    weights: &[f64],
    mask: Option<&EdgeMask>,
    params: PageRankParams,
    linked: Option<&Linked>,
    copy: bool,
) -> Vec<f64> {
    let n = topo.n_nodes();
    let node = |c: usize| linked.map_or(c as u32, |l| l.nodes()[c]);
    let at = |v: u32| linked.map_or(v as usize, |l| l.compact(v) as usize);
    let width = linked.map_or(n, Linked::len);

    // Precompute weighted out-strength: the total outgoing weight of each node. Under
    // a mask, only kept out-edges contribute to the strength.
    let out = topo.out();
    let out_str: Vec<f64> = (0..width)
        .map(|c| {
            out.edge_ids(node(c))
                .iter()
                .filter(|&&e| mask.is_none_or(|m| m.keep(e)))
                .map(|&e| weights[e as usize])
                .sum()
        })
        .collect();
    let inc = topo.incoming();
    let sources = linked.filter(|_| copy).map(|l| Sources::new(inc, l));
    let blocks = pull_blocks(topo, linked);
    let direct = linked.is_none() || sources.is_some();

    // Dangling nodes (zero out-strength), listed once — see the unweighted kernel.
    let dangling_nodes: Vec<usize> = (0..width).filter(|&u| out_str[u] <= 0.0).collect();

    if inc.is_packed() {
        return power_iterate(
            n,
            linked,
            params,
            &dangling_nodes,
            None,
            pull(&blocks, params.damping, |c, rank| {
                pull_packed_weighted(inc, node(c), mask, |v, e| {
                    let v = at(v);
                    let os = out_str[v];
                    (os > 0.0).then(|| weights[e as usize] * rank[v] / os)
                })
            }),
        );
    }
    power_iterate(
        n,
        linked,
        params,
        &dangling_nodes,
        None,
        pull(&blocks, params.damping, |c, rank| {
            let u = node(c);
            let mut acc = 0.0;
            // In-neighbours and their edge rows are aligned element-for-element.
            let (nbrs, edges) = pulled_from(inc, sources.as_ref(), c, u, true);
            for (&v, &e) in nbrs.iter().zip(edges) {
                if !mask.is_none_or(|m| m.keep(e)) {
                    continue;
                }
                let v = if direct { v as usize } else { at(v) };
                let os = out_str[v];
                if os > 0.0 {
                    acc += weights[e as usize] * rank[v] / os;
                }
            }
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
        let pr = pagerank(&t, None, PageRankParams::default());
        let sum: f64 = pr.iter().sum();
        assert!((sum - 1.0).abs() < 1e-6, "sum was {sum}");
        // The hub everyone points at should outrank every other node.
        let hub = pr[2];
        assert!(pr.iter().enumerate().all(|(i, &v)| i == 2 || v < hub));
    }

    #[test]
    fn empty_graph_is_empty() {
        let t = Topology::build(0, vec![], vec![]);
        assert!(pagerank(&t, None, PageRankParams::default()).is_empty());
    }

    #[test]
    fn weight_shifts_rank_toward_the_heavier_target() {
        // Node 0 splits between 1 and 2 (edge rows 0 and 1); 1 and 2 are sinks
        // pointing back at 0 so mass recirculates. Weighting the 0->2 edge far
        // heavier should make node 2 outrank node 1.
        let t = Topology::build(3, vec![0, 0, 1, 2], vec![1, 2, 0, 0]);
        let uniform = pagerank_weighted(&t, &[1.0, 1.0, 1.0, 1.0], None, PageRankParams::default());
        assert!(
            (uniform[1] - uniform[2]).abs() < 1e-9,
            "uniform ties 1 and 2"
        );

        // rows: 0=(0->1), 1=(0->2), 2=(1->0), 3=(2->0). Make 0->2 heavy.
        let weighted =
            pagerank_weighted(&t, &[1.0, 9.0, 1.0, 1.0], None, PageRankParams::default());
        assert!(weighted[2] > weighted[1], "heavier 0->2 lifts node 2");
        let sum: f64 = weighted.iter().sum();
        assert!((sum - 1.0).abs() < 1e-6, "sum was {sum}");
    }

    fn bits(v: &[f64]) -> Vec<u64> {
        v.iter().map(|x| x.to_bits()).collect()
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
                                    bits(&pagerank_gathered(t, params, linked)),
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
                                    bits(&pagerank_pushed(t, params, linked, budget)),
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
                    let full_w = pagerank_weighted_over(&t, &w, mask, params, None, false);
                    for copy in [false, true] {
                        assert_eq!(
                            bits(&pagerank_over(&t, mask, params, Some(&linked), copy)),
                            bits(&full),
                            "seed {seed}, masked {}, copy {copy}",
                            mask.is_some()
                        );
                        assert_eq!(
                            bits(&pagerank_weighted_over(
                                &t,
                                &w,
                                mask,
                                params,
                                Some(&linked),
                                copy
                            )),
                            bits(&full_w),
                            "weighted: seed {seed}, masked {}, copy {copy}",
                            mask.is_some()
                        );
                    }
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
        let pr = pagerank(&t, None, params);
        // After one iteration from uniform 1/n: the dangling nodes are 4 and
        // the five isolated ones, each holding 1/n.
        let want = (1.0 - d) / n + d * (6.0 / n) / n;
        for &r in &pr[5..] {
            assert!((r - want).abs() < 1e-15, "{r} != {want}");
        }
        assert!(pr[5..].iter().all(|&r| r.to_bits() == pr[5].to_bits()));
    }

    #[test]
    fn zero_weight_out_edges_are_dangling() {
        // 0 -> 1 with weight 0 makes node 0 effectively dangling (no out-strength).
        let t = Topology::build(2, vec![0], vec![1]);
        let pr = pagerank_weighted(&t, &[0.0], None, PageRankParams::default());
        let sum: f64 = pr.iter().sum();
        assert!((sum - 1.0).abs() < 1e-6, "sum was {sum}");
    }
}
