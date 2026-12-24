//! Betweenness centrality — Brandes' algorithm.
//!
//! For each source, a BFS records the number of shortest paths (`sigma`) and the
//! predecessor DAG; a reverse pass over the BFS order accumulates each node's
//! dependency. Ported from the canonical Brandes formulation (spec §Algorithm
//! kernels — "do not invent these"). Directed: paths follow out-edges and ordered
//! pairs `(s, t)` are counted once, so there is no final halving.
//!
//! **Multiplicity:** `sigma` is incremented per CSR slot, so parallel edges count
//! as distinct shortest paths — a multigraph's scores therefore differ from a
//! simple-graph reference (e.g. NetworkX). The weighted variant
//! ([`betweenness_weighted`]) counts equal-cost alternate paths as ties only when
//! their total costs are *exactly* float-equal.
//!
//! Exact is `O(n · m)`. `sample = Some(frac)` runs Brandes from a `seed`-derived
//! random subset of `⌈frac · n⌉` sources and scales the result by `n / k` (the
//! Brandes–Pich estimator); a random subset (not a layout-correlated stride) is
//! unbiased, and the seed makes it reproducible. Sources run in parallel over
//! fixed-size chunks whose partial vectors are combined in a fixed order, so the
//! total is identical run to run at any thread count.
//!
//! An isolated node is on no path and its betweenness is exactly `0.0`. When
//! most nodes are isolated, the totals and the partial vectors are kept for
//! the linked nodes only: the same sums in the same order, without the work
//! and memory per node of every chunk (URSA-82, see [`source_chunks`]). The
//! per-source scratch stays one slot per node: a pass reads it on every edge
//! visit, and looking a compact slot up there cost more than it saved.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::parallel::*;

use super::bfs::{TentativeDistances, TotalF64};
use super::closeness::{EveryNode, NodeSlots};
use super::linked::Linked;
use super::rng::{sampled_order, DEFAULT_SEED};
use crate::topology::{Direction, EdgeMask, Topology};

/// Brandes chunk size: each chunk of this many sources is summed into its own
/// partial in source order, and the partials are summed in chunk order. This
/// fixed two-level grouping *is* the summation order the results are pinned to,
/// so it must not change with the thread count.
const SRC_CHUNK: usize = 64;

/// The nodes a pass counts shortest paths to (URSA-192).
pub(super) trait Targets: Sync {
    /// 1 if paths that end at `w` count, 0 if not.
    fn counts(&self, w: u32) -> f64;
}

/// Paths to every node count: betweenness proper.
pub(super) struct EveryTarget;

impl Targets for EveryTarget {
    #[inline(always)]
    fn counts(&self, _: u32) -> f64 {
        1.0
    }
}

/// Only paths to these nodes count, one flag per node.
pub(super) struct TargetSet(Vec<f64>);

impl TargetSet {
    pub(super) fn new(n: usize, targets: &[u32]) -> Self {
        let mut counts = vec![0.0; n];
        for &t in targets {
            counts[t as usize] = 1.0;
        }
        TargetSet(counts)
    }
}

impl Targets for TargetSet {
    #[inline(always)]
    fn counts(&self, w: u32) -> f64 {
        self.0[w as usize]
    }
}

/// A set of nodes as a sorted list without repeats: the order its passes are
/// summed in, whatever order the set was given in.
pub(super) fn node_set(nodes: &[u32]) -> Vec<u32> {
    let mut nodes = nodes.to_vec();
    nodes.sort_unstable();
    nodes.dedup();
    nodes
}

/// Per-source Brandes scratch, as [`accumulate_sources`] drives it. After a
/// single-source pass, `order` lists the visited nodes and `delta` holds their
/// dependencies (zero elsewhere) until `reset` returns the scratch to clean.
trait BrandesState {
    fn order(&self) -> &[u32];
    fn delta(&self, w: u32) -> f64;
    fn reset(&mut self);
}

/// Add one source's dependencies (every visited node but the source) into `acc`
/// — the same per-node `+=` the fused reverse pass performs. `acc` is by slot
/// (`at`).
fn fold_source<S: BrandesState>(s: u32, sc: &S, at: &impl NodeSlots, acc: &mut [f64]) {
    for &w in sc.order() {
        if w != s {
            acc[at.slot(w) as usize] += sc.delta(w);
        }
    }
}

/// [`fold_source`] for a whole window of sources at once, in parallel over disjoint
/// node blocks: each node takes its additions from `slots` in source order, so its
/// sum is unchanged. Every node is visited, not just the reached ones — an
/// unreached node's `delta` is exactly `+0.0` and `acc` is never `-0.0` (it starts
/// at `+0.0` and only gains non-negative terms), so those additions leave `acc`
/// bit-for-bit as it was. Worth it when the window reaches much of the graph, where
/// a serial random-access fold would leave the pool idle.
fn fold_dense<S: BrandesState + Sync>(
    slots: &[S],
    batch: &[u32],
    at: &impl NodeSlots,
    acc: &mut [f64],
) {
    acc.par_chunks_mut(FOLD_BLOCK)
        .enumerate()
        .for_each(|(b, block)| {
            let base = b * FOLD_BLOCK;
            for (sc, &s) in slots.iter().zip(batch) {
                for (i, x) in block.iter_mut().enumerate() {
                    let w = at.node((base + i) as u32);
                    if w != s {
                        *x += sc.delta(w);
                    }
                }
            }
        });
}

/// Node-block size for the parallel elementwise folds.
const FOLD_BLOCK: usize = 1 << 14;

/// `bc[x] += acc[x]` for every node, in parallel over disjoint node blocks (each
/// node sees exactly one addition, so the split cannot change any sum).
fn add_into(bc: &mut [f64], acc: &[f64]) {
    bc.par_chunks_mut(FOLD_BLOCK)
        .zip(acc.par_chunks(FOLD_BLOCK))
        .for_each(|(b, a)| {
            for (x, y) in b.iter_mut().zip(a) {
                *x += y;
            }
        });
}

