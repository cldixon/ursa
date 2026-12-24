//! Node similarity and link prediction: how alike two nodes are by the
//! neighbours they share (NetworkX's `jaccard_coefficient`,
//! `adamic_adar_index` and the rest of its link prediction, GDS's
//! `gds.nodeSimilarity`).
//!
//! Three layers, each public:
//!
//! - [`NeighborLists`]: the distinct neighbours of every node in one
//!   direction, sorted, and for each node the nodes that have it as a
//!   neighbour (its *holders*).
//! - [`pairs_sharing_a_neighbor`]: the pair-enumeration kernel. For each node
//!   `a` it goes through `a`'s neighbours to their holders, so it meets only
//!   the nodes that share a neighbour with `a`, and accumulates for each how
//!   many they share and a caller-chosen weight. A projection of a two-mode
//!   graph onto one side is this with another `term`.
//! - [`node_similarity`] and [`pair_similarity`]: a [`SimilarityMetric`] over
//!   those pairs, the best of each node, or over the pairs given.
//!
//! The lists are sets, as NetworkX's adjacency is: parallel rows are one
//! neighbour, and a self-loop is none. With weights, a neighbour of `Out` or
//! `In` weighs the sum of its rows, and one of `Both` the least of them, as
//! [`super::symmetric_view_weighted`] has it.
//!
//! **The degree of a shared neighbour** (Adamic-Adar, resource allocation) is
//! the number of its holders: its degree in the undirected view for `Both`,
//! its in-degree over distinct sources for `Out`. That is NetworkX's score on
//! the two-mode graph that joins each node to its out-neighbours. Two
//! different nodes that share a neighbour are two holders of it, so the
//! logarithm Adamic-Adar divides by is above 0; only a node paired with itself
//! can share a neighbour of degree 1, which then adds 0 (NetworkX divides by
//! zero there).
//!
//! The nodes of a [`NeighborLists`] are numbered by their original ids
//! ([`Topology::original_id`]), so the order of ties and of every float sum
//! does not depend on a locality relabel. Terms are added in ascending order
//! of the shared neighbour everywhere, so a pair has the same score, bit for
//! bit, from either end and from every function here, on any thread count.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::sync::Mutex;

use crate::blocks::Blocks;
use crate::parallel::*;
use crate::topology::{Direction, EdgeMask, Topology};

/// How a pair of nodes is scored. `N(a)` is `a`'s set of neighbours, and
/// `d(z)` the number of nodes that have `z` as a neighbour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SimilarityMetric {
    /// `|N(a) ∩ N(b)|`.
    CommonNeighbors,
    /// `|N(a) ∩ N(b)| / |N(a) ∪ N(b)|`; weighted, the sum of the lesser
    /// weights over the sum of the greater.
    Jaccard,
    /// `|N(a) ∩ N(b)| / min(|N(a)|, |N(b)|)`; weighted, the sum of the lesser
    /// weights over the lesser total weight.
    Overlap,
    /// `|N(a) ∩ N(b)| / sqrt(|N(a)| |N(b)|)`; weighted, the cosine of the two
    /// weight vectors.
    Cosine,
    /// The sum over the shared `z` of `1 / ln d(z)`.
    AdamicAdar,
    /// The sum over the shared `z` of `1 / d(z)`.
    ResourceAllocation,
    /// `|N(a)| |N(b)|`.
    PreferentialAttachment,
}

impl SimilarityMetric {
    /// The metrics' names, as [`Self::name`] gives them.
    pub const NAMES: &'static [&'static str] = &[
        "jaccard",
        "overlap",
        "cosine",
        "common_neighbors",
        "adamic_adar",
        "resource_allocation",
        "preferential_attachment",
    ];

    pub fn name(self) -> &'static str {
        match self {
            SimilarityMetric::Jaccard => "jaccard",
            SimilarityMetric::Overlap => "overlap",
            SimilarityMetric::Cosine => "cosine",
            SimilarityMetric::CommonNeighbors => "common_neighbors",
            SimilarityMetric::AdamicAdar => "adamic_adar",
            SimilarityMetric::ResourceAllocation => "resource_allocation",
            SimilarityMetric::PreferentialAttachment => "preferential_attachment",
        }
    }

    /// The metric called `name`.
    pub fn parse(name: &str) -> Option<SimilarityMetric> {
        Some(match name {
            "jaccard" => SimilarityMetric::Jaccard,
            "overlap" => SimilarityMetric::Overlap,
            "cosine" => SimilarityMetric::Cosine,
            "common_neighbors" => SimilarityMetric::CommonNeighbors,
            "adamic_adar" => SimilarityMetric::AdamicAdar,
            "resource_allocation" => SimilarityMetric::ResourceAllocation,
            "preferential_attachment" => SimilarityMetric::PreferentialAttachment,
            _ => return None,
        })
    }

    /// Whether a shared neighbour counts by how many nodes have it.
    fn reads_degrees(self) -> bool {
        matches!(
            self,
            SimilarityMetric::AdamicAdar | SimilarityMetric::ResourceAllocation
        )
    }

    /// Whether the metric has a weighted form.
    pub fn takes_weights(self) -> bool {
        matches!(
            self,
            SimilarityMetric::Jaccard | SimilarityMetric::Overlap | SimilarityMetric::Cosine
        )
    }
}

/// One sorted list of distinct nodes per node, flat.
#[derive(Debug, Clone, Default)]
struct Lists {
    offsets: Vec<usize>,
    nodes: Vec<u32>,
    weights: Option<Vec<f64>>,
}

impl Lists {
    #[inline]
    fn range(&self, u: u32) -> std::ops::Range<usize> {
        self.offsets[u as usize]..self.offsets[u as usize + 1]
    }

    #[inline]
    fn of(&self, u: u32) -> &[u32] {
        &self.nodes[self.range(u)]
    }

    /// The weights beside [`Self::of`]; empty without weights.
    #[inline]
    fn weights_of(&self, u: u32) -> &[f64] {
        match &self.weights {
            Some(w) => &w[self.range(u)],
            None => &[],
        }
    }

