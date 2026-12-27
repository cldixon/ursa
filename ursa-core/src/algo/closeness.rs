//! Closeness and harmonic centrality — a BFS from every node, folding finite
//! distances.
//!
//! Both fold the same searches ([`Fold`]): closeness into `reachable / Σ dist`,
//! scaled by the share of the other nodes reached unless asked not to
//! (Wasserman–Faust, NetworkX's `wf_improved`, URSA-127), harmonic centrality
//! into `Σ 1 / dist`.
//!
//! Unweighted (hop count): 64 sources per breadth-first pass, one bit of a `u64`
//! per source (#422), the passes parallelised with Rayon. A node's adjacency list
//! is read once per level on which any of the 64 searches has it in the frontier,
//! not once per search. Weighted (edge weight): one Dijkstra per source,
//! parallelised over sources. Only the nodes with an edge are sources: an
//! isolated node reaches nothing and scores `0.0` (URSA-82). Scratch comes from
//! a pool no larger than the thread count, and a pass or source resets only the
//! nodes it touched. Results are
//! byte-identical to one search per source: the unweighted fold is an exact `i64`
//! sum and count per source (order does not matter), and the weighted fold keeps
//! the original ascending node-order summation so its `f64` total is bit-for-bit
//! unchanged.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::Mutex;

use crate::parallel::*;

use super::bfs::{TentativeDistances, TotalF64};
use super::linked::Linked;
use super::slot_weights::{SlotWeighted, WeightedNeighbors};
use crate::topology::{Direction, EdgeMask, Topology};

/// Sources per unweighted pass: one bit of a `u64` each (#422).
pub(super) const BATCH: usize = 64;

/// Where a kernel keeps a node's scratch: one slot per node, at the node's id
/// ([`EveryNode`]), or one per linked node, at its compact id ([`Linked`]),
/// when enough nodes are isolated that their slots are not worth carrying
/// (URSA-82). Slots are in node order either way. A compact slot costs a lookup
/// ([`Linked::compact`]): cheap once per node, not on every edge visit.
pub(super) trait NodeSlots: Sync {
    /// How many slots there are.
    fn n_slots(&self) -> usize;
    /// The slot of node `v` (a linked node, where the slots are compact).
    fn slot(&self, v: u32) -> u32;
    /// The node whose slot is `slot`.
    fn node(&self, slot: u32) -> u32;
}

/// A slot per node, isolated or not: `n` of them.
pub(super) struct EveryNode(pub(super) usize);

impl NodeSlots for EveryNode {
    #[inline(always)]
    fn n_slots(&self) -> usize {
        self.0
    }
    #[inline(always)]
    fn slot(&self, v: u32) -> u32 {
        v
    }
    #[inline(always)]
    fn node(&self, slot: u32) -> u32 {
        slot
    }
}

impl NodeSlots for Linked {
    #[inline(always)]
    fn n_slots(&self) -> usize {
        self.len()
    }
    #[inline(always)]
    fn slot(&self, v: u32) -> u32 {
        self.compact(v)
    }
    #[inline(always)]
    fn node(&self, slot: u32) -> u32 {
        self.nodes()[slot as usize]
    }
}

/// Scratch for the workers of one parallel loop. A piece of work takes one and
/// gives it back, so only as many exist as ran at once, which is at most the
/// thread count, and each is built once. Scratch made per rayon split
/// (`for_each_init`) is built again for every split, and a loop is split many
/// more times than there are threads (URSA-82).
pub(super) struct ScratchPool<T>(Mutex<Vec<T>>);

impl<T> ScratchPool<T> {
    pub(super) fn new() -> Self {
        ScratchPool(Mutex::new(Vec::new()))
    }

    /// Run `work` with a scratch from the pool, or a new one from `make` when
    /// every one is in use. `work` must leave it as it found it.
    pub(super) fn with<R>(&self, make: impl FnOnce() -> T, work: impl FnOnce(&mut T) -> R) -> R {
        let popped = self.0.lock().unwrap().pop();
        let mut scratch = popped.unwrap_or_else(make);
        let result = work(&mut scratch);
        self.0.lock().unwrap().push(scratch);
        result
    }

    /// Every scratch made, once none is in use.
    pub(super) fn into_inner(self) -> Vec<T> {
        self.0.into_inner().unwrap()
    }
}

/// The graph the unweighted passes walk: nodes named by scratch slot.
pub(super) trait PassGraph: Sync {
    /// How many slots there are.
    fn n_slots(&self) -> usize;
    /// Call `f` with the slot of each neighbour of the node at slot `v`.
    fn for_each_neighbor(&self, v: u32, f: impl FnMut(u32));
}

/// The topology as it is: a slot per node, at the node's id.
pub(super) struct Whole<'a> {
    pub(super) topo: &'a Topology,
    pub(super) mask: Option<&'a EdgeMask>,
    pub(super) dir: Direction,
}

impl PassGraph for Whole<'_> {
    #[inline(always)]
    fn n_slots(&self) -> usize {
        self.topo.n_nodes()
    }
    #[inline(always)]
    fn for_each_neighbor(&self, v: u32, f: impl FnMut(u32)) {
        self.topo.for_each_neighbor(v, self.dir, self.mask, f)
    }
}

/// The linked nodes' adjacency along one direction, the mask applied, in
/// compact ids: a slot per linked node, and neighbours that are slots already.
///
/// Scratch per linked node needs each neighbour's compact id. Looked up per
/// edge visit ([`Linked::compact`], a popcount) that cost more than the passes'
/// own work on each edge, and the passes visit each edge many times, so the
/// ids are looked up once and kept: 4 bytes per edge, used when that is less
/// than the scratch it saves ([`copy_pays`], URSA-82).
pub(super) struct CompactAdjacency {
    offsets: Vec<usize>,
    targets: Vec<u32>,
}

impl CompactAdjacency {
    /// `edges` is how many neighbours there are to copy, or more.
    pub(super) fn of(
        topo: &Topology,
        mask: Option<&EdgeMask>,
        dir: Direction,
        linked: &Linked,
        edges: usize,
    ) -> Self {
        let mut offsets = Vec::with_capacity(linked.len() + 1);
        let mut targets = Vec::with_capacity(edges);
        offsets.push(0);
        for &v in linked.nodes() {
            topo.for_each_neighbor(v, dir, mask, |w| targets.push(linked.compact(w)));
            offsets.push(targets.len());
        }
        CompactAdjacency { offsets, targets }
    }

    /// The slots of the neighbours of the node at slot `v`.
    pub(super) fn neighbors(&self, v: u32) -> &[u32] {
        &self.targets[self.offsets[v as usize]..self.offsets[v as usize + 1]]
    }
}

impl PassGraph for CompactAdjacency {
    #[inline(always)]
    fn n_slots(&self) -> usize {
        self.offsets.len() - 1
    }
    #[inline(always)]
    fn for_each_neighbor(&self, v: u32, mut f: impl FnMut(u32)) {
        let (lo, hi) = (self.offsets[v as usize], self.offsets[v as usize + 1]);
        for &w in &self.targets[lo..hi] {
            f(w);
        }
    }
}