/// Sum per-source Brandes contributions deterministically. Rayon's `fold`/`reduce`
/// combines partials in a work-stealing-dependent order, so the f64 total varies
/// at the ULP level run to run. Here every node's total is pinned to one addition
/// order whatever the thread count: each fixed [`SRC_CHUNK`]-sized chunk of sources
/// is accumulated into a fresh zero partial in source order, and the chunk partials
/// are added into the total in chunk order.
///
/// Two schedules produce that order:
///
/// - **Per chunk** (enough chunks to occupy the pool): chunks run in parallel, a
///   bounded window of `2 × threads` at a time, and each window's partials are
///   added in chunk order before the next window starts — so at most that many
///   `n`-length partials are alive, not one per chunk (`k / 64` of them, ~125 GB
///   for exact betweenness at `n = 1M`). `per_source` adds straight into the
///   chunk's partial.
/// - **Per source** (fewer chunks than threads — e.g. a small `sample`, where one
///   chunk would otherwise run serially): within each chunk, a window of `threads`
///   sources runs in parallel, each leaving its dependencies in its own scratch,
///   and they are folded into the chunk's partial in source order (serially over
///   the reached nodes, or in parallel over node blocks when the window reached
///   much of the graph — [`fold_dense`]). Every scratch of the window is held
///   for the whole run, at 24 bytes per node or more each, so the window is no
///   wider than the pool: one source per thread keeps every thread busy, and a
///   second per thread only doubled the memory (#454). A node's additions are in
///   source order whatever the window, so its width changes no result.
///
/// Scratch (`make_scratch`) is pooled and reused across chunks and windows, so the
/// `n`-sized buffers are allocated once per worker rather than once per chunk;
/// `per_source` touches only the nodes it visits and `reset` restores exactly those,
/// so a reused scratch is indistinguishable from a fresh one.
///
/// `chunks` are the source chunks to run, in order ([`source_chunks`]). The
/// totals and partials are by slot (`at`, [`NodeSlots`]): one per node, or one
/// per linked node; sources and scratch are by node either way.
fn accumulate_sources<S: BrandesState + Send + Sync, A: NodeSlots>(
    at: &A,
    chunks: &[&[u32]],
    make_scratch: impl Fn() -> S + Sync,
    per_source: impl Fn(u32, Option<&mut [f64]>, &mut S) + Sync,
) -> Vec<f64> {
    let n = at.n_slots();
    let threads = current_num_threads();
    let n_chunks = chunks.len();
    let mut bc = vec![0.0f64; n];

    if threads > 1 && n_chunks < threads {
        let window = threads;
        let widest = chunks.iter().map(|chunk| chunk.len()).max().unwrap_or(0);
        let mut slots: Vec<S> = (0..window.min(widest)).map(|_| make_scratch()).collect();
        for &chunk in chunks {
            let mut acc = vec![0.0f64; n];
            for batch in chunk.chunks(window) {
                slots
                    .par_iter_mut()
                    .zip(batch.par_iter())
                    .for_each(|(sc, &s)| {
                        sc.reset();
                        per_source(s, None, sc);
                    });
                let reached: usize = slots
                    .iter()
                    .zip(batch)
                    .map(|(sc, _)| sc.order().len())
                    .sum();
                if reached >= n / 4 {
                    fold_dense(&slots, batch, at, &mut acc);
                } else {
                    for (sc, &s) in slots.iter().zip(batch) {
                        fold_source(s, sc, at, &mut acc);
                    }
                }
            }
            add_into(&mut bc, &acc);
        }
        return bc;
    }

    let pool = std::sync::Mutex::new(Vec::<S>::new());
    let window = 2 * threads;
    for group in chunks.chunks(window) {
        let partials: Vec<Vec<f64>> = group
            .par_iter()
            .map(|chunk| {
                let popped = pool.lock().unwrap().pop();
                let mut sc = popped.unwrap_or_else(&make_scratch);
                let mut acc = vec![0.0f64; n];
                for &s in chunk.iter() {
                    per_source(s, Some(&mut acc), &mut sc);
                    sc.reset();
                }
                pool.lock().unwrap().push(sc);
                acc
            })
            .collect();
        for partial in &partials {
            add_into(&mut bc, partial);
        }
    }
    bc
}

/// Whether the totals and partials should be per linked node: when at most one
/// node in eight is linked. A linked node's slot is then looked up once per
/// node a pass visits ([`Linked::compact`]), which is paid back by the chunks'
/// partials being an eighth the size or less. With a third of the nodes
/// isolated the lookups cost more than that saved (about 9% of the CPU time on
/// an R-MAT graph), so the share is higher than [`Linked::worth_it`]'s
/// (URSA-82).
fn mostly_isolated(linked: &Linked) -> bool {
    linked.len() * 8 <= linked.n()
}

/// The [`SRC_CHUNK`]-sized chunks of `sources` to run, in order.
///
/// The chunks are cut from every source, linked or not, because a node's sum
/// is pinned to that grouping. With `linked`, an isolated source is then left
/// out of its chunk: its pass visits no other node, so it adds nothing to any
/// sum. A chunk left with no source is not run at all: its partial would be
/// all `+0.0`, and adding that changes no total (a total is never `-0.0`: it
/// starts at `+0.0` and gains only non-negative terms). Every linked node
/// therefore sees the additions it saw before, in the same order (URSA-82).
/// `kept` is the storage the chunks borrow.
fn source_chunks<'a>(
    sources: &'a [u32],
    linked: Option<&Linked>,
    kept: &'a mut Vec<u32>,
) -> Vec<&'a [u32]> {
    let Some(linked) = linked else {
        return sources.chunks(SRC_CHUNK).collect();
    };
    let mut ends = Vec::with_capacity(sources.len().div_ceil(SRC_CHUNK));
    for chunk in sources.chunks(SRC_CHUNK) {
        kept.extend(chunk.iter().filter(|&&s| linked.contains(s)));
        ends.push(kept.len());
    }
    let kept: &'a [u32] = kept;
    let mut start = 0;
    let mut chunks = Vec::with_capacity(ends.len());
    for end in ends {
        if end > start {
            chunks.push(&kept[start..end]);
        }
        start = end;
    }
    chunks
}