    /// The lists the other way: for each `v`, the `u` whose list has it,
    /// ascending.
    fn inverse(&self) -> Lists {
        let n = self.offsets.len() - 1;
        let mut offsets = vec![0usize; n + 1];
        for &v in &self.nodes {
            offsets[v as usize + 1] += 1;
        }
        for v in 0..n {
            offsets[v + 1] += offsets[v];
        }
        let mut next = offsets.clone();
        let mut nodes = vec![0u32; self.nodes.len()];
        let mut weights = self.weights.as_ref().map(|w| vec![0.0; w.len()]);
        for u in 0..n as u32 {
            for i in self.range(u) {
                let slot = &mut next[self.nodes[i] as usize];
                nodes[*slot] = u;
                if let (Some(to), Some(from)) = (&mut weights, &self.weights) {
                    to[*slot] = from[i];
                }
                *slot += 1;
            }
        }
        Lists {
            offsets,
            nodes,
            weights,
        }
    }
}

/// Every node's distinct neighbours in one direction, sorted, and every
/// node's holders (the nodes that have it as a neighbour). Nodes are numbered
/// by their original ids; see the module docs.
#[derive(Debug, Clone)]
pub struct NeighborLists {
    lists: Lists,
    /// `None` when they are the lists themselves (`Both`).
    holders: Option<Lists>,
}

/// How many nodes one task handles, at most.
const CHUNK: usize = 64;

/// Of two sorted lists, one at least this many times longer than the other
/// is searched for the other's entries; closer lengths are merged.
const SEARCH_RATIO: usize = 8;

impl NeighborLists {
    /// The lists of `topo` in `direction`, over the rows `mask` keeps.
    /// `weights[e]` is row `e`'s weight, when given.
    pub fn build(
        topo: &Topology,
        mask: Option<&EdgeMask>,
        weights: Option<&[f64]>,
        direction: Direction,
    ) -> NeighborLists {
        let lists = Self::lists(topo, mask, weights, direction, None);
        let holders = (direction != Direction::Both).then(|| lists.inverse());
        NeighborLists { lists, holders }
    }

    /// Every node's list, or that of each node `only` has, by original id,
    /// the others empty.
    fn lists(
        topo: &Topology,
        mask: Option<&EdgeMask>,
        weights: Option<&[f64]>,
        direction: Direction,
        only: Option<&[bool]>,
    ) -> Lists {
        if let Some(w) = weights {
            assert_eq!(
                w.len(),
                topo.n_edges(),
                "weights length must equal the edge count"
            );
        }
        let n = topo.n_nodes();
        let incoming = match direction {
            Direction::Out => None,
            Direction::In | Direction::Both => Some(topo.incoming_for_call()),
        };
        let out = match direction {
            Direction::In => None,
            Direction::Out | Direction::Both => Some(topo.out()),
        };
        let sides = [out, incoming.as_deref()];
        let by_row = mask.is_some() || weights.is_some();
        if by_row && n > 0 {
            // Built here, not lazily inside the parallel loop.
            for adj in sides.into_iter().flatten() {
                adj.edge_ids(0);
            }
        }
        // Built here too: the node of each original id.
        let node_of = topo.nodes_in_original_order();
        let chunks: Vec<(Vec<usize>, Vec<u32>, Vec<f64>)> = (0..n.div_ceil(CHUNK))
            .into_par_iter()
            .map(|c| {
                let (mut lens, mut nodes, mut wts) = (Vec::new(), Vec::new(), Vec::new());
                let mut found: Vec<(u32, u32)> = Vec::new();
                for o in c * CHUNK..((c + 1) * CHUNK).min(n) {
                    if only.is_some_and(|only| !only[o]) {
                        lens.push(0);
                        continue;
                    }
                    let u = node_of.map_or(o as u32, |m| m[o]);
                    found.clear();
                    for adj in sides.into_iter().flatten() {
                        if by_row {
                            adj.for_each_neighbor_row(u, |v, e| {
                                if v != u && mask.is_none_or(|m| m.keep(e)) {
                                    found.push((topo.original_id(v), e));
                                }
                            });
                        } else {
                            adj.for_each_neighbor(u, |v| {
                                if v != u {
                                    found.push((topo.original_id(v), 0));
                                }
                            });
                        }
                    }
                    // By neighbour, then row: sums do not depend on the
                    // order of the slots.
                    found.sort_unstable();
                    let before = nodes.len();
                    for &(v, e) in &found {
                        let w = weights.map(|w| w[e as usize]);
                        if nodes.len() > before && nodes.last() == Some(&v) {
                            if let (Some(w), Some(last)) = (w, wts.last_mut()) {
                                *last = match direction {
                                    Direction::Both => w.min(*last),
                                    _ => *last + w,
                                };
                            }
                        } else {
                            nodes.push(v);
                            wts.extend(w);
                        }
                    }
                    lens.push(nodes.len() - before);
                }
                (lens, nodes, wts)
            })
            .collect();
        let total = chunks.iter().map(|c| c.1.len()).sum();
        let mut lists = Lists {
            offsets: Vec::with_capacity(n + 1),
            nodes: Vec::with_capacity(total),
            weights: weights.map(|_| Vec::with_capacity(total)),
        };
        lists.offsets.push(0);
        let mut end = 0;
        for (lens, nodes, wts) in chunks {
            for len in lens {
                end += len;
                lists.offsets.push(end);
            }
            lists.nodes.extend(nodes);
            if let Some(w) = &mut lists.weights {
                w.extend(wts);
            }
        }
        lists
    }

    pub fn n_nodes(&self) -> usize {
        self.lists.offsets.len() - 1
    }

    /// The neighbours of `u`, ascending.
    pub fn neighbors(&self, u: u32) -> &[u32] {
        self.lists.of(u)
    }

    /// The weights of [`Self::neighbors`]; empty without weights.
    pub fn weights(&self, u: u32) -> &[f64] {
        self.lists.weights_of(u)
    }

    /// The nodes that have `z` as a neighbour, ascending.
    pub fn holders(&self, z: u32) -> &[u32] {
        self.held().of(z)
    }

    fn held(&self) -> &Lists {
        self.holders.as_ref().unwrap_or(&self.lists)
    }