/// How many neighbours the passes read along `dir`: the kept edges, twice over
/// for `Both`.
pub(super) fn pass_edges(topo: &Topology, mask: Option<&EdgeMask>, dir: Direction) -> usize {
    let kept = mask.map_or(topo.n_edges(), |m| m.n_kept());
    kept * if dir == Direction::Both { 2 } else { 1 }
}

/// Whether a [`CompactAdjacency`] takes less memory than it saves: the copy is
/// 4 bytes per neighbour and 8 per linked node, and scratch per linked node
/// saves 16 bytes per isolated node on every thread. The results are the same
/// either way, so the thread count may decide.
pub(super) fn copy_pays(linked: &Linked, edges: usize) -> bool {
    let copy = 4 * edges + 8 * linked.len();
    let saved = 16 * linked.n_isolated() * current_num_threads();
    saved > copy
}

/// A node's two words in [`ClosenessBatchScratch::state`].
const SEEN: usize = 0;
const NEXT: usize = 1;

/// Reusable scratch for one batch of up to 64 unweighted searches run together
/// (multi-source BFS, Then et al., VLDB 2014). Bit `i` of a node's word belongs
/// to source `i` of the batch. Nodes are named by slot ([`PassGraph`]). A node's
/// `seen` and `next` words sit side by side (`state[v] = [seen, next]`): an edge
/// visit reads one and then writes the other, so that is one cache line per
/// visit, not two (URSA-82). Both are all
/// zero between batches; the frontier is a dense list of `(node, word)` pairs, so
/// a level reads its words in order. `touched` lists the nodes `seen` set a bit
/// in, so the reset costs `O(reached)` rather than `O(n)`.
struct ClosenessBatchScratch {
    state: Vec<[u64; 2]>,
    frontier: Vec<(u32, u64)>,
    reached: Vec<u32>,
    touched: Vec<u32>,
}

impl ClosenessBatchScratch {
    fn new(n: usize) -> Self {
        ClosenessBatchScratch {
            state: vec![[0u64; 2]; n],
            frontier: Vec::new(),
            reached: Vec::new(),
            touched: Vec::new(),
        }
    }
}

/// Reusable per-source scratch for the weighted (Dijkstra) distances. Clean is
/// all zero bits, so a graph whose nodes are mostly isolated costs only the
/// pages its searches reach ([`TentativeDistances`], URSA-100).
struct ClosenessWeightedScratch {
    dist: TentativeDistances,
    settled: Vec<bool>,
    heap: BinaryHeap<Reverse<(TotalF64, u32)>>,
    touched: Vec<u32>,
}

impl ClosenessWeightedScratch {
    fn new(n: usize) -> Self {
        ClosenessWeightedScratch {
            dist: TentativeDistances::new(n),
            settled: vec![false; n],
            heap: BinaryHeap::new(),
            touched: Vec::new(),
        }
    }
}

/// What a node's distances fold into: its closeness, scaled or not, or its
/// harmonic centrality (URSA-127). Every form reads the same searches.
#[derive(Debug, Clone, Copy)]
pub(super) enum Fold {
    /// `reachable / Σ dist`: NetworkX's `wf_improved=False`.
    Closeness,
    /// [`Fold::Closeness`] times `reachable / (n − 1)`, the share of the other
    /// nodes the node reaches (Wasserman and Faust): NetworkX's default.
    /// `others` is `n − 1`, every node of the graph counted, isolated or not.
    Scaled { others: f64 },
    /// `Σ 1 / dist` over the nodes at a distance above zero.
    Harmonic,
}

impl Fold {
    /// Closeness over `topo`, scaled when `wf_improved`.
    pub(super) fn closeness(topo: &Topology, wf_improved: bool) -> Fold {
        if wf_improved {
            Fold::Scaled {
                others: topo.n_nodes().saturating_sub(1) as f64,
            }
        } else {
            Fold::Closeness
        }
    }

    /// The closeness of a node that reaches `reachable` other nodes at
    /// distances summing to `sum`; `0.0` when the sum is not above zero (it
    /// reaches nothing, or only at distance zero). The scaled form multiplies
    /// in NetworkX's order: `(r / sum) * (r / (n − 1))`.
    pub(super) fn closeness_of(self, reachable: f64, sum: f64) -> f64 {
        if sum > 0.0 {
            let c = reachable / sum;
            match self {
                Fold::Scaled { others } => c * (reachable / others),
                _ => c,
            }
        } else {
            0.0
        }
    }
}

/// Closeness centrality per node, following out-edges, with the
/// Wasserman–Faust scaling: [`closeness_directed`] with `Direction::Out` and
/// `wf_improved`. `O(n · (n + m))`; [`super::closeness_sampled`] estimates it on
/// a graph too large for that.
pub fn closeness(topo: &Topology, mask: Option<&EdgeMask>) -> Vec<f64> {
    closeness_directed(topo, mask, Direction::Out, true)
}

/// Closeness centrality per node: for each node `u`, `reachable / Σ dist(u, v)`
/// over the `reachable` nodes `v` at finite distance `≥ 1`, times
/// `reachable / (n − 1)` when `wf_improved` (Wasserman and Faust; NetworkX's
/// default, URSA-127). A node that reaches nothing scores `0.0`.
///
/// Only reachable pairs contribute, so this is defined on a graph that is not
/// strongly connected, where the classic `(n − 1) / Σ dist` is not. Unscaled,
/// a node that reaches one neighbour scores `1.0`, above any hub; the scaling
/// weighs a score by how much of the graph the node reaches. `n` counts every
/// node, isolated ones too.
///
/// `dir` is the way distance is measured: `Out` *from* the node along
/// out-edges, `In` *to* the node (NetworkX's directed convention), and `Both`
/// the undirected distance — a BFS that ignores edge direction, which is
/// closeness on the undirected view.
pub fn closeness_directed(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    dir: Direction,
    wf_improved: bool,
) -> Vec<f64> {
    closeness_unweighted(topo, mask, dir, Fold::closeness(topo, wf_improved), None)
}

/// Harmonic centrality per node: for each node `u`, `Σ 1 / dist(u, v)` over
/// the nodes `v` it reaches (URSA-127). An unreached node adds nothing, so a
/// graph that is not strongly connected needs no correction; a node that
/// reaches nothing scores `0.0`. Not normalised, as NetworkX's is not.
///
/// `dir` is the way distance is measured, as in [`closeness_directed`]: from
/// the node (`Out`), to it (`In`, NetworkX's `harmonic_centrality(G)`), or
/// ignoring direction (`Both`). The distances are summed a BFS level at a time
/// (`found / level`), not node by node, so the last bits can differ from a
/// node-by-node sum. `O(n · (n + m))`, as closeness.
pub fn harmonic(topo: &Topology, mask: Option<&EdgeMask>, dir: Direction) -> Vec<f64> {
    closeness_unweighted(topo, mask, dir, Fold::Harmonic, None)
}