/// Brandes' reverse dependency accumulation over stored predecessor lists (the
/// weighted pass; the unweighted pass runs the same walk over its packed node
/// state, reading predecessors off the in-adjacency). Walking the Dijkstra settle
/// `order` in reverse, each node folds `(1 + delta[w]) / sigma[w]` back onto its
/// predecessors and (unless it is the source, and when `bc` is given) adds its
/// dependency into `bc`. `delta[w]` is final once `w` is reached in the reverse
/// walk, so a caller passing `bc = None` and folding `delta` afterwards
/// ([`fold_source`]) adds the same values.
///
/// `to` says which nodes' own paths count: `1 + delta[w]` for a `w` that is a
/// target, `delta[w]` for one that is not.
///
/// `order` is iterated without draining, so it still lists the visited nodes for the
/// caller's per-source scratch reset. `bc` is by slot (`at`).
#[allow(clippy::too_many_arguments)]
fn reverse_accumulate(
    s: u32,
    order: &[u32],
    sigma: &[f64],
    delta: &mut [f64],
    preds: &Preds,
    to: &impl Targets,
    at: &impl NodeSlots,
    mut bc: Option<&mut [f64]>,
) {
    for &w in order.iter().rev() {
        let coeff = (to.counts(w) + delta[w as usize]) / sigma[w as usize];
        preds.each(w, |v| {
            delta[v as usize] += sigma[v as usize] * coeff;
        });
        if w != s {
            if let Some(bc) = bc.as_deref_mut() {
                bc[at.slot(w) as usize] += delta[w as usize];
            }
        }
    }
}

/// One node's unweighted Brandes state: its three words. Kept together (rather
/// than as parallel arrays) because both passes touch all three for a node at
/// once: on graphs larger than cache, that is one memory access per visited edge
/// instead of up to three.
///
/// `SIGMA` and `DELTA` are the bits of an `f64`. `DEPTH` is the hop distance
/// plus one, 0 while the node is not reached. So the clean state is all zero
/// bits, and an array of integers rather than a struct is what lets `vec!` take
/// it zeroed from the allocator: a pass writes only the pages it reaches, where
/// filling the scratch wrote 24 bytes per node of the graph for each thread
/// before the first source ran (URSA-100).
type NodeState = [u64; 3];
const SIGMA: usize = 0;
const DELTA: usize = 1;
const DEPTH: usize = 2;

const CLEAN: NodeState = [0; 3];

/// Add `x` to the `f64` whose bits `word` holds.
#[inline(always)]
fn add_to(word: &mut u64, x: f64) {
    *word = (f64::from_bits(*word) + x).to_bits();
}

/// Reusable per-source scratch for unweighted Brandes. Held clean between sources:
/// every source resets exactly the nodes it visited (recorded in `order`, which
/// also serves as the BFS queue) back to the initial state, so the next source sees
/// the same buffers a fresh allocation would give — no re-zeroing of untouched
/// nodes, no re-allocation.
struct BrandesScratch {
    node: Vec<NodeState>,
    order: Vec<u32>,
}

impl BrandesScratch {
    fn new(n: usize) -> Self {
        BrandesScratch {
            node: vec![CLEAN; n],
            order: Vec::new(),
        }
    }
}

impl BrandesState for BrandesScratch {
    fn order(&self) -> &[u32] {
        &self.order
    }
    fn delta(&self, w: u32) -> f64 {
        f64::from_bits(self.node[w as usize][DELTA])
    }
    fn reset(&mut self) {
        for &w in self.order.iter() {
            self.node[w as usize] = CLEAN;
        }
        self.order.clear();
    }
}

/// Each node's shortest-path predecessors in one weighted Brandes pass,
/// in flat arrays (URSA-106): a list per node, linked through one buffer for
/// the pass, rather than a `Vec` per node with an allocation of its own. A
/// node's list is read newest first; within one node the order does not
/// change the result, since each predecessor receives the same value.
struct Preds {
    /// The newest entry of each node's list, plus one; [`Preds::NONE`] (zero)
    /// for an empty list, so a clean array is zeroed memory (URSA-100).
    head: Vec<u32>,
    /// Each entry: a predecessor, and the entry after it in its list (as
    /// `head` names it).
    entries: Vec<(u32, u32)>,
}

impl Preds {
    const NONE: u32 = 0;

    fn new(n: usize) -> Self {
        Preds {
            head: vec![Self::NONE; n],
            entries: Vec::new(),
        }
    }

    /// Add `v` to `w`'s predecessors.
    #[inline(always)]
    fn push(&mut self, w: u32, v: u32) {
        self.entries.push((v, self.head[w as usize]));
        let at = u32::try_from(self.entries.len()).expect("predecessor entries fit a u32");
        self.head[w as usize] = at;
    }

    /// Forget `w`'s predecessors (a strictly shorter path was found). Their
    /// entries stay in the buffer, unread, until the pass's reset.
    #[inline(always)]
    fn clear(&mut self, w: u32) {
        self.head[w as usize] = Self::NONE;
    }

    /// `f(v)` for each predecessor `v` of `w`.
    #[inline(always)]
    fn each(&self, w: u32, mut f: impl FnMut(u32)) {
        let mut at = self.head[w as usize];
        while at != Self::NONE {
            let (v, next) = self.entries[at as usize - 1];
            f(v);
            at = next;
        }
    }

    /// Clean for the next pass, which reached only the nodes of `order`.
    fn reset(&mut self, order: &[u32]) {
        for &w in order {
            self.head[w as usize] = Self::NONE;
        }
        self.entries.clear();
    }
}

/// Reusable per-source scratch for weighted (Dijkstra) Brandes. Clean is all
/// zero bits, as the unweighted scratch's ([`NodeState`]).
struct BrandesWeightedScratch {
    dist: TentativeDistances,
    sigma: Vec<f64>,
    delta: Vec<f64>,
    preds: Preds,
    order: Vec<u32>,
    settled: Vec<bool>,
    heap: BinaryHeap<Reverse<(TotalF64, u32)>>,
}