    /// What `a` and `b` share, by intersecting their two lists: `term` summed
    /// over the shared neighbours, as [`pairs_sharing_a_neighbor`] sums it.
    pub fn shared(&self, a: u32, b: u32, term: impl Fn(u32, f64, f64) -> f64) -> SharedPair {
        let (na, nb) = (self.neighbors(a), self.neighbors(b));
        let (wa, wb) = (self.weights(a), self.weights(b));
        let at = |w: &[f64], i: usize| w.get(i).copied().unwrap_or(1.0);
        let (mut shared, mut weight) = (0u32, 0.0f64);
        let mut meet = |i: usize, j: usize| {
            shared += 1;
            weight += term(na[i], at(wa, i), at(wb, j));
        };
        if na.len() >= SEARCH_RATIO * nb.len() {
            for (j, z) in nb.iter().enumerate() {
                if let Ok(i) = na.binary_search(z) {
                    meet(i, j);
                }
            }
        } else if nb.len() >= SEARCH_RATIO * na.len() {
            for (i, z) in na.iter().enumerate() {
                if let Ok(j) = nb.binary_search(z) {
                    meet(i, j);
                }
            }
        } else {
            let (mut i, mut j) = (0, 0);
            while i < na.len() && j < nb.len() {
                match na[i].cmp(&nb[j]) {
                    Ordering::Less => i += 1,
                    Ordering::Greater => j += 1,
                    Ordering::Equal => {
                        meet(i, j);
                        i += 1;
                        j += 1;
                    }
                }
            }
        }
        SharedPair {
            other: b,
            shared,
            weight,
        }
    }
}

/// What a node shares with `other`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SharedPair {
    pub other: u32,
    /// How many neighbours the two share.
    pub shared: u32,
    /// The sum of the `term`s of those neighbours.
    pub weight: f64,
}

/// What a node shares with one other, as it is added up.
pub(super) trait Tally: Copy + Send {
    const NONE: Self;
    /// `n` entries of [`Self::NONE`], zeroed by the allocator.
    fn none(n: usize) -> Vec<Self>;
    /// One more shared neighbour, which adds `term()`.
    fn add(&mut self, term: impl FnOnce() -> f64);
    fn is_none(&self) -> bool;
    fn shared(&self) -> u32;
    /// Whether the order of the additions shows in the weight.
    const ORDERED: bool;
    /// One shared neighbour that adds nothing: not [`Self::NONE`].
    const MARK: Self;
    /// The sum of the terms.
    fn weight(&self) -> f64;
}

/// The number of shared neighbours, which is the weight too: for terms that
/// are all 1, or not read.
impl Tally for u32 {
    const NONE: u32 = 0;
    const ORDERED: bool = false;
    const MARK: u32 = 1;
    fn none(n: usize) -> Vec<u32> {
        vec![0; n]
    }
    #[inline(always)]
    fn add(&mut self, _: impl FnOnce() -> f64) {
        *self += 1;
    }
    #[inline(always)]
    fn is_none(&self) -> bool {
        *self == 0
    }
    #[inline(always)]
    fn shared(&self) -> u32 {
        *self
    }
    #[inline(always)]
    fn weight(&self) -> f64 {
        f64::from(*self)
    }
}

/// The number of shared neighbours, then the sum of their terms: side by
/// side, so that adding to both reads one place in memory.
impl Tally for [f64; 2] {
    const NONE: [f64; 2] = [0.0; 2];
    const ORDERED: bool = true;
    const MARK: [f64; 2] = [1.0, 0.0];
    fn none(n: usize) -> Vec<[f64; 2]> {
        vec![[0.0; 2]; n]
    }
    #[inline(always)]
    fn add(&mut self, term: impl FnOnce() -> f64) {
        *self = [self[0] + 1.0, self[1] + term()];
    }
    #[inline(always)]
    fn is_none(&self) -> bool {
        self[0] == 0.0
    }
    #[inline(always)]
    fn shared(&self) -> u32 {
        self[0] as u32
    }
    #[inline(always)]
    fn weight(&self) -> f64 {
        self[1]
    }
}

/// A thread's working memory: what the current node shares with each other
/// node, and room for the list of those. All none between nodes.
struct Scratch<C> {
    tally: Vec<C>,
    touched: Vec<u32>,
}

/// A node that shares a neighbour with at least one in this many of the
/// graph's nodes (counting one once for each neighbour shared) has its
/// others found by a pass over every node's tally; one that shares with
/// fewer keeps a list of them, and sorts it.
const LISTED_BELOW: usize = 8;

/// The steps of a merge of two lists that cost what adding a tally does,
/// about: the merge's branches are hard to predict.
const MERGE_STEP: u64 = 2;

/// The pairs of one node, for [`Self::for_each`] to read.
pub(super) struct PairsOf<'a, C, F> {
    lists: &'a NeighborLists,
    a: u32,
    scratch: &'a mut Scratch<C>,
    /// How many of `touched` are the others, if they were listed.
    listed: Option<usize>,
    /// Whether the tallies are not whole: what each pair shares is found by
    /// intersecting its lists.
    intersect: bool,
    /// How many of a tally's shared neighbours are its mark.
    marked: u32,
    /// The first node a pair may be with.
    from: usize,
    term: &'a F,
}

impl<C: Tally, F: Fn(u32, f64, f64) -> f64> PairsOf<'_, C, F> {
    /// Each pair to `f`, once and all of them (it clears the tallies), in ascending order of `other`.
    #[inline]
    pub(super) fn for_each(self, mut f: impl FnMut(SharedPair)) {
        let Scratch { tally, touched } = self.scratch;
        let mut take = |b: usize, t: &mut C| {
            let other = b as u32;
            let found = std::mem::replace(t, C::NONE);
            if other == self.a {
                return;
            }
            f(match self.intersect {
                true => self.lists.shared(self.a, other, self.term),
                false => SharedPair {
                    other,
                    shared: found.shared() - self.marked,
                    weight: found.weight(),
                },
            });
        };
        match self.listed {
            Some(len) => {
                for &b in &touched[..len] {
                    take(b as usize, &mut tally[b as usize]);
                }
            }
            None => {
                for (b, t) in tally.iter_mut().enumerate().skip(self.from) {
                    if !t.is_none() {
                        take(b, t);
                    }
                }
            }
        }
    }
}