/// [`closeness_directed`] and [`harmonic`]. `compact` says whether scratch is
/// per linked node, over a [`CompactAdjacency`] (`None`: when that saves
/// memory, [`copy_pays`]); the results are the same either way, which the
/// tests check.
fn closeness_unweighted(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    dir: Direction,
    fold: Fold,
    compact: Option<bool>,
) -> Vec<f64> {
    if let Some(m) = mask {
        // Every linked node is a source: test the mask once per edge, not on
        // every pass (URSA-101).
        let kept = topo.kept_edges(m);
        return closeness_unweighted(&kept.topology, None, dir, fold, compact);
    }
    if dir != Direction::Out {
        // Build the lazily cached transpose here, not inside the parallel loop.
        topo.incoming();
    }
    // An isolated node reaches nothing and nothing reaches it: it scores 0.0
    // and is in no other node's sum. So only the linked nodes are sources, 64
    // of them to a pass. Cut from every node, a pass on a graph that is mostly
    // isolated nodes carried only a few live searches (URSA-82).
    let linked = Linked::of(topo, mask);
    let nodes = linked.nodes();
    let edges = pass_edges(topo, mask, dir);
    let values = if compact.unwrap_or_else(|| copy_pays(&linked, edges)) {
        let graph = CompactAdjacency::of(topo, mask, dir, &linked, edges);
        closeness_passes(&graph, nodes.len(), |c| c as u32, fold)
    } else {
        closeness_passes(&Whole { topo, mask, dir }, nodes.len(), |c| nodes[c], fold)
    };
    if linked.n_isolated() == 0 {
        values
    } else {
        linked.expand(&values, |_| 0.0)
    }
}

/// The closeness (or harmonic centrality) of each of `n_sources` sources,
/// source `c` at slot `source(c)`: 64 consecutive sources per pass, the passes
/// in parallel. Each pass writes its own 64 values, each from its own source's
/// counts, so neither the grouping of sources into passes nor the order of the
/// passes changes any bit.
fn closeness_passes<G: PassGraph>(
    graph: &G,
    n_sources: usize,
    source: impl Fn(usize) -> u32 + Sync,
    fold: Fold,
) -> Vec<f64> {
    let mut values = vec![0.0f64; n_sources];
    let pool = ScratchPool::new();
    values
        .par_chunks_mut(BATCH)
        .enumerate()
        .for_each(|(b, values)| {
            pool.with(
                || ClosenessBatchScratch::new(graph.n_slots()),
                |sc| closeness_batch(graph, |i| source(b * BATCH + i), values, fold, sc),
            )
        });
    values
}

/// Unweighted closeness of `values.len()` sources (at most 64), source `i` at
/// slot `source(i)` and each at a slot of its own, written to `values`, from
/// one breadth-first pass that carries all of their searches as bits.
///
/// A step ORs each frontier node's word into its neighbours' `next`, less what
/// they have already seen; a node's adjacency list is read once per level on
/// which any of the searches has it in the frontier, not once per search. Each
/// node bit `i` first reaches at level `d` adds `d` to source `i`'s distance sum
/// and 1 to its reach count, taken a level at a time: `d` times the number of
/// nodes the source found on it ([`count_bits`]). Those are the integers the
/// one-search-per-source kernel folded (every node at finite distance `≥ 1`
/// once, at its BFS depth), so `reachable / sum` is the same `f64`, bit for bit.
/// Harmonic centrality adds `found / d` for each level instead, in level order.
/// Scratch is clean on entry and left clean on exit.
fn closeness_batch<G: PassGraph>(
    graph: &G,
    source: impl Fn(usize) -> u32,
    values: &mut [f64],
    fold: Fold,
    sc: &mut ClosenessBatchScratch,
) {
    let ClosenessBatchScratch {
        state,
        frontier,
        reached,
        touched,
    } = sc;
    debug_assert!(values.len() <= BATCH);

    for i in 0..values.len() {
        let s = source(i);
        let bit = 1u64 << i;
        state[s as usize][SEEN] = bit;
        frontier.push((s, bit));
        touched.push(s);
    }

    let mut sum = [0i64; BATCH];
    let mut reach = [0i64; BATCH];
    let mut inverse = [0.0f64; BATCH];
    let harmonic = matches!(fold, Fold::Harmonic);
    let mut level = 1i64;
    while !frontier.is_empty() {
        for &(v, word) in frontier.iter() {
            graph.for_each_neighbor(v, |w| {
                let st = &mut state[w as usize];
                let new = word & !st[SEEN];
                if new != 0 {
                    if st[NEXT] == 0 {
                        reached.push(w);
                    }
                    st[NEXT] |= new;
                }
            });
        }
        frontier.clear();
        for &w in reached.iter() {
            let st = &mut state[w as usize];
            let new = std::mem::take(&mut st[NEXT]);
            if st[SEEN] == 0 {
                touched.push(w);
            }
            st[SEEN] |= new;
            frontier.push((w, new));
        }
        reached.clear();
        // The new frontier's words are this level's discoveries.
        let mut found = [0u32; BATCH];
        count_bits(frontier, &mut found);
        for ((sum, reach), &found) in sum.iter_mut().zip(reach.iter_mut()).zip(&found) {
            *sum += level * i64::from(found);
            *reach += i64::from(found);
        }
        if harmonic {
            for (inverse, &found) in inverse.iter_mut().zip(&found) {
                if found != 0 {
                    *inverse += f64::from(found) / level as f64;
                }
            }
        }
        level += 1;
    }

    for (i, value) in values.iter_mut().enumerate() {
        *value = match fold {
            Fold::Harmonic => inverse[i],
            _ => fold.closeness_of(reach[i] as f64, sum[i] as f64),
        };
    }
    for &w in touched.iter() {
        state[w as usize][SEEN] = 0;
    }
    touched.clear();
}

/// Below this many words, [`count_bits`] takes the set bits one by one: the
/// counters' fixed cost (reading 64 counts out of the planes) is not repaid.
const COUNT_PLAIN: usize = 16;