impl BrandesWeightedScratch {
    fn new(n: usize) -> Self {
        BrandesWeightedScratch {
            dist: TentativeDistances::new(n),
            sigma: vec![0.0f64; n],
            delta: vec![0.0f64; n],
            preds: Preds::new(n),
            order: Vec::new(),
            settled: vec![false; n],
            heap: BinaryHeap::new(),
        }
    }
}

impl BrandesState for BrandesWeightedScratch {
    fn order(&self) -> &[u32] {
        &self.order
    }
    fn delta(&self, w: u32) -> f64 {
        self.delta[w as usize]
    }
    fn reset(&mut self) {
        // The heap is already drained by the Dijkstra loop.
        for &w in self.order.iter() {
            let wi = w as usize;
            self.dist.clear(w);
            self.sigma[wi] = 0.0;
            self.delta[wi] = 0.0;
            self.settled[wi] = false;
        }
        self.preds.reset(&self.order);
        self.order.clear();
    }
}

/// The fewest sources a filtered graph's Brandes passes are run for over a
/// copy of its kept edges ([`Topology::kept_edges`], URSA-101) rather than
/// testing the mask on every edge of every pass. The copy is one pass over
/// the edges, so it pays from a few sources; below this, a sampled run's
/// passes are few enough to test the mask in.
pub(super) const KEPT_MIN_SOURCES: usize = 4;

/// Betweenness centrality per node (directed, following out-edges). See the
/// module docs for the exact-vs-`sample` behaviour and scaling.
pub fn betweenness(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    sample: Option<f64>,
    seed: Option<u64>,
) -> Vec<f64> {
    betweenness_over(topo, mask, sample, seed, None)
}

/// [`betweenness`], or [`betweenness_weighted`] with `weights`, counting the
/// two ends of a path as on it (NetworkX's `endpoints=True`, URSA-192): each
/// source's pass also adds, for every other node it reaches, 1 to that node
/// and 1 to the source.
pub fn betweenness_with_endpoints(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    sample: Option<f64>,
    seed: Option<u64>,
) -> Vec<f64> {
    let n = topo.n_nodes();
    let sources = sample_sources(topo, sample, seed);
    // Whole numbers, so the total is the same in whatever order the passes
    // add to it.
    let ends: Vec<AtomicU64> = (0..n).map(|_| AtomicU64::new(0)).collect();
    let between = passes(
        topo,
        weights,
        mask,
        &sources,
        &EveryTarget,
        Some(&ends),
        None,
    );
    let total = between
        .into_iter()
        .zip(ends)
        .map(|(b, e)| b + e.into_inner() as f64)
        .collect();
    scaled(total, sources.len(), sample)
}

/// Betweenness counting only the shortest paths from a node of `sources` to a
/// node of `targets` (NetworkX's `betweenness_centrality_subset`, URSA-192),
/// by ordered pair as [`betweenness`]: one pass per source, and none for the
/// other nodes. The two are sets: a repeat counts once, and a node may be in
/// both. `weights` is as in [`betweenness_weighted`]; `None` counts edges.
pub fn betweenness_subset(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    sources: &[u32],
    targets: &[u32],
) -> Vec<f64> {
    let to = TargetSet::new(topo.n_nodes(), targets);
    let sources = match targets {
        [] => Vec::new(),
        _ => node_set(sources),
    };
    passes(topo, weights, mask, &sources, &to, None, None)
}

/// [`betweenness`]. `compact` says whether the totals and partials are kept
/// for the linked nodes only (`None`: when most nodes are isolated,
/// [`mostly_isolated`]); the results are the same either way, which the tests
/// check.
fn betweenness_over(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    sample: Option<f64>,
    seed: Option<u64>,
    compact: Option<bool>,
) -> Vec<f64> {
    let sources = sample_sources(topo, sample, seed);
    let bc = passes(topo, None, mask, &sources, &EveryTarget, None, compact);
    scaled(bc, sources.len(), sample)
}

/// A sample's estimate from `k` sources, scaled by `n / k`.
fn scaled(bc: Vec<f64>, k: usize, sample: Option<f64>) -> Vec<f64> {
    if sample.is_none() || k == 0 {
        return bc;
    }
    let scale = bc.len() as f64 / k as f64;
    bc.into_iter().map(|x| x * scale).collect()
}

/// Count the ends of the paths of the pass from `s`, which visited `order`:
/// one path to each other node, which has two.
fn count_ends(ends: Option<&[AtomicU64]>, s: u32, order: &[u32]) {
    let Some(ends) = ends else { return };
    for &w in order {
        let paths = match w == s {
            true => order.len() as u64 - 1,
            false => 1,
        };
        ends[w as usize].fetch_add(paths, Ordering::Relaxed);
    }
}

/// The dependencies of a pass from each of `sources` on every node, added up
/// in the pinned order (see [`accumulate_sources`]), over the paths `to`
/// counts: unweighted, or by least total weight with `weights`. With `ends`,
/// each path's two ends are counted there. `compact` is as in
/// [`betweenness_over`].
fn passes(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    sources: &[u32],
    to: &impl Targets,
    ends: Option<&[AtomicU64]>,
    compact: Option<bool>,
) -> Vec<f64> {
    if let Some(w) = weights {
        assert_eq!(
            w.len(),
            topo.n_edges(),
            "weights length must equal the edge count"
        );
    }
    let n = topo.n_nodes();
    if sources.is_empty() {
        return vec![0.0; n];
    }
    if let Some(m) = mask.filter(|_| sources.len() >= KEPT_MIN_SOURCES) {
        // The same sources over the kept edges alone (URSA-101), which
        // number the nodes as `topo` does.
        let kept = topo.kept_edges(m);
        let weights = weights.map(|w| kept.gather(w));
        return passes(
            &kept.topology,
            weights.as_deref(),
            None,
            sources,
            to,
            ends,
            compact,
        );
    }
    let linked = Linked::of(topo, mask);
    if compact.unwrap_or_else(|| mostly_isolated(&linked)) {
        let mut kept = Vec::new();
        let chunks = source_chunks(sources, Some(&linked), &mut kept);
        let bc = run_chunks(topo, weights, mask, &chunks, to, &linked, ends);
        linked.expand(&bc, |_| 0.0)
    } else {
        let mut kept = Vec::new();
        let chunks = source_chunks(sources, None, &mut kept);
        run_chunks(topo, weights, mask, &chunks, to, &EveryNode(n), ends)
    }
}