/// Every pair of different nodes `(a, b)` that shares a neighbour, for each
/// `a` in `nodes` (every node, when `None`): `emit(a, pairs, out)` is called
/// once per `a` with the pairs in ascending order of `other`, and pushes the
/// rows it makes of them to `out`. The rows come back in the order of
/// `nodes`. A pair is met from both of its ends; keep `other > a` for each
/// pair once.
///
/// `term(z, wa, wb)` is what the shared neighbour `z` adds to the pair's
/// weight, `wa` and `wb` being `z`'s weights in the two lists (1 without
/// weights).
///
/// The work is the sum, over each `a`'s neighbours `z`, of `z`'s holders:
/// quadratic in the holders of a hub. With a `degree_cutoff`, no pair is
/// looked for through a neighbour that has more holders than that, so a pair
/// that shares only such neighbours is left out; one found through another
/// neighbour still counts all it shares.
///
/// Parallel over the nodes; the working memory is at most 20 bytes per node
/// of the graph per thread.
pub fn pairs_sharing_a_neighbor<T: Send>(
    lists: &NeighborLists,
    nodes: Option<&[u32]>,
    degree_cutoff: Option<u32>,
    term: impl Fn(u32, f64, f64) -> f64 + Sync,
    emit: impl Fn(u32, &mut Vec<SharedPair>, &mut Vec<T>) + Sync,
) -> Vec<T> {
    pairs_of_each::<[f64; 2], T, _>(lists, nodes, degree_cutoff, false, term, |a, found, out| {
        let mut pairs = Vec::new();
        found.for_each(|p| pairs.push(p));
        emit(a, &mut pairs, out);
    })
}

/// [`pairs_sharing_a_neighbor`], what it adds up kept as a `C`, and the pairs
/// given to `emit` one at a time. With `once`, only those with `other > a`:
/// each pair once, for half the work.
///
/// **With a cut-off**, the pairs are those found through the neighbours it
/// keeps, and then each needs all it shares. A node that passed a neighbour
/// over goes on to whichever is less work: adding what the neighbours passed
/// over have to the pairs found, or intersecting the two lists of each.
pub(super) fn pairs_of_each<C: Tally, T: Send, F: Fn(u32, f64, f64) -> f64 + Sync>(
    lists: &NeighborLists,
    nodes: Option<&[u32]>,
    degree_cutoff: Option<u32>,
    once: bool,
    term: F,
    emit: impl Fn(u32, PairsOf<C, F>, &mut Vec<T>) + Sync,
) -> Vec<T> {
    let n = lists.n_nodes();
    let count = nodes.map_or(n, <[u32]>::len);
    let held = lists.held();
    let cutoff = degree_cutoff.map_or(usize::MAX, |c| c as usize);
    // Even blocks of few nodes, each a task of its own: the hubs are often
    // together, and one costs as much as thousands of other nodes.
    let block = (count / (16 * current_num_threads())).clamp(1, CHUNK);
    let blocks = Blocks::with_count(count, count.div_ceil(block), |_| 0);
    // One scratch per block being run, so at most one per thread.
    let pool = Mutex::new(Vec::<Scratch<C>>::new());
    let rows: Vec<Vec<T>> = blocks.map(|block| {
        let taken = pool.lock().unwrap().pop();
        let mut s = taken.unwrap_or_else(|| Scratch {
            tally: C::none(n),
            // One more than there can be, so that the next is always
            // written.
            touched: vec![0; n + 1],
        });
        let mut out = Vec::new();
        for i in block {
            let a = nodes.map_or(i as u32, |v| v[i]);
            let wa = lists.weights(a);
            let from = if once { a as usize + 1 } else { 0 };
            // The holders of a's k-th neighbour, and their weights.
            let of = |k: usize, z: u32| {
                let (mut holders, mut wz) = (held.of(z), held.weights_of(z));
                if once {
                    let skip = holders.partition_point(|&b| b <= a);
                    holders = &holders[skip..];
                    wz = wz.get(skip..).unwrap_or(&[]);
                }
                (holders, wz, wa.get(k).copied().unwrap_or(1.0))
            };
            let near = lists.neighbors(a);
            let kept = |z: u32| held.of(z).len() <= cutoff;
            let (mut through, mut over) = (0, 0);
            for &z in near {
                match kept(z) {
                    true => through += held.of(z).len(),
                    false => over += held.of(z).len(),
                }
            }
            let Scratch { tally, touched } = &mut s;
            let mut listed = (through < n / LISTED_BELOW).then_some(0);
            for (k, &z) in near.iter().enumerate().filter(|&(_, &z)| kept(z)) {
                let (holders, wz, wa) = of(k, z);
                let at = |j: usize| wz.get(j).copied().unwrap_or(1.0);
                match &mut listed {
                    Some(len) => {
                        for (j, &b) in holders.iter().enumerate() {
                            let t = &mut tally[b as usize];
                            touched[*len] = b;
                            *len += usize::from(t.is_none());
                            t.add(|| term(z, wa, at(j)));
                        }
                    }
                    None => {
                        for (j, &b) in holders.iter().enumerate() {
                            tally[b as usize].add(|| term(z, wa, at(j)));
                        }
                    }
                }
            }
            if let Some(len) = listed {
                touched[..len].sort_unstable();
            }
            let (mut intersect, mut marked) = (false, 0);
            if over > 0 {
                // The work of each way, in tallies added.
                let adding = match C::ORDERED {
                    true => through + over,
                    false => over,
                } as u64;
                let mut merging = 0;
                let mut pair = |b: u32| {
                    let (x, y) = (near.len() as u64, lists.neighbors(b).len() as u64);
                    merging += match x.max(y) / x.min(y).max(1) >= SEARCH_RATIO as u64 {
                        true => x.min(y) * u64::from(x.max(y).ilog2() + 1),
                        false => x + y,
                    } * MERGE_STEP;
                };
                match listed {
                    Some(len) => touched[..len].iter().for_each(|&b| pair(b)),
                    None => (from..n)
                        .filter(|&b| !tally[b].is_none())
                        .for_each(|b| pair(b as u32)),
                }
                intersect = merging < adding;
                if !intersect && !C::ORDERED {
                    for (k, &z) in near.iter().enumerate().filter(|&(_, &z)| !kept(z)) {
                        for &b in of(k, z).0 {
                            let t = &mut tally[b as usize];
                            if !t.is_none() {
                                t.add(|| 1.0);
                            }
                        }
                    }
                } else if !intersect {
                    // Terms are summed in the order of the neighbours,
                    // so from the start, for the nodes found.
                    match listed {
                        Some(len) => {
                            for &b in &touched[..len] {
                                tally[b as usize] = C::MARK;
                            }
                        }
                        None => {
                            for t in tally[from..].iter_mut().filter(|t| !t.is_none()) {
                                *t = C::MARK;
                            }
                        }
                    }
                    marked = 1;
                    for (k, &z) in near.iter().enumerate() {
                        let (holders, wz, wa) = of(k, z);
                        for (j, &b) in holders.iter().enumerate() {
                            let t = &mut tally[b as usize];
                            if !t.is_none() {
                                t.add(|| term(z, wa, wz.get(j).copied().unwrap_or(1.0)));
                            }
                        }
                    }
                }
            }
            let found = PairsOf {
                lists,
                a,
                scratch: &mut s,
                listed,
                intersect,
                marked,
                from,
                term: &term,
            };
            emit(a, found, &mut out);
        }
        pool.lock().unwrap().push(s);
        out
    });
    let mut all = Vec::with_capacity(rows.iter().map(Vec::len).sum());
    rows.into_iter().for_each(|r| all.extend(r));
    all
}