/// `found[i]` = how many of the level's words have bit `i` set: how many nodes
/// source `i` discovered on this level.
///
/// Taking each set bit of each word in turn is one step per discovered
/// (source, node) pair, which is most of the work the 64-wide pass saved.
/// Instead the words are added into 64 counters held as bit planes (plane `j`
/// holds bit `j` of every counter), so one word costs a few word operations
/// however many of its bits are set, and the counts are read out once per
/// level (URSA-82). The counts are the same integers either way.
pub(super) fn count_bits(level: &[(u32, u64)], found: &mut [u32; BATCH]) {
    if level.len() < COUNT_PLAIN {
        for &(_, word) in level {
            let mut bits = word;
            while bits != 0 {
                found[bits.trailing_zeros() as usize] += 1;
                bits &= bits - 1;
            }
        }
        return;
    }
    // A level has fewer than 2^32 nodes, so 32 planes hold any count.
    let mut planes = [0u64; 32];
    // Add `carry`, a word of weight `2^from`, into the counters.
    let add = |planes: &mut [u64; 32], from: usize, mut carry: u64| {
        let mut j = from;
        while carry != 0 {
            let p = planes[j];
            planes[j] = p ^ carry;
            carry &= p;
            j += 1;
        }
    };
    // A full adder on three words of equal weight: (carry, sum).
    let csa = |a: u64, b: u64, c: u64| {
        let u = a ^ b;
        ((a & b) | (u & c), u ^ c)
    };
    // Eight words at a time go through a fixed adder tree into the planes of
    // weight 1, 2 and 4, leaving one word of weight 8 to carry further up.
    let mut eights = level.chunks_exact(8);
    for c in &mut eights {
        let (ones, twos, fours) = (planes[0], planes[1], planes[2]);
        let (t0, ones) = csa(ones, c[0].1, c[1].1);
        let (t1, ones) = csa(ones, c[2].1, c[3].1);
        let (f0, twos) = csa(twos, t0, t1);
        let (t2, ones) = csa(ones, c[4].1, c[5].1);
        let (t3, ones) = csa(ones, c[6].1, c[7].1);
        let (f1, twos) = csa(twos, t2, t3);
        let (carry, fours) = csa(fours, f0, f1);
        (planes[0], planes[1], planes[2]) = (ones, twos, fours);
        add(&mut planes, 3, carry);
    }
    for &(_, word) in eights.remainder() {
        add(&mut planes, 0, word);
    }
    for (j, &plane) in planes.iter().enumerate() {
        let mut bits = plane;
        while bits != 0 {
            found[bits.trailing_zeros() as usize] += 1 << j;
            bits &= bits - 1;
        }
    }
}

/// Weighted closeness centrality, following out-edges, with the
/// Wasserman–Faust scaling: [`closeness_weighted_directed`] with
/// `Direction::Out` and `wf_improved`.
pub fn closeness_weighted(topo: &Topology, weights: &[f64], mask: Option<&EdgeMask>) -> Vec<f64> {
    closeness_weighted_directed(topo, weights, mask, Direction::Out, true)
}

/// Weighted closeness centrality: as [`closeness_directed`], but distances are
/// minimum total edge weight (Dijkstra) rather than hop count.
/// `reachable / Σ dist(u, v)` over the reachable nodes other than `u` (a node
/// reached at total cost zero counts, adding nothing to the sum), times
/// `reachable / (n − 1)` when `wf_improved`. `weights[e]` is the weight of
/// edge row `e` (non-negative; `len == n_edges`). Under `Both`, Dijkstra
/// relaxes every incident edge in either direction, so where several rows join
/// a pair the cheapest one is used.
pub fn closeness_weighted_directed(
    topo: &Topology,
    weights: &[f64],
    mask: Option<&EdgeMask>,
    dir: Direction,
    wf_improved: bool,
) -> Vec<f64> {
    let fold = Fold::closeness(topo, wf_improved);
    closeness_weighted_checked(topo, weights, mask, dir, fold)
}

/// Weighted harmonic centrality: as [`harmonic`], but distances are minimum
/// total edge weight (Dijkstra). `Σ 1 / dist(u, v)` over the nodes reached at
/// a total cost above zero (one reached at cost zero adds nothing, as in
/// NetworkX), summed in ascending node order. `weights` as in
/// [`closeness_weighted_directed`].
pub fn harmonic_weighted(
    topo: &Topology,
    weights: &[f64],
    mask: Option<&EdgeMask>,
    dir: Direction,
) -> Vec<f64> {
    closeness_weighted_checked(topo, weights, mask, dir, Fold::Harmonic)
}

fn closeness_weighted_checked(
    topo: &Topology,
    weights: &[f64],
    mask: Option<&EdgeMask>,
    dir: Direction,
    fold: Fold,
) -> Vec<f64> {
    assert_eq!(
        weights.len(),
        topo.n_edges(),
        "weights length must equal the edge count"
    );
    if let Some(m) = mask {
        // Every linked node is a source: test the mask once per edge, not on
        // every search (URSA-101).
        let kept = topo.kept_edges(m);
        let weights = kept.gather(weights);
        return closeness_weighted_checked(&kept.topology, &weights, None, dir, fold);
    }
    if dir != Direction::Out {
        topo.incoming();
    }
    closeness_weighted_linked(topo, weights, mask, dir, fold, None)
}

/// [`closeness_weighted_directed`] and [`harmonic_weighted`], from the linked
/// nodes only: an isolated node's Dijkstra settles itself alone and scores
/// `0.0`. `compact` puts the
/// scratch at compact slots, which the tests check changes no bit. It is off
/// unless asked for: a compact slot is looked up on every edge visit
/// ([`Linked::compact`]), and where that was measured (Brandes' passes) it
/// cost 40% to 95% more CPU time for the memory it saved (URSA-82).
fn closeness_weighted_linked(
    topo: &Topology,
    weights: &[f64],
    mask: Option<&EdgeMask>,
    dir: Direction,
    fold: Fold,
    compact: Option<bool>,
) -> Vec<f64> {
    let linked = Linked::of(topo, mask);
    // The weights (and mask) by slot, once for every source's search
    // (URSA-41): each search reads them in step with the neighbours rather
    // than at random by edge row.
    let g = SlotWeighted::new(topo, weights, dir, mask);
    let values = if compact.unwrap_or(false) {
        closeness_weighted_sources(&g, &linked, &linked, fold)
    } else {
        let every = EveryNode(topo.n_nodes());
        closeness_weighted_sources(&g, &linked, &every, fold)
    };
    if linked.n_isolated() == 0 {
        values
    } else {
        linked.expand(&values, |_| 0.0)
    }
}

/// The weighted closeness of each linked node, in node order, the sources in
/// parallel. Each source's value is its own, so the chunks only say how often
/// a worker goes to the scratch pool.
fn closeness_weighted_sources<S: NodeSlots>(
    g: &(impl WeightedNeighbors + Sync),
    linked: &Linked,
    slots: &S,
    fold: Fold,
) -> Vec<f64> {
    let mut values = vec![0.0f64; linked.len()];
    let pool = ScratchPool::new();
    values
        .par_chunks_mut(BATCH)
        .zip(linked.nodes().par_chunks(BATCH))
        .for_each(|(values, sources)| {
            pool.with(
                || ClosenessWeightedScratch::new(slots.n_slots()),
                |sc| {
                    for (value, &u) in values.iter_mut().zip(sources) {
                        *value = closeness_weighted_one(g, slots, u, fold, sc);
                    }
                },
            )
        });
    values
}