/// [`passes`] of the source chunks `chunks`, its totals by slot (`at`).
fn run_chunks<A: NodeSlots>(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    chunks: &[&[u32]],
    to: &impl Targets,
    at: &A,
    ends: Option<&[AtomicU64]>,
) -> Vec<f64> {
    let n = topo.n_nodes();
    match weights {
        None => {
            // The reverse pass reads predecessors off the in-adjacency; build
            // the cached transpose here, not inside the parallel loop.
            topo.incoming();
            accumulate_sources(
                at,
                chunks,
                || BrandesScratch::new(n),
                |s, acc, sc| {
                    brandes_from(topo, mask, to, at, s, acc, sc);
                    count_ends(ends, s, &sc.order);
                },
            )
        }
        Some(w) => accumulate_sources(
            at,
            chunks,
            || BrandesWeightedScratch::new(n),
            |s, acc, sc| {
                brandes_from_weighted(topo, w, mask, to, at, s, acc, sc);
                count_ends(ends, s, &sc.order);
            },
        ),
    }
}

/// One Brandes single-source pass, accumulating dependencies into `bc` (or, with
/// `bc = None`, leaving them in `sc.delta` for [`fold_source`]). `sc` is reusable
/// scratch, clean on entry; the caller resets it ([`BrandesState::reset`]) before
/// the next source. `order` doubles as the BFS queue (a head index walks it), which
/// dequeues in exactly the order a separate FIFO would.
///
/// Predecessors are not stored: `v` is a shortest-path predecessor of `w` exactly
/// when a kept edge `v -> w` has `dist[v] == dist[w] - 1`, so the reverse pass reads
/// them off the in-adjacency (one entry per edge slot, so parallel edges still count
/// once each). That visits a node's predecessors in in-CSR order rather than BFS
/// order, but within one `w` each predecessor's `delta` receives the same value, so
/// every node's `delta` still sees the same additions in the same order. The
/// traversal order and reverse-accumulation sum order are unchanged from the
/// allocate-per-source version, so the result is byte-identical (the determinism
/// guarantee this kernel is held to). `bc` is by slot (`at`); the scratch is by
/// node.
fn brandes_from(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    to: &impl Targets,
    at: &impl NodeSlots,
    s: u32,
    mut bc: Option<&mut [f64]>,
    sc: &mut BrandesScratch,
) {
    let BrandesScratch { node, order } = sc;

    node[s as usize][DEPTH] = 1;
    node[s as usize][SIGMA] = 1.0f64.to_bits();
    order.push(s);

    let mut head = 0;
    while head < order.len() {
        let v = order[head];
        head += 1;
        let [sv, _, dv] = node[v as usize];
        let sv = f64::from_bits(sv);
        // Visit each out-neighbour `w`; under a mask, masked-out rows are skipped
        // (the subgraph's shortest-path counts).
        topo.for_each_neighbor(v, Direction::Out, mask, |w| {
            let nw = &mut node[w as usize];
            // First time we reach w: set its depth and enqueue.
            if nw[DEPTH] == 0 {
                nw[DEPTH] = dv + 1;
                order.push(w);
            }
            // w is one hop further along a shortest path through v.
            if nw[DEPTH] == dv + 1 {
                add_to(&mut nw[SIGMA], sv);
            }
        });
    }

    // Reverse accumulation of dependencies — `reverse_accumulate`'s walk, over the
    // packed node state. The source is `order[0]`; it has no predecessors and no
    // dependency of its own, so the walk stops before it.
    for &w in order[1..].iter().rev() {
        let [sw, dw, dpw] = node[w as usize];
        let (sw, dw) = (f64::from_bits(sw), f64::from_bits(dw));
        let coeff = (to.counts(w) + dw) / sw;
        topo.for_each_neighbor(w, Direction::In, mask, |v| {
            let nv = &mut node[v as usize];
            // `w` is not the source, so `dpw - 1` is at least 1: never the depth
            // of a node not reached.
            if nv[DEPTH] == dpw - 1 {
                let sigma = f64::from_bits(nv[SIGMA]);
                add_to(&mut nv[DELTA], sigma * coeff);
            }
        });
        if let Some(bc) = bc.as_deref_mut() {
            bc[at.slot(w) as usize] += dw;
        }
    }
}

/// Weighted betweenness centrality (Dijkstra-based Brandes). As [`betweenness`],
/// but shortest paths are minimum total edge weight; `weights[e]` is the weight of
/// edge row `e` (non-negative; `len == n_edges`). Ties (equal-cost alternate
/// paths) are counted when their total costs are exactly equal.
pub fn betweenness_weighted(
    topo: &Topology,
    weights: &[f64],
    mask: Option<&EdgeMask>,
    sample: Option<f64>,
    seed: Option<u64>,
) -> Vec<f64> {
    betweenness_weighted_over(topo, weights, mask, sample, seed, None)
}

/// [`betweenness_weighted`]; `compact` is as in [`betweenness_over`].
fn betweenness_weighted_over(
    topo: &Topology,
    weights: &[f64],
    mask: Option<&EdgeMask>,
    sample: Option<f64>,
    seed: Option<u64>,
    compact: Option<bool>,
) -> Vec<f64> {
    let sources = sample_sources(topo, sample, seed);
    let to = &EveryTarget;
    let bc = passes(topo, Some(weights), mask, &sources, to, None, compact);
    scaled(bc, sources.len(), sample)
}