/// A [`SimilarityMetric`] over the lists, with what it reads of each node
/// computed once.
struct Scorer<'a> {
    metric: SimilarityMetric,
    lists: &'a NeighborLists,
    /// What each shared neighbour adds (Adamic-Adar, resource allocation).
    adds: Vec<f64>,
    /// Each node's size when weighted: its total weight, or for the cosine
    /// its sum of squares. Empty without weights.
    sizes: Vec<f64>,
}

impl<'a> Scorer<'a> {
    /// `degree(z)` is how many nodes have `z` as a neighbour, read only for
    /// a metric that [weighs by it](SimilarityMetric::reads_degrees).
    fn new(
        lists: &'a NeighborLists,
        metric: SimilarityMetric,
        degree: impl Fn(u32) -> usize,
    ) -> Scorer<'a> {
        let weighted = lists.lists.weights.is_some();
        assert!(
            !weighted || metric.takes_weights(),
            "{} has no weighted form",
            metric.name()
        );
        let nodes = 0..lists.n_nodes() as u32;
        let degree = |z: u32| degree(z) as f64;
        let adds = match metric {
            SimilarityMetric::AdamicAdar => nodes
                .clone()
                .map(|z| match degree(z) {
                    // ln 1 is 0: only a node paired with itself reads it.
                    d if d > 1.0 => 1.0 / d.ln(),
                    _ => 0.0,
                })
                .collect(),
            SimilarityMetric::ResourceAllocation => nodes
                .clone()
                .map(|z| match degree(z) {
                    d if d > 0.0 => 1.0 / d,
                    _ => 0.0,
                })
                .collect(),
            _ => Vec::new(),
        };
        let sizes = match (weighted, metric) {
            (false, _) => Vec::new(),
            (true, SimilarityMetric::Cosine) => nodes
                .map(|u| lists.weights(u).iter().map(|w| w * w).sum())
                .collect(),
            (true, _) => nodes.map(|u| lists.weights(u).iter().sum()).collect(),
        };
        Scorer {
            metric,
            lists,
            adds,
            sizes,
        }
    }

    /// What the shared neighbour `z` adds to a pair's weight.
    #[inline]
    fn term(&self, z: u32, wa: f64, wb: f64) -> f64 {
        match self.metric {
            SimilarityMetric::AdamicAdar | SimilarityMetric::ResourceAllocation => {
                self.adds[z as usize]
            }
            SimilarityMetric::Cosine => wa * wb,
            // Without weights, the count.
            _ => wa.min(wb),
        }
    }

    /// The size of `u`'s list, as the metric reads it.
    #[inline]
    fn size(&self, u: u32) -> f64 {
        match self.sizes.get(u as usize) {
            Some(&s) => s,
            None => self.lists.neighbors(u).len() as f64,
        }
    }

    /// The score of a node of size `x` and `pair.other`: 0 where the metric divides by 0,
    /// as for two nodes without neighbours.
    #[inline]
    fn score(&self, x: f64, pair: &SharedPair) -> f64 {
        let y = self.size(pair.other);
        let share = |of: f64| match of > 0.0 {
            // At most 1, which rounding of the weights' sums could pass.
            true => (pair.weight / of).min(1.0),
            false => 0.0,
        };
        match self.metric {
            SimilarityMetric::CommonNeighbors => f64::from(pair.shared),
            SimilarityMetric::Jaccard => share(x + y - pair.weight),
            SimilarityMetric::Overlap => share(x.min(y)),
            SimilarityMetric::Cosine => share((x * y).sqrt()),
            SimilarityMetric::AdamicAdar | SimilarityMetric::ResourceAllocation => pair.weight,
            SimilarityMetric::PreferentialAttachment => x * y,
        }
    }
}

/// Which pairs [`node_similarity`] keeps.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SimilarityLimits {
    /// At most this many others per node, the most similar first.
    pub top_k: Option<u32>,
    /// Only scores of at least this.
    pub min_similarity: Option<f64>,
    /// See [`pairs_sharing_a_neighbor`].
    pub degree_cutoff: Option<u32>,
}

/// Scored pairs of nodes, one entry of each column per pair.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Similarities {
    pub node: Vec<u32>,
    pub other: Vec<u32>,
    pub similarity: Vec<f64>,
    pub shared: Vec<u32>,
}

impl Similarities {
    /// The columns of `rows`, whose nodes are original ids, as nodes of
    /// `topo`.
    fn of(topo: &Topology, rows: Vec<(u32, SharedPair)>) -> Similarities {
        Similarities {
            node: rows.iter().map(|r| topo.node_of_original(r.0)).collect(),
            other: rows
                .iter()
                .map(|r| topo.node_of_original(r.1.other))
                .collect(),
            similarity: rows.iter().map(|r| r.1.weight).collect(),
            shared: rows.iter().map(|r| r.1.shared).collect(),
        }
    }
}

/// For each node of `seeds` (every node, when `None`; repeats are ignored),
/// the other nodes it shares a neighbour with and scores above 0 with, within
/// `limits`: by node in original order, then by similarity, highest first,
/// then by the other node in original order.
///
/// Every pair is in the result from both ends, unless `seeds` or `top_k`
/// leaves one out. Without a limit or seeds that can be every pair of nodes;
/// the caller bounds it. `weights` needs a metric that
/// [takes them](SimilarityMetric::takes_weights).
pub fn node_similarity(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    weights: Option<&[f64]>,
    seeds: Option<&[u32]>,
    metric: SimilarityMetric,
    limits: SimilarityLimits,
    direction: Direction,
) -> Similarities {
    let seeds: Option<Vec<u32>> = seeds.map(|s| {
        let mut s: Vec<u32> = s.iter().map(|&v| topo.original_id(v)).collect();
        s.sort_unstable();
        s.dedup();
        s
    });
    if seeds.as_ref().is_some_and(Vec::is_empty) {
        return Similarities::default();
    }
    let lists = NeighborLists::build(topo, mask, weights, direction);
    let scorer = Scorer::new(&lists, metric, |z| lists.holders(z).len());
    // Without weights every other metric's weight is the count.
    let counts = weights.is_none() && scorer.adds.is_empty();
    let rows = match counts {
        true => best_pairs::<u32>(&scorer, seeds.as_deref(), limits),
        false => best_pairs::<[f64; 2]>(&scorer, seeds.as_deref(), limits),
    };
    Similarities::of(topo, rows)
}