/// One weighted closeness (or harmonic) value, over reusable scratch. The
/// `f64` sum adds the reached nodes in ascending node order — the order of the
/// original `0..n` scan, whose unreached (infinite) entries were skipped — so the
/// total is bit-for-bit identical (float addition is not associative) at
/// `O(reached)` rather than `O(n)` per source. Scratch is by slot ([`NodeSlots`]);
/// slots are in node order, so ascending slot order is that same order.
fn closeness_weighted_one<S: NodeSlots>(
    g: &impl WeightedNeighbors,
    slots: &S,
    u: u32,
    fold: Fold,
    sc: &mut ClosenessWeightedScratch,
) -> f64 {
    // The source's slot; from here on nodes are slots.
    let u = slots.slot(u);
    let ClosenessWeightedScratch {
        dist,
        settled,
        heap,
        touched,
    } = sc;

    dist.set(u, 0.0);
    heap.push(Reverse((TotalF64(0.0), u)));
    while let Some(Reverse((TotalF64(du), v))) = heap.pop() {
        if settled[v as usize] {
            continue;
        }
        settled[v as usize] = true;
        touched.push(v);
        g.for_each(slots.node(v), |w, wt| {
            let w = slots.slot(w);
            if !settled[w as usize] {
                let nd = du + wt;
                if nd < dist.get(w) {
                    dist.set(w, nd);
                    heap.push(Reverse((TotalF64(nd), w)));
                }
            }
        });
    }

    // Count every reachable non-source node — the same rule the unweighted kernel
    // applies (`d >= 1` there excludes only the source). A node reachable at total
    // cost *exactly* 0.0 (via zero-weight edges) is a reachable non-source node, so
    // it is counted: `+1` to `reachable`, `+0.0` to `sum` (a no-op on the f64 total,
    // so the bit-identical-sum guarantee holds). This matches NetworkX, which counts
    // it in the path total and guards `totsp > 0` for the divide — as
    // [`Fold::closeness_of`] does. (Previously an extra `d > 0.0` here dropped such
    // nodes from the count, diverging from the unweighted kernel on zero-weight
    // graphs.) Harmonic centrality skips them, as NetworkX does: `1 / 0` is no
    // distance.
    let result = match fold {
        Fold::Harmonic => {
            let mut total = 0.0f64;
            for_each_reached(dist, touched, u, |d| {
                if d > 0.0 {
                    total += 1.0 / d;
                }
            });
            total
        }
        _ => {
            let mut sum = 0.0f64;
            let mut reachable = 0i64;
            for_each_reached(dist, touched, u, |d| {
                sum += d;
                reachable += 1;
            });
            fold.closeness_of(reachable as f64, sum)
        }
    };

    // Reset only the settled (touched) nodes; the heap is drained by the loop.
    for &w in touched.iter() {
        dist.clear(w);
        settled[w as usize] = false;
    }
    touched.clear();
    result
}