/// One weighted Brandes single-source pass: Dijkstra settles nodes in
/// non-decreasing distance, recording shortest-path counts (`sigma`) and
/// predecessors, then a reverse pass over the settle order accumulates
/// dependencies into `bc` (or leaves them in `sc.delta` when `bc` is `None`). `sc`
/// is reusable scratch, clean on entry and reset by the caller — byte-identical to
/// the allocate-per-source version. `bc` is by slot (`at`); the scratch is by
/// node.
#[allow(clippy::too_many_arguments)]
fn brandes_from_weighted(
    topo: &Topology,
    weights: &[f64],
    mask: Option<&EdgeMask>,
    to: &impl Targets,
    at: &impl NodeSlots,
    s: u32,
    bc: Option<&mut [f64]>,
    sc: &mut BrandesWeightedScratch,
) {
    let out = topo.out();
    let BrandesWeightedScratch {
        dist,
        sigma,
        delta,
        preds,
        order,
        settled,
        heap,
    } = sc;

    dist.set(s, 0.0);
    sigma[s as usize] = 1.0;
    heap.push(Reverse((TotalF64(0.0), s)));

    // A compressed adjacency's neighbours, decoded (#173).
    let mut nbuf = Vec::new();
    while let Some(Reverse((TotalF64(du), u))) = heap.pop() {
        if settled[u as usize] {
            continue;
        }
        settled[u as usize] = true;
        order.push(u);
        for (&w_node, &e) in out.neighbors_in(u, &mut nbuf).iter().zip(out.edge_ids(u)) {
            if !mask.is_none_or(|m| m.keep(e)) {
                continue; // edge not in the subgraph
            }
            if settled[w_node as usize] {
                continue;
            }
            let nd = du + weights[e as usize];
            let known = dist.get(w_node);
            if nd < known {
                // Strictly shorter: reset counts and predecessors.
                dist.set(w_node, nd);
                sigma[w_node as usize] = sigma[u as usize];
                preds.clear(w_node);
                preds.push(w_node, u);
                heap.push(Reverse((TotalF64(nd), w_node)));
            } else if nd == known {
                // Equal-cost alternate path: accumulate.
                sigma[w_node as usize] += sigma[u as usize];
                preds.push(w_node, u);
            }
        }
    }

    // Reverse accumulation over the settle order (shared with the unweighted pass).
    reverse_accumulate(s, order, sigma, delta, preds, to, at, bc);
}