/// [`node_similarity`]'s rows, `(node, pair)` with the pair's score for its
/// weight, what is shared added up as a `C`.
fn best_pairs<C: Tally>(
    scorer: &Scorer,
    seeds: Option<&[u32]>,
    limits: SimilarityLimits,
) -> Vec<(u32, SharedPair)> {
    let least = limits.min_similarity.unwrap_or(0.0);
    let k = limits.top_k.map_or(usize::MAX, |k| k as usize);
    let best_first = |p: &SharedPair, q: &SharedPair| {
        q.weight
            .total_cmp(&p.weight)
            .then_with(|| p.other.cmp(&q.other))
    };
    // How many pairs of a node are held before all but the best `k` go.
    let room = k.saturating_mul(2).max(64);
    pairs_of_each::<C, _, _>(
        scorer.lists,
        seeds,
        limits.degree_cutoff,
        false,
        |z, wa, wb| scorer.term(z, wa, wb),
        |a, found, out| {
            let start = out.len();
            let size = scorer.size(a);
            // Below this a pair is not among the best `k`. (An equal one may
            // be, by its other node.)
            let mut bar = least;
            found.for_each(|mut p| {
                p.weight = scorer.score(size, &p);
                if !(p.weight > 0.0 && p.weight >= bar) {
                    return;
                }
                out.push((a, p));
                if k > 0 && out.len() - start >= room {
                    let pairs = &mut out[start..];
                    let (_, last, _) =
                        pairs.select_nth_unstable_by(k - 1, |p, q| best_first(&p.1, &q.1));
                    bar = last.1.weight;
                    out.truncate(start + k);
                }
            });
            let pairs = &mut out[start..];
            if 0 < k && k < pairs.len() {
                pairs.select_nth_unstable_by(k - 1, |p, q| best_first(&p.1, &q.1));
            }
            let kept = k.min(pairs.len());
            pairs[..kept].sort_unstable_by(|p, q| best_first(&p.1, &q.1));
            out.truncate(start + kept);
        },
    )
}