/// Call `f` with the distance of each node reached from `u` but `u` itself, in
/// ascending node order — the exact summation order of the original `0..n`
/// scan, so an `f64` total is bit-for-bit unchanged. `touched` is exactly the
/// finite-distance set (every node given a finite distance is pushed, so
/// eventually settled), so sorting it visits the same nodes in the same order.
/// When most nodes were reached, the plain scan is cheaper than the sort; which
/// of the two runs changes no bit, so the slot count may decide it.
pub(super) fn for_each_reached(
    dist: &TentativeDistances,
    touched: &mut [u32],
    u: u32,
    mut f: impl FnMut(f64),
) {
    if touched.len() < dist.len() / 32 {
        touched.sort_unstable();
        for &v in touched.iter() {
            if v != u {
                f(dist.get(v));
            }
        }
    } else {
        for (v, d) in dist.iter().enumerate() {
            if v != u as usize && d.is_finite() {
                f(d);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::slot_weights::RowWeighted;
    use super::*;

    // The one-search-per-source kernel this replaced (#422), kept as the
    // reference the batched kernel is compared with bit for bit.

    /// Reusable per-source scratch for the unweighted (hop-count) BFS. `touched` lists
    /// the nodes reached from the current source so they can be reset in `O(reached)`
    /// rather than re-zeroing all `n`.
    struct ClosenessScratch {
        dist: Vec<i32>,
        frontier: Vec<u32>,
        next: Vec<u32>,
        touched: Vec<u32>,
    }

    impl ClosenessScratch {
        fn new(n: usize) -> Self {
            ClosenessScratch {
                dist: vec![-1i32; n],
                frontier: Vec::new(),
                next: Vec::new(),
                touched: Vec::new(),
            }
        }
    }

    /// One unweighted closeness value, over reusable scratch (clean on entry; the
    /// touched nodes are reset to clean on exit). The `i64` distance sum is exact, so
    /// summing the reached set (rather than scanning all `n` in node order) gives an
    /// identical result.
    fn closeness_one(
        topo: &Topology,
        mask: Option<&EdgeMask>,
        dir: Direction,
        u: u32,
        sc: &mut ClosenessScratch,
    ) -> f64 {
        let ClosenessScratch {
            dist,
            frontier,
            next,
            touched,
        } = sc;

        dist[u as usize] = 0;
        touched.push(u);
        frontier.push(u);
        let mut level = 1i32;
        while !frontier.is_empty() {
            next.clear();
            for &v in frontier.iter() {
                topo.for_each_neighbor(v, dir, mask, |w| {
                    if dist[w as usize] < 0 {
                        dist[w as usize] = level;
                        next.push(w);
                        touched.push(w);
                    }
                });
            }
            level += 1;
            std::mem::swap(frontier, next);
        }

        let mut sum = 0i64;
        let mut reachable = 0i64;
        for &w in touched.iter() {
            let d = dist[w as usize];
            if d >= 1 {
                sum += d as i64;
                reachable += 1;
            }
        }
        let result = if sum > 0 {
            reachable as f64 / sum as f64
        } else {
            0.0
        };

        for &w in touched.iter() {
            dist[w as usize] = -1;
        }
        touched.clear();
        frontier.clear();
        next.clear();
        result
    }

    #[test]
    fn closeness_of_a_directed_triangle() {
        // 0->1->2->0: from each node, distances {1, 2} to the other two.
        // reachable = 2, Σ dist = 3  ->  2/3.
        let t = Topology::build(3, vec![0, 1, 2], vec![1, 2, 0]);
        let c = closeness(&t, None);
        for &x in &c {
            assert!((x - 2.0 / 3.0).abs() < 1e-12, "got {x}");
        }
    }

    #[test]
    fn closeness_on_a_directed_line() {
        // 0->1->2->3. Unscaled, node 0 reaches {1,2,3} at {1,2,3}: 3/6 = 0.5,
        // node 2 reaches {3} at {1}: 1/1 = 1.0, the dead end's neighbour
        // first. Scaled by the share reached, r/(n-1): node 0 keeps 0.5 (3/3),
        // node 1 is 2/3 * 2/3 and node 2 is 1 * 1/3. Node 3 reaches nothing.
        let t = Topology::build(4, vec![0, 1, 2], vec![1, 2, 3]);
        let c = closeness_directed(&t, None, Direction::Out, false);
        assert!((c[0] - 0.5).abs() < 1e-12, "got {}", c[0]);
        assert!((c[1] - 2.0 / 3.0).abs() < 1e-12, "got {}", c[1]);
        assert!((c[2] - 1.0).abs() < 1e-12, "got {}", c[2]);
        assert_eq!(c[3], 0.0);
        let c = closeness(&t, None);
        assert!((c[0] - 0.5).abs() < 1e-12, "got {}", c[0]);
        assert!((c[1] - 4.0 / 9.0).abs() < 1e-12, "got {}", c[1]);
        assert!((c[2] - 1.0 / 3.0).abs() < 1e-12, "got {}", c[2]);
        assert_eq!(c[3], 0.0);
        // Harmonic: node 0 is 1 + 1/2 + 1/3, node 2 is 1.
        let h = harmonic(&t, None, Direction::Out);
        assert!((h[0] - 11.0 / 6.0).abs() < 1e-12, "got {}", h[0]);
        assert!((h[1] - 1.5).abs() < 1e-12, "got {}", h[1]);
        assert_eq!(h[2], 1.0);
        assert_eq!(h[3], 0.0);
    }

    #[test]
    fn closeness_by_direction_on_a_line() {
        // 0->1->2. In: node 2 is reached from {1, 0} at {1, 2}: 2/3. Both: the
        // undirected path, so node 1 (the middle) is 2/2 = 1 and the ends 2/3.
        let t = Topology::build(3, vec![0, 1], vec![1, 2]);
        let c_in = closeness_directed(&t, None, Direction::In, true);
        assert_eq!(c_in[0], 0.0);
        assert!((c_in[2] - 2.0 / 3.0).abs() < 1e-12);
        let c_both = closeness_directed(&t, None, Direction::Both, true);
        assert!((c_both[0] - 2.0 / 3.0).abs() < 1e-12);
        assert!((c_both[1] - 1.0).abs() < 1e-12);
        assert!((c_both[2] - 2.0 / 3.0).abs() < 1e-12);
        let w_both = closeness_weighted_directed(&t, &[1.0, 1.0], None, Direction::Both, true);
        assert_eq!(w_both, c_both);
    }

    #[test]
    fn empty_graph_is_empty() {
        let t = Topology::build(0, vec![], vec![]);
        assert!(closeness(&t, None).is_empty());
    }

    #[test]
    fn directed_cycle_is_vertex_symmetric() {
        // A 100-node directed cycle is vertex-transitive: every node reaches the
        // other 99 at distances 1..=99, so closeness is identical for all. Exercises
        // per-thread scratch reuse across many sources; a missed reset would break
        // the symmetry.
        let n = 100u32;
        let src: Vec<u32> = (0..n).collect();
        let dst: Vec<u32> = (0..n).map(|i| (i + 1) % n).collect();
        let t = Topology::build(n as usize, src, dst);
        let c = closeness(&t, None);
        for &x in &c {
            assert!((x - c[0]).abs() < 1e-12, "cycle closeness must be uniform");
        }
        assert!(c[0] > 0.0);
    }

    #[test]
    fn weighted_uses_edge_costs() {
        // 0->1 (cost 1), 1->2 (cost 1), 0->2 (cost 5). From node 0: dist to 1 is 1,
        // to 2 is 2 (via 1, cheaper than the direct 5). reachable 2, Σ 3 -> 2/3.
        let t = Topology::build(3, vec![0, 1, 0], vec![1, 2, 2]);
        let c = closeness_weighted(&t, &[1.0, 1.0, 5.0], None);
        assert!((c[0] - 2.0 / 3.0).abs() < 1e-12, "got {}", c[0]);
        // From node 1: only 2 reachable at cost 1 -> 1/1 = 1, scaled by 1/2.
        assert!((c[1] - 0.5).abs() < 1e-12, "got {}", c[1]);
        // Harmonic: from node 0, 1/1 + 1/2.
        let h = harmonic_weighted(&t, &[1.0, 1.0, 5.0], None, Direction::Out);
        assert_eq!(h, [1.5, 1.0, 0.0]);
    }

    #[test]
    fn zero_weight_reachable_node_is_counted() {
        // 0 ->(0.0) 1 ->(1.0) 2. From node 0, node 1 is reachable at total cost
        // exactly 0.0. It must be counted like any reachable non-source node (as the
        // unweighted kernel counts it): reachable = 2 (nodes 1 and 2), Σ dist = 0 + 1
        // = 1  ->  2/1 = 2.0. (A stray `d > 0.0` guard would drop node 1 and give
        // 1/1 = 1.0 — the divergence this reconciles.)
        let t = Topology::build(3, vec![0, 1], vec![1, 2]);
        let c = closeness_weighted(&t, &[0.0, 1.0], None);
        assert!((c[0] - 2.0).abs() < 1e-12, "got {}", c[0]);
        // From node 1: only node 2 reachable at cost 1 -> 1/1 = 1, times 1/2.
        assert!((c[1] - 0.5).abs() < 1e-12, "got {}", c[1]);
        // Harmonic skips node 1 at cost 0, as NetworkX does: from node 0, 1/1.
        let h = harmonic_weighted(&t, &[0.0, 1.0], None, Direction::Out);
        assert_eq!(h, [1.0, 1.0, 0.0]);
    }

    #[test]
    fn weighted_sum_matches_the_node_order_scan_bit_for_bit() {
        // The reached-set sum must equal the original full `0..n` scan exactly, on
        // a sparse graph (small reaches: the sorted reached-set path) and a dense
        // one (large reaches: the scan path), in every direction.
        for (n, m) in [(2000u32, 1500usize), (200, 2000)] {
            let mut state: u64 = 0x2545_F491_4F6C_DD1D;
            let mut next = move || {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                (state >> 33) as u32
            };
            let (mut src, mut dst, mut wt) = (Vec::new(), Vec::new(), Vec::new());
            for _ in 0..m {
                src.push(next() % n);
                dst.push(next() % n);
                wt.push(0.1 + (next() % 1000) as f64 / 3.0);
            }
            let t = Topology::build(n as usize, src, dst);
            for dir in [Direction::Out, Direction::In, Direction::Both] {
                let got = closeness_weighted_directed(&t, &wt, None, dir, false);
                let mut sc = ClosenessWeightedScratch::new(n as usize);
                for u in 0..n {
                    // Run the kernel's Dijkstra, then fold the full dist array in
                    // node order as the original did.
                    let by_row = RowWeighted {
                        topo: &t,
                        weights: &wt,
                        dir,
                        mask: None,
                    };
                    let every = EveryNode(n as usize);
                    closeness_weighted_one(&by_row, &every, u, Fold::Closeness, &mut sc);
                    let mut dist = vec![f64::INFINITY; n as usize];
                    let mut heap = BinaryHeap::new();
                    let mut settled = vec![false; n as usize];
                    dist[u as usize] = 0.0;
                    heap.push(Reverse((TotalF64(0.0), u)));
                    while let Some(Reverse((TotalF64(du), v))) = heap.pop() {
                        if std::mem::replace(&mut settled[v as usize], true) {
                            continue;
                        }
                        t.for_each_weighted_neighbor(v, &wt, dir, None, |w, c| {
                            if !settled[w as usize] && du + c < dist[w as usize] {
                                dist[w as usize] = du + c;
                                heap.push(Reverse((TotalF64(du + c), w)));
                            }
                        });
                    }
                    let (mut sum, mut reachable) = (0.0f64, 0i64);
                    for (v, &d) in dist.iter().enumerate() {
                        if v != u as usize && d.is_finite() {
                            sum += d;
                            reachable += 1;
                        }
                    }
                    let want = if sum > 0.0 {
                        reachable as f64 / sum
                    } else {
                        0.0
                    };
                    assert_eq!(
                        got[u as usize].to_bits(),
                        want.to_bits(),
                        "n={n} {dir:?} u={u}"
                    );
                }
            }
        }
    }

    #[test]
    fn batched_kernel_equals_one_search_per_source_bit_for_bit() {
        // A sparse random graph with partial reaches, parallel edges, self-loops
        // and 50 isolated nodes, n not a multiple of 64; every direction, masked
        // and not, against the kernel the batched one replaced.
        let (n, m) = (777u32, 1200usize);
        let mut state: u64 = 0x2545_F491_4F6C_DD1D;
        let mut next = move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as u32
        };
        let (mut src, mut dst) = (Vec::new(), Vec::new());
        for _ in 0..m {
            src.push(next() % (n - 50));
            dst.push(next() % (n - 50));
        }
        let keep: Vec<bool> = (0..m).map(|_| next() % 4 != 0).collect();
        let mask = EdgeMask::from_bools(&keep);
        let t = Topology::build(n as usize, src, dst);
        for dir in [Direction::Out, Direction::In, Direction::Both] {
            for mask in [None, Some(&mask)] {
                let got = closeness_directed(&t, mask, dir, false);
                let mut sc = ClosenessScratch::new(n as usize);
                for u in 0..n {
                    let want = closeness_one(&t, mask, dir, u, &mut sc);
                    assert_eq!(got[u as usize].to_bits(), want.to_bits(), "{dir:?} u={u}");
                }
            }
        }
    }

    #[test]
    fn linked_sources_and_compact_scratch_change_no_bit() {
        // 4003 nodes of which 400 can have an edge (15 in 16 isolated, and more
        // under the mask), their ids spread out; neither count a multiple of
        // 64. Scratch per node and per linked node, every direction, masked and
        // not, against one search per source from every node (URSA-82).
        let (n, m, live) = (4003u32, 900usize, 400u32);
        let mut state: u64 = 0x2545_F491_4F6C_DD1D;
        let mut next = move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as u32
        };
        let (mut src, mut dst, mut wt) = (Vec::new(), Vec::new(), Vec::new());
        for _ in 0..m {
            src.push(next() % live * 10 + 1);
            dst.push(next() % live * 10 + 1);
            // Zero weights, and a NaN now and then, which no path takes.
            wt.push(match next() % 11 {
                0 => f64::NAN,
                r => (r % 5) as f64 * 0.25,
            });
        }
        let keep: Vec<bool> = (0..m).map(|_| next() % 3 != 0).collect();
        let mask = EdgeMask::from_bools(&keep);
        let t = Topology::build(n as usize, src, dst);
        let every = EveryNode(n as usize);
        for dir in [Direction::Out, Direction::In, Direction::Both] {
            for mask in [None, Some(&mask)] {
                let mut sc = ClosenessScratch::new(n as usize);
                let want: Vec<u64> = (0..n)
                    .map(|u| closeness_one(&t, mask, dir, u, &mut sc).to_bits())
                    .collect();
                // The reference reads each weight by its edge row, as the
                // kernel did before URSA-41.
                let by_row = RowWeighted {
                    topo: &t,
                    weights: &wt,
                    dir,
                    mask,
                };
                let mut sc = ClosenessWeightedScratch::new(n as usize);
                let want_weighted: Vec<u64> = (0..n)
                    .map(|u| {
                        closeness_weighted_one(&by_row, &every, u, Fold::Closeness, &mut sc)
                            .to_bits()
                    })
                    .collect();
                assert!(want.iter().filter(|&&x| x != 0).count() > 100);
                let bits = |v: Vec<f64>| -> Vec<u64> { v.iter().map(|x| x.to_bits()).collect() };
                let scaled = Fold::closeness(&t, true);
                // The scaled and harmonic forms on per-node scratch, which the
                // compact forms must equal.
                let want_scaled = bits(closeness_unweighted(&t, mask, dir, scaled, Some(false)));
                let want_harmonic = bits(closeness_unweighted(
                    &t,
                    mask,
                    dir,
                    Fold::Harmonic,
                    Some(false),
                ));
                let want_weighted_harmonic = bits(closeness_weighted_linked(
                    &t,
                    &wt,
                    mask,
                    dir,
                    Fold::Harmonic,
                    Some(false),
                ));
                assert!(want_harmonic.iter().filter(|&&x| x != 0).count() > 100);
                for compact in [None, Some(true), Some(false)] {
                    let got = closeness_unweighted(&t, mask, dir, Fold::Closeness, compact);
                    assert_eq!(bits(got), want, "{dir:?} compact={compact:?}");
                    let got = closeness_unweighted(&t, mask, dir, scaled, compact);
                    assert_eq!(bits(got), want_scaled, "scaled {dir:?} compact={compact:?}");
                    let got = closeness_unweighted(&t, mask, dir, Fold::Harmonic, compact);
                    assert_eq!(
                        bits(got),
                        want_harmonic,
                        "harmonic {dir:?} compact={compact:?}"
                    );
                    let got =
                        closeness_weighted_linked(&t, &wt, mask, dir, Fold::Closeness, compact);
                    let got = bits(got);
                    assert_eq!(got, want_weighted, "weighted {dir:?} compact={compact:?}");
                    let got =
                        closeness_weighted_linked(&t, &wt, mask, dir, Fold::Harmonic, compact);
                    assert_eq!(
                        bits(got),
                        want_weighted_harmonic,
                        "weighted harmonic {dir:?} compact={compact:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn count_bits_equals_counting_each_bit() {
        // Every length around the plain/plane switch and the groups of eight,
        // with sparse, dense and full words (URSA-82).
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for len in (0..80).chain([255, 256, 257, 1000, 4099]) {
            for kind in 0..4 {
                let level: Vec<(u32, u64)> = (0..len)
                    .map(|i| {
                        let word = match kind {
                            0 => next(),
                            1 => next() & next() & next(),
                            2 => next() | next() | next(),
                            _ => u64::MAX,
                        };
                        (i as u32, word)
                    })
                    .collect();
                let mut want = [0u32; BATCH];
                for &(_, word) in &level {
                    for (i, count) in want.iter_mut().enumerate() {
                        *count += (word >> i & 1) as u32;
                    }
                }
                let mut got = [0u32; BATCH];
                count_bits(&level, &mut got);
                assert_eq!(got, want, "len={len} kind={kind}");
            }
        }
    }

    /// A graph that is not strongly connected (URSA-127): the cycle 0-1-2, a
    /// chord 1->3, the tail 2->3->4->5 ending in a dead end, the separate pair
    /// 6->7, and the isolated node 8.
    fn not_strongly_connected() -> (Topology, Vec<f64>) {
        let src = vec![0, 1, 2, 2, 3, 1, 4, 6];
        let dst = vec![1, 2, 0, 3, 4, 3, 5, 7];
        let w = vec![0.5, 2.0, 1.5, 3.0, 1.0, 2.5, 0.75, 4.0];
        (Topology::build(9, src, dst), w)
    }

    #[test]
    fn closeness_and_harmonic_match_networkx_on_a_graph_not_strongly_connected() {
        // Expected values from NetworkX 3.7, on the graph above with
        // `G = nx.DiGraph()`, `G.add_nodes_from(range(9))`, each edge with its
        // `weight`, and per direction H = G.reverse() (out), G (in) and
        // nx.Graph(G) (both); `distance=None` unweighted, "weight" weighted:
        //   nx.closeness_centrality(H, distance=...)              (wf_improved)
        //   nx.closeness_centrality(H, distance=..., wf_improved=False)
        //   nx.harmonic_centrality(H, distance=...)
        // Unscaled, node 4 (out), which reaches only the dead end 5, scores
        // 1.0, above the cycle; scaled, it is 1/8.
        type Case = (bool, Direction, [f64; 9], [f64; 9], [f64; 9]);
        #[rustfmt::skip]
        let cases: [Case; 6] = [
            (false, Direction::Out,
             [0.2604166666666667, 0.3472222222222222, 0.3472222222222222, 0.16666666666666666, 0.125, 0.0, 0.125, 0.0, 0.0],
             [0.4166666666666667, 0.5555555555555556, 0.5555555555555556, 0.6666666666666666, 1.0, 0.0, 1.0, 0.0, 0.0],
             [2.5833333333333335, 3.3333333333333335, 3.3333333333333335, 1.5, 1.0, 0.0, 1.0, 0.0, 0.0]),
            (false, Direction::In,
             [0.16666666666666666, 0.16666666666666666, 0.16666666666666666, 0.28125, 0.25, 0.2403846153846154, 0.0, 0.125, 0.0],
             [0.6666666666666666, 0.6666666666666666, 0.6666666666666666, 0.75, 0.5, 0.38461538461538464, 0.0, 1.0, 0.0],
             [1.5, 1.5, 1.5, 2.5, 2.333333333333333, 2.4166666666666665, 0.0, 1.0, 0.0]),
            (false, Direction::Both,
             [0.28409090909090906, 0.390625, 0.390625, 0.44642857142857145, 0.3472222222222222, 0.2403846153846154, 0.125, 0.125, 0.0],
             [0.45454545454545453, 0.625, 0.625, 0.7142857142857143, 0.5555555555555556, 0.38461538461538464, 1.0, 1.0, 0.0],
             [3.0833333333333335, 3.8333333333333335, 3.8333333333333335, 4.0, 3.333333333333333, 2.4166666666666665, 1.0, 1.0, 0.0]),
            (true, Direction::Out,
             [0.211864406779661, 0.1984126984126984, 0.20491803278688522, 0.18181818181818182, 0.16666666666666666, 0.0, 0.03125, 0.0, 0.0],
             [0.3389830508474576, 0.31746031746031744, 0.32786885245901637, 0.7272727272727273, 1.3333333333333333, 0.0, 0.25, 0.0, 0.0],
             [3.193859649122807, 1.7067226890756304, 1.9605263157894735, 1.5714285714285714, 1.3333333333333333, 0.0, 0.25, 0.0, 0.0]),
            (true, Direction::In,
             [0.1, 0.2, 0.1111111111111111, 0.1323529411764706, 0.16, 0.19230769230769232, 0.0, 0.03125, 0.0],
             [0.4, 0.8, 0.4444444444444444, 0.35294117647058826, 0.32, 0.3076923076923077, 0.0, 0.25, 0.0],
             [0.9523809523809523, 2.5, 0.9, 1.0666666666666667, 1.7857142857142856, 2.561108653987911, 0.0, 0.25, 0.0]),
            (true, Direction::Both,
             [0.2272727272727273, 0.24509803921568626, 0.20491803278688522, 0.2777777777777778, 0.2358490566037736, 0.19230769230769232, 0.03125, 0.03125, 0.0],
             [0.36363636363636365, 0.39215686274509803, 0.32786885245901637, 0.4444444444444444, 0.37735849056603776, 0.3076923076923077, 0.25, 0.25, 0.0],
             [3.4605263157894735, 3.4210084033613444, 1.9605263157894735, 2.6380952380952376, 3.1190476190476186, 2.561108653987911, 0.25, 0.25, 0.0]),
        ];
        let (t, w) = not_strongly_connected();
        let close = |got: &[f64], want: &[f64; 9], what: &str| {
            for (i, (g, x)) in got.iter().zip(want).enumerate() {
                assert!((g - x).abs() < 1e-12, "{what} node {i}: got {g}, want {x}");
            }
        };
        for (weighted, dir, scaled, unscaled, harmonic_want) in cases {
            let what = |name: &str| format!("{name} weighted={weighted} {dir:?}");
            let (c, c_raw, h) = if weighted {
                (
                    closeness_weighted_directed(&t, &w, None, dir, true),
                    closeness_weighted_directed(&t, &w, None, dir, false),
                    harmonic_weighted(&t, &w, None, dir),
                )
            } else {
                (
                    closeness_directed(&t, None, dir, true),
                    closeness_directed(&t, None, dir, false),
                    harmonic(&t, None, dir),
                )
            };
            close(&c, &scaled, &what("closeness"));
            close(&c_raw, &unscaled, &what("closeness wf_improved=false"));
            close(&h, &harmonic_want, &what("harmonic"));
        }
    }

    #[test]
    fn harmonic_by_level_is_the_sum_node_by_node() {
        // The batched kernel adds `found / d` a level at a time; one search
        // per source adding `1 / d` node by node agrees to rounding, and unit
        // weights give the same distances.
        let (n, m) = (300u32, 700usize);
        let mut state: u64 = 0x2545_F491_4F6C_DD1D;
        let mut next = move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as u32
        };
        let (mut src, mut dst) = (Vec::new(), Vec::new());
        for _ in 0..m {
            src.push(next() % n);
            dst.push(next() % n);
        }
        let t = Topology::build(n as usize, src, dst);
        let ones = vec![1.0; m];
        for dir in [Direction::Out, Direction::In, Direction::Both] {
            let got = harmonic(&t, None, dir);
            let unit = harmonic_weighted(&t, &ones, None, dir);
            for u in 0..n {
                let d = crate::algo::bfs_distances(&t, u, dir);
                let want: f64 = d.iter().filter(|&&x| x > 0).map(|&x| 1.0 / x as f64).sum();
                let (g, x) = (got[u as usize], unit[u as usize]);
                assert!((g - want).abs() < 1e-9, "{dir:?} u={u}: {g} vs {want}");
                assert!((x - want).abs() < 1e-9, "unit {dir:?} u={u}: {x} vs {want}");
            }
        }
    }

    #[test]
    fn all_zero_cost_reachable_falls_back_to_zero() {
        // Both out-edges weight 0: from node 0 the reachable set has total cost 0,
        // so the `sum > 0.0` guard returns 0.0 rather than dividing by zero.
        let t = Topology::build(3, vec![0, 0], vec![1, 2]);
        let c = closeness_weighted(&t, &[0.0, 0.0], None);
        assert_eq!(c[0], 0.0);
    }
}