/// `None` → every node; `Some(frac)` → a deterministic, seed-derived random subset
/// of `⌈frac · n⌉` sources, at least one when `n > 0`.
///
/// A `seed`-derived random subset (not an evenly-strided one): dense index order is
/// first-seen input order, which correlates with data layout (files sorted by
/// community / crawl order), so a stride would be a *biased* sample for the
/// Brandes–Pich `n/k` estimator. [`sampled_order`] is unbiased, still fully
/// reproducible given the seed, and costs `O(k)`, not a shuffle of every node
/// (URSA-100). The subset is drawn over the
/// original node ids ([`Topology::original_ids`]), so a locality relabel
/// (#172) samples the same nodes.
pub(super) fn sample_sources(topo: &Topology, frac: Option<f64>, seed: Option<u64>) -> Vec<u32> {
    let n = topo.n_nodes();
    match frac {
        None => (0..n as u32).collect(),
        Some(f) => {
            let f = f.clamp(0.0, 1.0);
            let k = (((n as f64) * f).ceil() as usize).max(1).min(n);
            if k == 0 {
                return Vec::new();
            }
            sampled_order(n, k, seed.unwrap_or(DEFAULT_SEED))
                .into_iter()
                .map(|o| topo.node_of_original(o))
                .collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn betweenness_of_a_directed_line() {
        // 0->1->2->3->4. Node v lies between every ordered pair (s, t) with
        // s < v < t: bc = [0, 3, 4, 3, 0].
        let t = Topology::build(5, vec![0, 1, 2, 3], vec![1, 2, 3, 4]);
        let bc = betweenness(&t, None, None, None);
        assert_eq!(bc, vec![0.0, 3.0, 4.0, 3.0, 0.0]);
    }

    /// Small graphs with ties, parallel rows and a self-loop, with weights.
    fn subset_case() -> (Topology, Vec<f64>) {
        let src = vec![0, 0, 1, 2, 3, 3, 4, 5, 1, 6, 2, 2];
        let dst = vec![1, 2, 3, 3, 4, 5, 5, 0, 4, 0, 3, 2];
        let w = vec![1.0, 2.0, 2.0, 1.0, 1.0, 2.0, 1.0, 1.0, 3.0, 0.5, 1.0, 1.0];
        (Topology::build(8, src, dst), w)
    }

    #[test]
    fn a_subset_adds_up_its_pairs() {
        let (t, w) = subset_case();
        let mask = EdgeMask::from_bools(&[
            true, true, true, true, true, false, true, true, true, true, true, true,
        ]);
        let every: Vec<u32> = (0..8).collect();
        for weights in [None, Some(w.as_slice())] {
            for m in [None, Some(&mask)] {
                let subset = |s: &[u32], to: &[u32]| betweenness_subset(&t, weights, m, s, to);
                let full = match weights {
                    None => betweenness(&t, m, None, None),
                    Some(w) => betweenness_weighted(&t, w, m, None, None),
                };
                assert_eq!(subset(&every, &every), full);
                let (from, to) = ([6, 0, 1, 0, 5], [4, 5, 3, 5]);
                let mut sum = [0.0; 8];
                for s in [0, 1, 5, 6] {
                    for x in [3, 4, 5] {
                        for (a, b) in sum.iter_mut().zip(subset(&[s], &[x])) {
                            *a += b;
                        }
                    }
                }
                for (a, b) in subset(&from, &to).iter().zip(sum) {
                    assert!((a - b).abs() < 1e-12, "{a} vs {b}");
                }
                assert_eq!(subset(&from, &[]), vec![0.0; 8]);
                assert_eq!(subset(&[], &to), vec![0.0; 8]);
            }
        }
    }

    #[test]
    fn endpoints_count_the_pairs_a_node_ends() {
        // 0->1->2 and an isolated 3: 0 ends two paths, 1 ends two and is
        // inside one, 2 ends two.
        let t = Topology::build(4, vec![0, 1], vec![1, 2]);
        for weights in [None, Some([1.0, 1.0].as_slice())] {
            assert_eq!(
                betweenness_with_endpoints(&t, weights, None, None, None),
                vec![2.0, 3.0, 2.0, 0.0]
            );
        }
        // A sample of every source is the exact value.
        assert_eq!(
            betweenness_with_endpoints(&t, None, None, Some(1.0), Some(7)),
            vec![2.0, 3.0, 2.0, 0.0]
        );
    }

    #[test]
    fn diamond_splits_paths_evenly() {
        // 0->1, 0->2, 1->3, 2->3: two shortest 0->3 paths, so nodes 1 and 2 each
        // carry half the (0,3) pair -> 0.5 apiece; endpoints 0 and 3 carry none.
        let t = Topology::build(4, vec![0, 0, 1, 2], vec![1, 2, 3, 3]);
        let bc = betweenness(&t, None, None, None);
        assert_eq!(bc[0], 0.0);
        assert_eq!(bc[3], 0.0);
        assert!((bc[1] - 0.5).abs() < 1e-12, "got {}", bc[1]);
        assert!((bc[2] - 0.5).abs() < 1e-12, "got {}", bc[2]);
    }

    #[test]
    fn weighted_routes_dependency_through_the_cheap_node() {
        // Diamond 0->1->3 and 0->2->3. Equal weights split the (0,3) pair evenly
        // (0.5 each). Make the 0->1->3 route strictly cheaper and all of it flows
        // through node 1; node 2 carries none.
        // edge rows: 0=(0->1),1=(0->2),2=(1->3),3=(2->3)
        let t = Topology::build(4, vec![0, 0, 1, 2], vec![1, 2, 3, 3]);
        let even = betweenness_weighted(&t, &[1.0, 1.0, 1.0, 1.0], None, None, None);
        assert!((even[1] - 0.5).abs() < 1e-12 && (even[2] - 0.5).abs() < 1e-12);

        let cheap_left = betweenness_weighted(&t, &[1.0, 5.0, 1.0, 5.0], None, None, None);
        assert!((cheap_left[1] - 1.0).abs() < 1e-12, "got {}", cheap_left[1]);
        assert!(cheap_left[2].abs() < 1e-12, "got {}", cheap_left[2]);
    }

    #[test]
    fn sample_scales_and_stays_bounded() {
        let t = Topology::build(5, vec![0, 1, 2, 3], vec![1, 2, 3, 4]);
        // A partial-source estimate is non-negative and finite; the middle node
        // still ranks at or above the endpoints.
        let bc = betweenness(&t, None, Some(0.5), Some(7));
        assert!(bc.iter().all(|&x| x >= 0.0 && x.is_finite()));
        assert!(bc[2] >= bc[0]);
    }

    #[test]
    fn empty_graph_is_empty() {
        let t = Topology::build(0, vec![], vec![]);
        assert!(betweenness(&t, None, None, None).is_empty());
    }

    #[test]
    fn directed_cycle_is_vertex_symmetric_across_chunks() {
        // An 80-node directed cycle is vertex-transitive, so every node has the
        // *same* betweenness. 80 > the 64-source accumulation chunk, so this
        // exercises per-source scratch reuse both within and across chunks; a
        // missed reset between sources would make the values diverge.
        let n = 80u32;
        let src: Vec<u32> = (0..n).collect();
        let dst: Vec<u32> = (0..n).map(|i| (i + 1) % n).collect();
        let t = Topology::build(n as usize, src, dst);
        let bc = betweenness(&t, None, None, None);
        assert_eq!(bc.len(), n as usize);
        for &x in &bc {
            assert!(
                (x - bc[0]).abs() < 1e-9,
                "cycle betweenness must be uniform"
            );
        }
        assert!(bc[0] > 0.0);
    }

    /// The pre-#176 kernel, verbatim in its summation order: a fresh allocation per
    /// source, a FIFO queue, stored predecessor lists, per-64-source chunk partials
    /// summed serially in chunk order. The optimised kernel must match it exactly.
    fn reference(
        t: &Topology,
        w: Option<&[f64]>,
        mask: Option<&EdgeMask>,
        sample: Option<f64>,
        seed: Option<u64>,
    ) -> Vec<f64> {
        use std::collections::VecDeque;
        let n = t.n_nodes();
        let out = t.out();
        let sources = sample_sources(t, sample, seed);
        let mut bc = vec![0.0f64; n];
        for chunk in sources.chunks(SRC_CHUNK) {
            let mut acc = vec![0.0f64; n];
            for &s in chunk {
                let mut sigma = vec![0.0f64; n];
                let mut delta = vec![0.0f64; n];
                let mut preds: Vec<Vec<u32>> = vec![Vec::new(); n];
                let mut order = Vec::new();
                sigma[s as usize] = 1.0;
                let kept = |e: u32| mask.is_none_or(|m| m.keep(e));
                // A compressed adjacency's neighbours, decoded (#173).
                let mut nbuf = Vec::new();
                match w {
                    None => {
                        let mut dist = vec![-1i64; n];
                        dist[s as usize] = 0;
                        let mut queue = VecDeque::from([s]);
                        while let Some(v) = queue.pop_front() {
                            order.push(v);
                            let dv = dist[v as usize];
                            // Edge rows only under a mask (#170).
                            let ids = mask.map(|_| out.edge_ids(v));
                            for (i, &x) in out.neighbors_in(v, &mut nbuf).iter().enumerate() {
                                if ids.is_some_and(|ids| !kept(ids[i])) {
                                    continue;
                                }
                                if dist[x as usize] < 0 {
                                    dist[x as usize] = dv + 1;
                                    queue.push_back(x);
                                }
                                if dist[x as usize] == dv + 1 {
                                    sigma[x as usize] += sigma[v as usize];
                                    preds[x as usize].push(v);
                                }
                            }
                        }
                    }
                    Some(wt) => {
                        let mut dist = vec![f64::INFINITY; n];
                        let mut settled = vec![false; n];
                        let mut heap = BinaryHeap::new();
                        dist[s as usize] = 0.0;
                        heap.push(Reverse((TotalF64(0.0), s)));
                        while let Some(Reverse((TotalF64(du), u))) = heap.pop() {
                            if std::mem::replace(&mut settled[u as usize], true) {
                                continue;
                            }
                            order.push(u);
                            let nb = out.neighbors_in(u, &mut nbuf);
                            for (&x, &e) in nb.iter().zip(out.edge_ids(u)) {
                                if !kept(e) || settled[x as usize] {
                                    continue;
                                }
                                let nd = du + wt[e as usize];
                                if nd < dist[x as usize] {
                                    dist[x as usize] = nd;
                                    sigma[x as usize] = sigma[u as usize];
                                    preds[x as usize] = vec![u];
                                    heap.push(Reverse((TotalF64(nd), x)));
                                } else if nd == dist[x as usize] {
                                    sigma[x as usize] += sigma[u as usize];
                                    preds[x as usize].push(u);
                                }
                            }
                        }
                    }
                }
                for &x in order.iter().rev() {
                    let coeff = (1.0 + delta[x as usize]) / sigma[x as usize];
                    for &v in &preds[x as usize] {
                        delta[v as usize] += sigma[v as usize] * coeff;
                    }
                    if x != s {
                        acc[x as usize] += delta[x as usize];
                    }
                }
            }
            for (b, a) in bc.iter_mut().zip(&acc) {
                *b += a;
            }
        }
        if sample.is_some() {
            let scale = n as f64 / sources.len() as f64;
            bc.iter_mut().for_each(|x| *x *= scale);
        }
        bc
    }

    /// A deterministic pseudo-random multigraph (parallel edges and self-loops
    /// included) with float weights, from a hand-rolled LCG.
    fn lcg_graph(n: usize, m: usize) -> (Topology, Vec<f64>) {
        let mut state: u64 = 0x2545_F491_4F6C_DD1D;
        let mut next = move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as u32
        };
        let (mut src, mut dst, mut wt) = (Vec::new(), Vec::new(), Vec::new());
        for _ in 0..m {
            src.push(next() % n as u32);
            dst.push(next() % n as u32);
            // Few distinct weights, so equal-cost ties actually occur.
            wt.push(0.5 + (next() % 4) as f64 * 0.25);
        }
        (Topology::build(n, src, dst), wt)
    }

    #[test]
    fn matches_the_reference_kernel_bit_for_bit() {
        // Dense (each source reaches most nodes) and sparse (small reaches) graphs;
        // exact, single-chunk and multi-chunk samples, so both accumulation
        // schedules and both fold paths run; with and without a mask.
        for (n, m) in [(300, 2400), (600, 500)] {
            let (t, wt) = lcg_graph(n, m);
            let keep: Vec<bool> = (0..m).map(|e| e % 5 != 0).collect();
            let mask = EdgeMask::from_bools(&keep);
            for sample in [None, Some(0.05), Some(0.3)] {
                for mk in [None, Some(&mask)] {
                    assert_eq!(
                        betweenness(&t, mk, sample, Some(3)),
                        reference(&t, None, mk, sample, Some(3)),
                        "unweighted n={n} sample={sample:?} masked={}",
                        mk.is_some()
                    );
                    assert_eq!(
                        betweenness_weighted(&t, &wt, mk, sample, Some(3)),
                        reference(&t, Some(&wt), mk, sample, Some(3)),
                        "weighted n={n} sample={sample:?} masked={}",
                        mk.is_some()
                    );
                }
            }
        }
    }

    #[test]
    fn over_the_linked_nodes_matches_the_reference_bit_for_bit() {
        // 3203 nodes of which 200 can have an edge (15 in 16 isolated, and more
        // under the mask), their ids spread out. Exact (a chunk of 64 sources
        // has a few linked ones, or none) and samples that take each
        // accumulation schedule; totals per node and per linked node
        // (URSA-82).
        let (n, live, m) = (3203usize, 200u32, 700usize);
        let (dense, wt) = lcg_graph(live as usize, m);
        // Its edges by source, in row order within a source, each with its weight.
        let (mut src, mut dst, mut spread_wt) = (Vec::new(), Vec::new(), Vec::new());
        for u in 0..live {
            let out = dense.out();
            for (&v, &e) in out.neighbors(u).iter().zip(out.edge_ids(u)) {
                src.push(u * 16 + 5);
                dst.push(v * 16 + 5);
                spread_wt.push(wt[e as usize]);
            }
        }
        let wt = spread_wt;
        let t = Topology::build(n, src, dst);
        let keep: Vec<bool> = (0..m).map(|e| e % 3 != 0).collect();
        let mask = EdgeMask::from_bools(&keep);
        let bits = |values: &[f64]| values.iter().map(|x| x.to_bits()).collect::<Vec<u64>>();
        for sample in [None, Some(0.03), Some(0.2)] {
            for mk in [None, Some(&mask)] {
                let want = reference(&t, None, mk, sample, Some(3));
                let want_weighted = reference(&t, Some(&wt), mk, sample, Some(3));
                assert!(want.iter().any(|&x| x > 0.0));
                for compact in [None, Some(true), Some(false)] {
                    let what = format!("sample={sample:?} masked={} {compact:?}", mk.is_some());
                    let got = betweenness_over(&t, mk, sample, Some(3), compact);
                    assert_eq!(bits(&got), bits(&want), "unweighted {what}");
                    let got = betweenness_weighted_over(&t, &wt, mk, sample, Some(3), compact);
                    assert_eq!(bits(&got), bits(&want_weighted), "weighted {what}");
                }
            }
        }
    }

    #[test]
    fn sampled_betweenness_is_seed_reproducible() {
        // 7-node ring plus a couple of chords, so a 0.5 sample is a proper subset.
        let t = Topology::build(
            7,
            vec![0, 1, 2, 3, 4, 5, 6, 0, 2],
            vec![1, 2, 3, 4, 5, 6, 0, 3, 5],
        );
        assert_eq!(
            betweenness(&t, None, Some(0.5), Some(7)),
            betweenness(&t, None, Some(0.5), Some(7)),
            "same seed must give the same sampled estimate"
        );
        // sample_sources picks a seed-derived subset, so different seeds generally
        // pick different sources (and here different estimates).
        let a = sample_sources(&Topology::build(7, vec![], vec![]), Some(0.5), Some(1));
        let b = sample_sources(&Topology::build(7, vec![], vec![]), Some(0.5), Some(2));
        assert_eq!(a.len(), b.len());
        assert_ne!(a, b);
    }
}