/// The score of each of `pairs`, in their order, one entry per pair: 0 for
/// two nodes that share nothing, except by preferential attachment. A node
/// paired with itself shares all its neighbours. `weights` as for
/// [`node_similarity`].
pub fn pair_similarity(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    weights: Option<&[f64]>,
    pairs: &[(u32, u32)],
    metric: SimilarityMetric,
    direction: Direction,
) -> Similarities {
    if pairs.is_empty() {
        return Similarities::default();
    }
    // The lists of the nodes in the pairs, not of the graph: a few pairs of a
    // large one read little of it.
    let mut only = vec![false; topo.n_nodes()];
    for &(a, b) in pairs {
        only[topo.original_id(a) as usize] = true;
        only[topo.original_id(b) as usize] = true;
    }
    // How many nodes have a neighbour that a pair shares takes the lists the
    // other way too. Where the pairs' nodes have a good part of the edges (in
    // `Out`, as a guess for any direction), the graph's lists are less work.
    let (out, m) = (topo.out(), topo.n_edges() as u64);
    let slots = || -> u64 {
        let nodes = (0..only.len() as u32).filter(|&o| only[o as usize]);
        nodes
            .map(|o| u64::from(out.degree(topo.node_of_original(o))))
            .sum()
    };
    let degrees = metric.reads_degrees();
    let every = degrees && slots() > m / 4;
    let lists = match every {
        true => NeighborLists::build(topo, mask, weights, direction),
        false => NeighborLists {
            lists: NeighborLists::lists(topo, mask, weights, direction, Some(&only)),
            holders: None,
        },
    };
    let holders = (degrees && !every).then(|| {
        let shared: Vec<Vec<u32>> = pairs
            .par_iter()
            .map(|&(a, b)| {
                let found = RefCell::new(Vec::new());
                lists.shared(topo.original_id(a), topo.original_id(b), |z, _, _| {
                    found.borrow_mut().push(z);
                    0.0
                });
                found.into_inner()
            })
            .collect();
        only.fill(false);
        shared
            .iter()
            .flatten()
            .for_each(|&z| only[z as usize] = true);
        let back = match direction {
            Direction::Out => Direction::In,
            Direction::In => Direction::Out,
            Direction::Both => Direction::Both,
        };
        NeighborLists::lists(topo, mask, None, back, Some(&only))
    });
    let scorer = Scorer::new(&lists, metric, |z| {
        holders.as_ref().unwrap_or(lists.held()).of(z).len()
    });
    let rows: Vec<(u32, SharedPair)> = pairs
        .par_iter()
        .map(|&(a, b)| {
            let (a, b) = (topo.original_id(a), topo.original_id(b));
            let mut p = lists.shared(a, b, |z, wa, wb| scorer.term(z, wa, wb));
            p.weight = scorer.score(scorer.size(a), &p);
            (a, p)
        })
        .collect();
    Similarities::of(topo, rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::topology::NodeOrder;
    use std::collections::{BTreeMap, BTreeSet};

    const METRICS: [SimilarityMetric; 7] = [
        SimilarityMetric::Jaccard,
        SimilarityMetric::Overlap,
        SimilarityMetric::Cosine,
        SimilarityMetric::CommonNeighbors,
        SimilarityMetric::AdamicAdar,
        SimilarityMetric::ResourceAllocation,
        SimilarityMetric::PreferentialAttachment,
    ];

    /// Random rows with self-loops, parallel and reciprocal ones, and a hub.
    fn rows(n: u32, m: u32) -> (Vec<u32>, Vec<u32>, Vec<f64>, EdgeMask) {
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = |k: u32| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x % u64::from(k)) as u32
        };
        let (mut src, mut dst, mut w, mut keep) = (vec![], vec![], vec![], vec![]);
        for i in 0..m {
            src.push(next(n));
            dst.push(if i % 5 == 0 { n - 1 } else { next(n) });
            w.push(f64::from(next(7)) * 0.5);
            keep.push(next(4) != 0);
        }
        (src, dst, w, EdgeMask::from_bools(&keep))
    }

    /// The definitions, over maps from neighbour to weight.
    fn by_definition(
        lists: &[BTreeMap<u32, f64>],
        weighted: bool,
        metric: SimilarityMetric,
        a: usize,
        b: usize,
    ) -> (f64, u32) {
        let (na, nb) = (&lists[a], &lists[b]);
        let shared: Vec<u32> = na.keys().filter(|z| nb.contains_key(z)).copied().collect();
        let union: BTreeSet<u32> = na.keys().chain(nb.keys()).copied().collect();
        let w = |l: &BTreeMap<u32, f64>, z: &u32| match weighted {
            true => l.get(z).copied().unwrap_or(0.0),
            false => f64::from(u8::from(l.contains_key(z))),
        };
        let total = |l: &BTreeMap<u32, f64>| l.keys().map(|z| w(l, z)).sum::<f64>();
        let less: f64 = shared.iter().map(|z| w(na, z).min(w(nb, z))).sum();
        let more: f64 = union.iter().map(|z| w(na, z).max(w(nb, z))).sum();
        let dot: f64 = shared.iter().map(|z| w(na, z) * w(nb, z)).sum();
        let norm = |l: &BTreeMap<u32, f64>| l.keys().map(|z| w(l, z).powi(2)).sum::<f64>().sqrt();
        let d = |z: &u32| lists.iter().filter(|l| l.contains_key(z)).count() as f64;
        let over = |x: f64, y: f64| if y > 0.0 { x / y } else { 0.0 };
        let score = match metric {
            SimilarityMetric::CommonNeighbors => shared.len() as f64,
            SimilarityMetric::Jaccard => over(less, more),
            SimilarityMetric::Overlap => over(less, total(na).min(total(nb))),
            SimilarityMetric::Cosine => over(dot, norm(na) * norm(nb)),
            SimilarityMetric::AdamicAdar => shared
                .iter()
                .map(d)
                .filter(|&d| d > 1.0)
                .map(|d| 1.0 / d.ln())
                .sum(),
            SimilarityMetric::ResourceAllocation => shared.iter().map(|z| 1.0 / d(z)).sum(),
            SimilarityMetric::PreferentialAttachment => (na.len() * nb.len()) as f64,
        };
        (score, shared.len() as u32)
    }

    #[test]
    fn matches_the_definitions() {
        let n = 60u32;
        let (src, dst, w, mask) = rows(n, 300);
        let t = Topology::build(n as usize + 1, src.clone(), dst.clone());
        let all: Vec<(u32, u32)> = (0..=n).flat_map(|a| (0..=n).map(move |b| (a, b))).collect();
        for direction in [Direction::Out, Direction::In, Direction::Both] {
            for mask in [None, Some(&mask)] {
                let mut lists = vec![BTreeMap::<u32, f64>::new(); n as usize + 1];
                for e in 0..src.len() {
                    let (u, v) = (src[e], dst[e]);
                    if u == v || mask.is_some_and(|m| !m.keep(e as u32)) {
                        continue;
                    }
                    let mut add = |u: u32, v: u32| {
                        lists[u as usize]
                            .entry(v)
                            .and_modify(|x| match direction {
                                Direction::Both => *x = x.min(w[e]),
                                _ => *x += w[e],
                            })
                            .or_insert(w[e]);
                    };
                    if direction != Direction::In {
                        add(u, v);
                    }
                    if direction != Direction::Out {
                        add(v, u);
                    }
                }
                for metric in METRICS {
                    for weights in [None, Some(&w[..])] {
                        if weights.is_some() && !metric.takes_weights() {
                            continue;
                        }
                        let got = pair_similarity(&t, mask, weights, &all, metric, direction);
                        let mut positive = BTreeMap::new();
                        for (i, &(a, b)) in all.iter().enumerate() {
                            let (want, shared) = by_definition(
                                &lists,
                                weights.is_some(),
                                metric,
                                a as usize,
                                b as usize,
                            );
                            let x = got.similarity[i];
                            assert!((x - want).abs() < 1e-9, "{metric:?} {a} {b}: {x} {want}");
                            assert_eq!(got.shared[i], shared);
                            if a != b && shared > 0 && x > 0.0 {
                                positive.insert((a, b), (x.to_bits(), shared));
                            }
                        }
                        // The enumeration finds exactly the pairs that share
                        // a neighbour, with the same scores bit for bit.
                        let found = node_similarity(
                            &t,
                            mask,
                            weights,
                            None,
                            metric,
                            SimilarityLimits::default(),
                            direction,
                        );
                        assert_eq!(found.node.len(), positive.len());
                        for i in 0..found.node.len() {
                            assert_eq!(
                                positive[&(found.node[i], found.other[i])],
                                (found.similarity[i].to_bits(), found.shared[i])
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn limits_keep_the_best_in_node_order() {
        let (src, dst, _, _) = rows(120, 900);
        let t = Topology::build(120, src, dst);
        let run = |seeds: Option<&[u32]>, limits| {
            let s = node_similarity(
                &t,
                None,
                None,
                seeds,
                SimilarityMetric::Jaccard,
                limits,
                Direction::Out,
            );
            (0..s.node.len())
                .map(|i| (s.node[i], s.other[i], s.similarity[i], s.shared[i]))
                .collect::<Vec<_>>()
        };
        let mut all = run(None, SimilarityLimits::default());
        let given = all.clone();
        all.sort_by(|p, q| p.0.cmp(&q.0).then(q.2.total_cmp(&p.2)).then(p.1.cmp(&q.1)));
        assert_eq!(given, all);
        for k in [1, 3, 1000] {
            let top = SimilarityLimits {
                top_k: Some(k),
                ..Default::default()
            };
            let mut seen = BTreeMap::new();
            let want: Vec<_> = all
                .iter()
                .filter(|r| {
                    let c = seen.entry(r.0).or_insert(0);
                    *c += 1;
                    *c <= k
                })
                .copied()
                .collect();
            assert_eq!(run(None, top), want);
        }
        let least = SimilarityLimits {
            min_similarity: Some(0.25),
            ..Default::default()
        };
        let want: Vec<_> = all.iter().filter(|r| r.2 >= 0.25).copied().collect();
        assert!(!want.is_empty() && want.len() < all.len());
        assert_eq!(run(None, least), want);
        let seeded = run(Some(&[9, 4, 9]), SimilarityLimits::default());
        let want: Vec<_> = all
            .iter()
            .filter(|r| r.0 == 4 || r.0 == 9)
            .copied()
            .collect();
        assert_eq!(seeded, want);
        assert!(run(Some(&[]), SimilarityLimits::default()).is_empty());
        // A cutoff leaves out the pairs that share only hubs; the rest keep
        // their scores.
        let lists = NeighborLists::build(&t, None, None, Direction::Out);
        let cut = SimilarityLimits {
            degree_cutoff: Some(10),
            ..Default::default()
        };
        let want: Vec<_> = all
            .iter()
            .filter(|r| {
                lists
                    .neighbors(r.0)
                    .iter()
                    .any(|&z| lists.holders(z).len() <= 10 && lists.neighbors(r.1).contains(&z))
            })
            .copied()
            .collect();
        assert!(!want.is_empty() && want.len() < all.len());
        assert_eq!(run(None, cut), want);
    }

    /// A locality relabel changes neither the rows, their order nor a bit of
    /// a score.
    #[test]
    fn a_relabel_changes_nothing() {
        let (src, dst, w, _) = rows(200, 1500);
        let plain = Topology::build(200, src.clone(), dst.clone());
        let relabelled = Topology::build_ordered(200, src, dst, NodeOrder::InDegree);
        assert!(relabelled.original_ids().is_some());
        for (metric, weights) in [
            (SimilarityMetric::AdamicAdar, None),
            (SimilarityMetric::Cosine, Some(&w[..])),
        ] {
            for direction in [Direction::Out, Direction::In, Direction::Both] {
                let run = |t: &Topology| {
                    let limits = SimilarityLimits {
                        top_k: Some(4),
                        ..Default::default()
                    };
                    let s = node_similarity(t, None, weights, None, metric, limits, direction);
                    (0..s.node.len())
                        .map(|i| {
                            (
                                t.original_id(s.node[i]),
                                t.original_id(s.other[i]),
                                s.similarity[i].to_bits(),
                                s.shared[i],
                            )
                        })
                        .collect::<Vec<_>>()
                };
                assert_eq!(run(&plain), run(&relabelled));
            }
        }
    }

    #[test]
    fn a_projection_keeps_each_pair_once() {
        // 0, 1 and 2 point to 3; 0 and 1 to 4 as well.
        let t = Topology::build(5, vec![0, 1, 2, 0, 1], vec![3, 3, 3, 4, 4]);
        let lists = NeighborLists::build(&t, None, None, Direction::Out);
        let pairs = pairs_sharing_a_neighbor(
            &lists,
            None,
            None,
            |_, _, _| 1.0,
            |a, pairs, out| {
                let once = pairs.iter().filter(|p| p.other > a);
                out.extend(once.map(|p| (a, p.other, p.shared, p.weight)));
            },
        );
        assert_eq!(pairs, [(0, 1, 2, 2.0), (0, 2, 1, 1.0), (1, 2, 1, 1.0)]);
    }

    #[test]
    fn names_round_trip() {
        let names: Vec<&str> = METRICS.iter().map(|m| m.name()).collect();
        assert_eq!(names, SimilarityMetric::NAMES);
        for m in METRICS {
            assert_eq!(SimilarityMetric::parse(m.name()), Some(m));
        }
        assert_eq!(SimilarityMetric::parse("dice"), None);
    }

    /// Every way a node's pairs are added up (listed or not, whole or cut
    /// off and then completed either way, as counts or as sums) gives what
    /// intersecting the two lists of each pair does, bit for bit.
    #[test]
    fn every_way_of_adding_up_agrees() {
        for (n, m) in [(40u32, 300u32), (200, 700), (200, 3000)] {
            let (src, dst, w, _) = rows(n, m);
            let t = Topology::build(n as usize, src, dst);
            for direction in [Direction::Out, Direction::In, Direction::Both] {
                for (metric, weights) in [
                    (SimilarityMetric::Jaccard, None),
                    (SimilarityMetric::AdamicAdar, None),
                    (SimilarityMetric::Cosine, Some(&w[..])),
                ] {
                    let lists = NeighborLists::build(&t, None, weights, direction);
                    for cutoff in [None, Some(3), Some(12), Some(40)] {
                        // The pairs with a shared neighbour the cut-off keeps.
                        let pairs: Vec<(u32, u32)> = (0..n)
                            .flat_map(|a| (0..n).map(move |b| (a, b)))
                            .filter(|&(a, b)| {
                                a != b
                                    && lists.neighbors(a).iter().any(|z| {
                                        cutoff.is_none_or(|c| lists.holders(*z).len() <= c)
                                            && lists.neighbors(b).binary_search(z).is_ok()
                                    })
                            })
                            .collect();
                        let each = pair_similarity(&t, None, weights, &pairs, metric, direction);
                        // One pair reads the lists of its nodes alone.
                        for i in (0..pairs.len()).step_by(pairs.len() / 4 + 1) {
                            let one = pair_similarity(
                                &t,
                                None,
                                weights,
                                &pairs[i..=i],
                                metric,
                                direction,
                            );
                            assert_eq!(one.similarity[0].to_bits(), each.similarity[i].to_bits());
                            assert_eq!(one.shared[0], each.shared[i]);
                        }
                        let mut want: Vec<(u32, u64, u32, u32)> = (0..pairs.len())
                            .filter(|&i| each.similarity[i] > 0.0)
                            .map(|i| {
                                let best_first = !each.similarity[i].to_bits();
                                (each.node[i], best_first, each.other[i], each.shared[i])
                            })
                            .collect();
                        want.sort_unstable();
                        for top_k in [None, Some(3)] {
                            let limits = SimilarityLimits {
                                top_k,
                                min_similarity: None,
                                degree_cutoff: cutoff.map(|c| c as u32),
                            };
                            let got =
                                node_similarity(&t, None, weights, None, metric, limits, direction);
                            let got: Vec<_> = (0..got.node.len())
                                .map(|i| {
                                    let bits = !got.similarity[i].to_bits();
                                    (got.node[i], bits, got.other[i], got.shared[i])
                                })
                                .collect();
                            let k = top_k.map_or(usize::MAX, |k| k as usize);
                            let want: Vec<_> = want
                                .chunk_by(|x, y| x.0 == y.0)
                                .flat_map(|of| of.iter().take(k))
                                .copied()
                                .collect();
                            assert_eq!(got, want, "{metric:?} {direction:?} {cutoff:?} {n} {m}");
                        }
                    }
                }
            }
        }
    }
}
