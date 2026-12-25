//! Label propagation — community detection by iterated neighbour-majority voting.
//!
//! Each node adopts the label held by the plurality of its neighbours; iterated
//! to a fixpoint. Updates are *asynchronous* in a `seed`-derived sweep order (a
//! node sees its neighbours' already-updated labels within a sweep), which is the
//! Raghavan et al. formulation — it avoids the two-colour oscillation that a
//! fully-synchronous update suffers on bipartite structure. Ties are broken
//! toward the smallest label id so the result is deterministic regardless of hash
//! iteration order.
//!
//! **Multiplicity:** votes are tallied per CSR slot, so parallel edges cast
//! parallel votes (multiplicity-is-rows) — a heavily-parallel neighbour pulls
//! proportionally harder.
//!
//! With `parallel`, sweeps run in fixed sub-rounds instead (#453, see
//! [`label_propagation_parallel`]), the frame of Louvain's parallel local
//! moving (#387): deterministic on any thread count, but not the serial run's
//! labels.
//!
//! A vote can count its edge's weight ([`label_propagation_weighted`]), and a
//! run can start from the labels known for some nodes instead of one of its
//! own per node ([`label_propagation_from`], URSA-193).

use std::borrow::Cow;
use std::ops::AddAssign;
use std::sync::atomic::{AtomicI32, AtomicU8, Ordering::Relaxed};
use std::sync::Mutex;

use crate::parallel::*;

use super::linked::Linked;
use super::rng::{shuffled_order, DEFAULT_SEED};
use super::slot_weights::SlotWeighted;
use super::subrounds::{places, run_of, sub_rounds};
use crate::topology::{Adjacency, EdgeMask, Topology};

/// What a label propagation run gives: a label per node, and how it stopped
/// (URSA-132).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Labels {
    /// `labels[u]` is dense node `u`'s community label.
    pub labels: Vec<u32>,
    /// The sweeps run.
    pub sweeps: u32,
    /// Whether the last sweep changed no label: `false` when the run stopped
    /// at `max_iter` with labels still changing. An empty graph has
    /// converged.
    pub converged: bool,
}

impl Labels {
    /// The run over no nodes.
    fn empty() -> Labels {
        Labels {
            labels: Vec::new(),
            sweeps: 0,
            converged: true,
        }
    }
}

/// Community label per node. Communities are treated as undirected (a node votes
/// over both its out- and in-neighbours). Iterates until a full sweep changes no
/// label or `max_iter` sweeps have run; the result says which
/// ([`Labels::converged`]). Labels are original node ids (one
/// representative per community; see [`Topology::original_ids`]), not
/// necessarily a contiguous `0..k`. A subgraph `mask` restricts voting to kept
/// edges.
///
/// The visit order and the ties follow the node numbering, so a topology
/// relabelled for locality (#172) can give other communities for a seed than
/// one in first-seen order, of the same quality.
///
/// An isolated node never votes and is never voted for, so it keeps its own
/// label; a graph with many runs over its linked nodes only (#326), visited in
/// the order the seeded permutation of every node gives them, with the same
/// labels.
///
/// `parallel` runs each sweep in fixed sub-rounds whose nodes vote in
/// parallel ([`label_propagation_parallel`]): faster on many cores, and as
/// deterministic (the same labels on any thread count), but not the serial
/// run's labels. It has no NetworkX equivalent.
pub fn label_propagation(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    max_iter: u32,
    seed: Option<u64>,
    parallel: bool,
) -> Labels {
    if topo.n_nodes() == 0 {
        return Labels::empty();
    }
    let inc = in_side(topo, mask.is_some());
    let linked = linked_nodes(topo, &inc, mask);
    let linked = linked.worth_it().then_some(&linked);
    let run = if parallel {
        label_propagation_parallel(topo, &inc, mask, max_iter, seed, linked)
    } else {
        label_propagation_over(topo, &inc, mask, max_iter, seed, linked)
    };
    drop(inc);
    in_original_ids(topo, run)
}

/// [`label_propagation`] with each neighbour's vote counting the weight of
/// its edge: `weights`, per edge row, non-negative. An edge of weight 0 casts
/// no vote. With every weight 1 the labels are the unweighted run's.
///
/// # Panics
///
/// If `weights` is not one per edge.
pub fn label_propagation_weighted(
    topo: &Topology,
    weights: &[f64],
    mask: Option<&EdgeMask>,
    max_iter: u32,
    seed: Option<u64>,
    parallel: bool,
) -> Labels {
    assert_eq!(weights.len(), topo.n_edges(), "one weight per edge");
    if topo.n_nodes() == 0 {
        return Labels::empty();
    }
    let inc = in_side(topo, true);
    let linked = linked_nodes(topo, &inc, mask);
    let linked = linked.worth_it().then_some(&linked);
    let edges = Weighted::new(topo, &inc, mask, weights);
    let start = Start::own(linked.map_or(topo.n_nodes(), Linked::len));
    let run = sweeps(
        &edges,
        topo.n_nodes(),
        start,
        max_iter,
        seed,
        linked,
        parallel,
    );
    drop(inc);
    in_original_ids(topo, run)
}

/// The label of a node no label reaches, in [`label_propagation_from`].
pub const NO_LABEL: u32 = u32::MAX;

/// Label propagation from the labels known for some nodes (URSA-193): semi-
/// supervised, where [`label_propagation`] finds groups of its own.
///
/// `known` gives a label (any number below [`NO_LABEL`]) or `None` per node.
/// With `fixed` a node keeps its known label; without, it votes on it like
/// any other. `weights` as in [`label_propagation_weighted`].
///
/// 1. **Spread.** The labels move out one edge at a time: in each round,
///    every node without a label that has a neighbour with one takes the
///    label most of those neighbours hold (the smallest of those tied), all
///    at once. So a node starts from the nearest known labels, whatever the
///    visit order.
/// 2. **Sweep**, as [`label_propagation`] does, until a sweep changes
///    nothing, except that a node whose own label is among the most voted
///    keeps it. (The smallest label of a tie is an arbitrary choice between
///    labels that name nodes; here it would favour one of the caller's.)
///
/// A node that no label reaches, for want of a path of edges the mask keeps
/// (of weight above 0) from a labelled node, gets [`NO_LABEL`]: it never
/// votes. Labels in the result are the caller's, not node ids. Deterministic
/// for a seed on any thread count.
///
/// # Panics
///
/// If `known` is not one per node, or `weights` not one per edge.
#[allow(clippy::too_many_arguments)]
pub fn label_propagation_from(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    known: &[Option<u32>],
    fixed: bool,
    max_iter: u32,
    seed: Option<u64>,
    parallel: bool,
) -> Labels {
    let n = topo.n_nodes();
    assert_eq!(known.len(), n, "one label or none per node");
    if n == 0 {
        return Labels::empty();
    }
    let inc = in_side(topo, mask.is_some() || weights.is_some());
    let linked = linked_nodes(topo, &inc, mask);
    let linked = linked.worth_it().then_some(&linked);
    let known = Known {
        labels: known,
        fixed,
    };
    match weights {
        None => {
            let edges = OneEach::new(topo, &inc, mask);
            from_known(&edges, known, max_iter, seed, linked, parallel)
        }
        Some(w) => {
            assert_eq!(w.len(), topo.n_edges(), "one weight per edge");
            let edges = Weighted::new(topo, &inc, mask, w);
            from_known(&edges, known, max_iter, seed, linked, parallel)
        }
    }
}

/// How a node's neighbours vote: an edge at a time, in both adjacencies,
/// each edge with what its vote counts for (above 0).
trait Ballots: Sync {
    type Count: Copy + Default + PartialOrd + AddAssign + Send;

    /// Whether [`lead`](Self::lead) can be more than 1, so that a vote finds
    /// the next label's count for it.
    const LEADS: bool;

    /// How much a node's neighbours may change before it must vote again,
    /// when its winner has `most` votes and the next label `second`: at least
    /// 1, in the units of [`cost`].
    fn lead(most: Self::Count, second: Self::Count) -> i32;

    /// The most neighbours node `u` can have votes from.
    fn degree(&self, u: u32) -> usize;

    /// `f(v, c)` for each neighbour `v` of `u` whose vote counts `c`.
    fn each(&self, u: u32, f: impl FnMut(u32, Self::Count));
}

/// The two adjacencies and the edges read of them.
#[derive(Clone, Copy)]
struct OneEach<'a> {
    out: &'a Adjacency,
    inc: &'a Adjacency,
    mask: Option<&'a EdgeMask>,
}

impl<'a> OneEach<'a> {
    fn new(topo: &'a Topology, inc: &'a Adjacency, mask: Option<&'a EdgeMask>) -> Self {
        OneEach {
            out: topo.out(),
            inc,
            mask,
        }
    }
}

/// Every edge counts 1.
impl Ballots for OneEach<'_> {
    type Count = u32;
    const LEADS: bool = true;

    #[inline(always)]
    fn lead(most: u32, second: u32) -> i32 {
        (most - second).clamp(1, i32::MAX as u32) as i32
    }

    #[inline(always)]
    fn degree(&self, u: u32) -> usize {
        self.out.degree(u) as usize + self.inc.degree(u) as usize
    }

    #[inline(always)]
    fn each(&self, u: u32, mut f: impl FnMut(u32, u32)) {
        each_kept(self.out, u, self.mask, |v| f(v, 1));
        each_kept(self.inc, u, self.mask, |v| f(v, 1));
    }
}

/// An edge counts its weight; one of weight 0 casts no vote. The weights are
/// gathered once into the slot order of each adjacency, so a vote reads them
/// in step with the neighbours: by edge row, a read at random per vote took
/// most of the time weights cost (URSA-204).
struct Weighted<'a> {
    edges: OneEach<'a>,
    by_slot: SlotWeighted<'a>,
}

impl<'a> Weighted<'a> {
    fn new(
        topo: &'a Topology,
        inc: &'a Adjacency,
        mask: Option<&'a EdgeMask>,
        weights: &'a [f64],
    ) -> Self {
        Weighted {
            edges: OneEach::new(topo, inc, mask),
            by_slot: SlotWeighted::over(Some(topo.out()), Some(inc), weights, mask),
        }
    }
}

impl Ballots for Weighted<'_> {
    type Count = f64;
    const LEADS: bool = false;

    /// Any change: a sum of weights rounds, so a lead over it proves nothing.
    #[inline(always)]
    fn lead(_: f64, _: f64) -> i32 {
        1
    }

    #[inline(always)]
    fn degree(&self, u: u32) -> usize {
        self.edges.degree(u)
    }

    #[inline(always)]
    fn each(&self, u: u32, mut f: impl FnMut(u32, f64)) {
        self.by_slot.for_each(u, |v, w| {
            if w > 0.0 {
                f(v, w);
            }
        });
    }
}

/// The labels a run is given.
#[derive(Clone, Copy)]
struct Known<'a> {
    /// Per node.
    labels: &'a [Option<u32>],
    fixed: bool,
}

/// The state the sweeps start from, over their working nodes.
struct Start {
    /// Labels, each below `n_labels`, or [`NO_LABEL`] for a node that has
    /// none and no neighbour with one: it takes no part.
    label: Vec<u32>,
    n_labels: usize,
    /// The nodes that never change their label.
    fixed: Option<Vec<bool>>,
    /// Whether a node keeps its label when it is among the most voted; it
    /// takes the smallest of them otherwise.
    keep: bool,
}

impl Start {
    /// Every node of `width` with a label of its own.
    fn own(width: usize) -> Start {
        Start {
            label: (0..width as u32).collect(),
            n_labels: width,
            fixed: None,
            keep: false,
        }
    }

    /// Whether node `u` never changes its label.
    #[inline(always)]
    fn is_fixed(&self, u: u32) -> bool {
        self.fixed.as_ref().is_some_and(|f| f[u as usize])
    }

    /// Whether node `u` votes on its label.
    fn votes(&self, u: u32) -> bool {
        self.label[u as usize] != NO_LABEL && !self.is_fixed(u)
    }
}

/// Whether label `l` with `c` votes beats `best` with `most`, for a node that
/// holds `cur`: more votes, or on a tie the node's own label (with `keep`),
/// then the smallest.
#[inline(always)]
fn beats<C: PartialOrd>((l, c): (u32, C), (best, most): (u32, C), cur: u32, keep: bool) -> bool {
    c > most || (c == most && ((l < best && !(keep && best == cur)) || (keep && l == cur)))
}

/// What a neighbour's move from label `old` to `new` takes, at most, from the
/// lead of a node that holds `held`, per edge between them.
///
/// The lead is the votes of the node's label less those of the next one
/// ([`Ballots::lead`]). A neighbour that leaves the node's label takes a vote
/// from it and may give one to its rival: 2. One that goes from another label
/// to another gives a rival one: 1. One that takes the node's label only
/// strengthens it: 0. While the sum of these is below the lead, the node's
/// label still has more votes than any other, so a vote would change nothing
/// and is skipped (URSA-234). A hub whose label leads by a million votes so
/// does not count its millions of neighbours again because one of them moved.
#[inline(always)]
fn cost(held: u32, old: u32, new: u32) -> i32 {
    i32::from(held != new) * (1 + i32::from(held == old))
}

/// What is left of each node's lead since its last vote ([`cost`]): a node
/// with nothing left votes.
///
/// A byte a node, since every change reads its neighbours' at random; a lead
/// of [`Leads::FAR`] or more, which few nodes have, is counted in an array of
/// its own.
struct Leads {
    /// The lead left, or `FAR` for one counted in `far`, until that is used
    /// up.
    near: Vec<AtomicU8>,
    far: Vec<AtomicI32>,
}

impl Leads {
    const FAR: u8 = u8::MAX;

    /// For `width` nodes, of which `votes` says which ever vote: those have
    /// nothing left. The others must not be charged. Without `wide` no lead
    /// is above 1.
    fn new(width: usize, wide: bool, votes: impl Fn(u32) -> bool) -> Leads {
        Leads {
            near: (0..width as u32)
                .map(|u| AtomicU8::new(u8::from(!votes(u))))
                .collect(),
            far: (0..if wide { width } else { 0 })
                .map(|_| AtomicI32::new(0))
                .collect(),
        }
    }

    /// Whether node `u` has nothing left.
    #[inline(always)]
    fn spent(&self, u: u32) -> bool {
        self.near[u as usize].load(Relaxed) == 0
    }

    /// Give node `u` the lead `lead`, 0 or more. Not while others charge it.
    #[inline(always)]
    fn set(&self, u: u32, lead: i32) {
        let near = if lead < i32::from(Self::FAR) {
            lead as u8
        } else {
            self.far[u as usize].store(lead, Relaxed);
            Self::FAR
        };
        self.near[u as usize].store(near, Relaxed);
    }

    /// Take `c` from node `u`'s lead; whether that used it up. Of the threads
    /// that take from one lead one is told so, and which nodes are used up
    /// does not depend on their order.
    #[inline(always)]
    fn charge(&self, u: u32, c: i32) -> bool {
        let near = &self.near[u as usize];
        let mut left = near.load(Relaxed);
        loop {
            if left == 0 || c == 0 {
                return false;
            }
            if left == Self::FAR {
                return self.charge_far(u, c);
            }
            let less = left.saturating_sub(c as u8);
            match near.compare_exchange_weak(left, less, Relaxed, Relaxed) {
                Ok(_) => return less == 0,
                Err(now) => left = now,
            }
        }
    }

    /// [`charge`](Self::charge) of a lead counted in `far`. It cannot wrap:
    /// once it is used up only the threads already here still take from it.
    fn charge_far(&self, u: u32, c: i32) -> bool {
        let before = self.far[u as usize].fetch_sub(c, Relaxed);
        let used_up = before > 0 && before <= c;
        if used_up {
            self.near[u as usize].store(0, Relaxed);
        }
        used_up
    }

    /// [`charge`](Self::charge) with no other thread at it, so without
    /// atomic updates.
    #[inline(always)]
    fn charge_alone(&self, u: u32, c: i32) {
        let near = &self.near[u as usize];
        let left = near.load(Relaxed);
        if left != Self::FAR {
            near.store(left.saturating_sub(c as u8), Relaxed);
        } else {
            let far = &self.far[u as usize];
            let less = far.load(Relaxed) - c;
            far.store(less, Relaxed);
            if less <= 0 {
                near.store(0, Relaxed);
            }
        }
    }
}

/// [`label_propagation_from`] over `edges`.
fn from_known<B: Ballots>(
    edges: &B,
    known: Known,
    max_iter: u32,
    seed: Option<u64>,
    linked: Option<&Linked>,
    parallel: bool,
) -> Labels {
    let n = known.labels.len();
    // The labels given, numbered in order, so that ties fall as they would
    // between the labels.
    let mut given: Vec<u32> = known.labels.iter().flatten().copied().collect();
    given.sort_unstable();
    given.dedup();
    let number = |l: u32| given.partition_point(|&g| g < l) as u32;
    let mut label: Vec<u32> = known
        .labels
        .iter()
        .map(|l| l.map_or(NO_LABEL, number))
        .collect();
    spread(edges, &mut label, given.len());

    let fixed = |v: u32| known.labels[v as usize].is_some();
    let start = match linked {
        None => Start {
            fixed: known.fixed.then(|| (0..n as u32).map(fixed).collect()),
            label: label.clone(),
            n_labels: given.len(),
            keep: true,
        },
        Some(l) => Start {
            fixed: known
                .fixed
                .then(|| l.nodes().iter().map(|&v| fixed(v)).collect()),
            label: l.nodes().iter().map(|&v| label[v as usize]).collect(),
            n_labels: given.len(),
            keep: true,
        },
    };
    let mut run = sweeps_of(edges, n, start, max_iter, seed, linked, parallel);
    if let Some(l) = linked {
        run.labels = l.expand(&run.labels, |v| label[v as usize]);
    }
    for l in run.labels.iter_mut().filter(|l| **l != NO_LABEL) {
        *l = given[*l as usize];
    }
    run
}

/// Give every node a path joins to a labelled one a label, outward one edge
/// at a time: a round labels the unlabelled neighbours of the nodes the last
/// one labelled, each by the votes of all its neighbours with a label before
/// the round. `label` holds a label below `n_labels` or [`NO_LABEL`].
fn spread<B: Ballots>(edges: &B, label: &mut [u32], n_labels: usize) {
    let mut last: Vec<u32> = (0..label.len() as u32)
        .filter(|&u| label[u as usize] != NO_LABEL)
        .collect();
    let mut met = vec![false; label.len()];
    let mut votes = Votes::default();
    while !last.is_empty() {
        let mut next: Vec<u32> = Vec::new();
        for &u in &last {
            edges.each(u, |v, _| {
                if label[v as usize] == NO_LABEL && !std::mem::replace(&mut met[v as usize], true) {
                    next.push(v);
                }
            });
        }
        let taken: Vec<u32> = next
            .iter()
            .map(|&u| {
                votes.begin(edges.degree(u), n_labels);
                edges.each(u, |v, c| {
                    if label[v as usize] != NO_LABEL {
                        votes.add(label[v as usize], c);
                    }
                });
                votes
                    .take_best(NO_LABEL, false)
                    .map_or(NO_LABEL, |(l, _, _)| l)
            })
            .collect();
        for (&u, l) in next.iter().zip(taken) {
            label[u as usize] = l;
        }
        last = next;
    }
}

/// The sweeps from `start`, serial or in parallel, with the labels, each a
/// working node, as node ids over every node.
fn sweeps<B: Ballots>(
    edges: &B,
    n: usize,
    start: Start,
    max_iter: u32,
    seed: Option<u64>,
    linked: Option<&Linked>,
    parallel: bool,
) -> Labels {
    let mut run = sweeps_of(edges, n, start, max_iter, seed, linked, parallel);
    if let Some(l) = linked {
        run.labels = l.expand_labels(&run.labels);
    }
    run
}

/// The sweeps from `start`: labels over the working nodes, as `start` numbers
/// them.
fn sweeps_of<B: Ballots>(
    edges: &B,
    n: usize,
    start: Start,
    max_iter: u32,
    seed: Option<u64>,
    linked: Option<&Linked>,
    parallel: bool,
) -> Labels {
    match parallel {
        true => sweeps_parallel(edges, n, start, max_iter, seed, linked),
        false => sweeps_serial(edges, n, start, max_iter, seed, linked),
    }
}

/// The in-adjacency, read for this call only, so a stored index is not grown
/// by one (URSA-158). Without a mask or weights (`rows` false) nothing reads
/// an edge's row, and a vote does not depend on the order it is counted in,
/// so the neighbours alone do, at half the memory (URSA-234).
fn in_side(topo: &Topology, rows: bool) -> Cow<'_, Adjacency> {
    match rows {
        true => topo.incoming_for_call(),
        false => topo.in_neighbors_for_call(),
    }
}

/// The nodes with an edge `mask` keeps.
fn linked_nodes(topo: &Topology, inc: &Adjacency, mask: Option<&EdgeMask>) -> Linked {
    match mask {
        // Unmasked, the two adjacencies' offsets say which nodes have edges.
        None => {
            let out = topo.out();
            Linked::from_fn(topo.n_nodes(), |u| out.degree(u) > 0 || inc.degree(u) > 0)
        }
        Some(_) => Linked::of(topo, mask),
    }
}

/// `run` with each label, a node, named by its original id (#172).
fn in_original_ids(topo: &Topology, mut run: Labels) -> Labels {
    if topo.original_ids().is_some() {
        for l in run.labels.iter_mut() {
            *l = topo.original_id(*l);
        }
    }
    run
}

/// [`label_propagation`], compact over `linked` when given.
///
/// A node votes again only once enough of its neighbours' labels have changed
/// since its last vote to change its winner (#453, [`cost`]): otherwise it
/// would vote for the label it holds. So late sweeps, which change few labels,
/// read few adjacencies, and the labels are those of voting every node every
/// sweep.
fn label_propagation_over(
    topo: &Topology,
    inc: &Adjacency,
    mask: Option<&EdgeMask>,
    max_iter: u32,
    seed: Option<u64>,
    linked: Option<&Linked>,
) -> Labels {
    let start = Start::own(linked.map_or(topo.n_nodes(), Linked::len));
    let edges = OneEach::new(topo, inc, mask);
    sweeps(&edges, topo.n_nodes(), start, max_iter, seed, linked, false)
}

/// The serial sweeps of [`label_propagation_over`], from `start`, over the
/// `n` nodes whose votes `edges` gives.
fn sweeps_serial<B: Ballots>(
    edges: &B,
    n: usize,
    mut start: Start,
    max_iter: u32,
    seed: Option<u64>,
    linked: Option<&Linked>,
) -> Labels {
    let width = linked.map_or(n, Linked::len);
    // The node of compact node `u`, and the compact node of node `v`.
    let node = |u: u32| linked.map_or(u, |l| l.nodes()[u as usize]);
    let at = |v: u32| linked.map_or(v, |l| l.compact(v));
    // How much each node's neighbours may still change before it must vote
    // again: its winner's lead at its last vote less what their changes since
    // took from it ([`cost`]); with nothing left it votes (as every node
    // before its first vote). A vote depends only on the neighbours' labels, and a
    // node holds the label it last voted for, so a node with some of its lead
    // left would vote for the label it holds: it is skipped, with the same
    // labels. A fixed node, or one no label reaches, never votes.
    let leads = Leads::new(width, B::LEADS, |u| start.votes(u));
    let mut label = std::mem::take(&mut start.label);
    let order = shuffled_order(n, seed.unwrap_or(DEFAULT_SEED));
    let order = match linked {
        None => order,
        Some(l) => l.compact_order(&order).0,
    };
    // Vote tally, dense over label ids (labels are below `n_labels`), plus the
    // labels touched for the current node. Counting into an array and resetting
    // only the touched slots replaces a hash map probe per neighbour; the winner
    // depends only on the counts, never on the order labels were seen.
    let mut counts = vec![B::Count::default(); start.n_labels];
    let mut touched: Vec<u32> = Vec::new();

    let (mut sweeps, mut converged) = (0u32, false);
    for _ in 0..max_iter {
        sweeps += 1;
        let mut changed = false;
        for &u in &order {
            if !leads.spent(u) {
                continue;
            }
            // Tally each neighbour's label.
            edges.each(node(u), |v, c| {
                let lab = label[at(v) as usize];
                let count = &mut counts[lab as usize];
                if *count == B::Count::default() {
                    touched.push(lab);
                }
                *count += c;
            });
            if touched.is_empty() {
                leads.set(u, 1);
                continue; // isolated node keeps its own label
            }
            // Plurality label; ties resolved toward the smallest label id so the
            // choice does not depend on the order labels were tallied.
            let cur = label[u as usize];
            let mut best_label = cur;
            let mut best_count = B::Count::default();
            let mut second = B::Count::default();
            for &lab in &touched {
                let c = std::mem::take(&mut counts[lab as usize]);
                let better = beats((lab, c), (best_label, best_count), cur, start.keep);
                // The one of the two that is not the best so far.
                let other = if better { best_count } else { c };
                if B::LEADS && other > second {
                    second = other;
                }
                if better {
                    best_count = c;
                    best_label = lab;
                }
            }
            touched.clear();
            leads.set(u, B::lead(best_count, second));
            if best_label != cur {
                label[u as usize] = best_label;
                changed = true;
                edges.each(node(u), |v, _| {
                    let v = at(v);
                    let held = label[v as usize];
                    // Most hold the new label already, late in a run: their
                    // leads are not read.
                    if held != best_label && !start.is_fixed(v) {
                        leads.charge_alone(v, cost(held, cur, best_label));
                    }
                });
            }
        }
        if !changed {
            converged = true;
            break;
        }
    }
    Labels {
        labels: label,
        sweeps,
        converged,
    }
}

/// How many runs [`label_propagation_parallel`] cuts the visit order into. A
/// constant, never the thread count, so the labels are the same on any number
/// of threads. Louvain's parallel local moving uses the same number (#387).
const RUNS: usize = 64;

/// A run whose listed active nodes are at least one in this many of its nodes
/// finds them by scanning the run; a sparser one sorts its list instead.
const DENSE_RUN: usize = 16;

/// Nodes per piece of a run's vote in [`label_propagation_parallel`]: each
/// piece locks a worker's scratch once and keeps its changes and the nodes they
/// wake.
const VOTE_CHUNK: usize = 256;

/// What a piece of a run's vote keeps.
#[derive(Default)]
struct Voted {
    /// Its nodes whose label changes, with their new label.
    movers: Vec<(u32, u32)>,
    /// The neighbours of those in the same run, one entry an edge.
    beside: Vec<u32>,
    /// The places of the nodes its changes woke.
    woken: Vec<u32>,
}

/// Label propagation in parallel sub-rounds (#453), compact over `linked` when
/// given.
///
/// The seeded visit order of the serial run is cut into [`RUNS`] runs of equal
/// length. A sweep takes the runs in turn. In each, every active node of the
/// run takes the plurality label of its neighbours, in parallel, against the
/// labels as they were when the run started (the serial tie rule: the smallest
/// label among the most frequent); then the new labels are written in run
/// order, and the nodes whose vote they may change are marked active.
///
/// **Oscillation.** Nodes of one run vote on labels that may change under
/// them. Two neighbours of one run would trade labels: each takes the other's,
/// for ever (the two-colouring of fully synchronous label propagation on
/// bipartite structure). So a node does not read the label of a neighbour of
/// its own run when that label is above its own: of two such neighbours, only
/// the one with the higher label moves, to the lower, as in Louvain's guard
/// for single nodes. A neighbour in another run votes as in the serial run,
/// since its label does not change while this run votes. The run stops like
/// the serial one: after a sweep that changes no label, or after `max_iter`
/// sweeps. Measured on R-MAT (32M edges): without the guard, 14 nodes still
/// traded labels in the 20th sweep; with it, the fifth sweep changed nothing,
/// as in the serial run.
///
/// **Skipping.** A node votes again only when its vote may have changed: when
/// its neighbours' changes since its last vote have used up its winner's lead
/// over the next label ([`cost`]), or when its own label rose (the guard then
/// reads more of its run; when it falls, the guard only drops votes for other
/// labels). A neighbour in another run is charged as the change is made: its
/// label is frozen while this run votes. One of this run may change its own
/// label with it, so it is charged the most a change can cost, once the run
/// has voted. Every other node would vote for the label it holds, so the
/// labels are those of every node voting in every sweep; late sweeps, which
/// change few labels, read few adjacencies.
///
/// Deterministic on any thread count: the runs depend only on the node count,
/// the seed and [`RUNS`]; a vote reads only labels frozen at the start of its
/// run, and a vote's winner does not depend on the order it was counted in.
/// Each worker counts a node's votes in a small table sized to the node's
/// degree ([`Votes`]), not in an array over every label.
///
/// With `linked`, the runs are cut from the full order, isolated nodes
/// included, and each holds the linked nodes that fall in it; an isolated node
/// never votes and is never voted for, so the compact run makes the full run's
/// changes. On a graph of at most [`RUNS`] nodes every run holds one node, and
/// the labels are the serial run's.
fn label_propagation_parallel(
    topo: &Topology,
    inc: &Adjacency,
    mask: Option<&EdgeMask>,
    max_iter: u32,
    seed: Option<u64>,
    linked: Option<&Linked>,
) -> Labels {
    let start = Start::own(linked.map_or(topo.n_nodes(), Linked::len));
    let edges = OneEach::new(topo, inc, mask);
    sweeps(&edges, topo.n_nodes(), start, max_iter, seed, linked, true)
}

/// The parallel sweeps of [`label_propagation_parallel`], from `start`, over
/// the `n` nodes whose votes `edges` gives.
fn sweeps_parallel<B: Ballots>(
    edges: &B,
    n: usize,
    mut start: Start,
    max_iter: u32,
    seed: Option<u64>,
    linked: Option<&Linked>,
) -> Labels {
    let width = linked.map_or(n, Linked::len);
    let node = |u: u32| linked.map_or(u, |l| l.nodes()[u as usize]);
    let at = |v: u32| linked.map_or(v, |l| l.compact(v));

    let (order, bounds) = sub_rounds(n, seed.unwrap_or(DEFAULT_SEED), linked, RUNS);
    let place = places(&order);
    // The run of each node, for the guard: one byte a node, read per vote.
    let mut run = vec![0u8; width];
    for r in 0..RUNS {
        for &u in &order[bounds[r]..bounds[r + 1]] {
            run[u as usize] = r as u8;
        }
    }
    let leads = Leads::new(width, B::LEADS, |u| start.votes(u));
    let mut label = std::mem::take(&mut start.label);
    let start = &start;
    // The places (in `order`) of the nodes woken in each run since it last
    // ran.
    let mut listed: Vec<Vec<u32>> = vec![Vec::new(); RUNS];
    let votes: Vec<Mutex<Votes<B::Count>>> = (0..current_num_threads().max(1))
        .map(|_| Mutex::new(Votes::default()))
        .collect();

    let (mut sweeps, mut converged) = (0u32, false);
    for sweep in 0..max_iter {
        sweeps += 1;
        let mut changed = 0usize;
        for r in 0..RUNS {
            let (lo, hi) = (bounds[r], bounds[r + 1]);
            let mut list = std::mem::take(&mut listed[r]);
            if lo == hi {
                continue;
            }
            // The run's active nodes, in run order: all of the run in the
            // first sweep, or when many are listed; else the listed ones.
            let nodes: &[u32] = if sweep == 0 || list.len() * DENSE_RUN >= hi - lo {
                &order[lo..hi]
            } else {
                list.sort_unstable();
                for i in list.iter_mut() {
                    *i = order[*i as usize];
                }
                &list
            };
            // Vote, in parallel, against the labels at the start of the run,
            // in fixed chunks of the run's nodes: each chunk keeps its nodes
            // whose label changes, with their new label, and the nodes their
            // change wakes. Nothing charges a node of the run while it votes.
            let voted: Vec<Voted> = {
                let (label, run) = (label.as_slice(), run.as_slice());
                nodes
                    .par_chunks(VOTE_CHUNK)
                    .map(|chunk| {
                        let mut votes = votes[worker_index() % votes.len()]
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        let mut voted = Voted::default();
                        for &u in chunk {
                            if !leads.spent(u) {
                                continue;
                            }
                            let cur = label[u as usize];
                            let x = node(u);
                            votes.begin(edges.degree(x), start.n_labels);
                            edges.each(x, |v, c| {
                                let v = at(v);
                                let lv = label[v as usize];
                                // The guard: a higher label of a node of this
                                // run is not read, unless it cannot change.
                                if lv <= cur
                                    || usize::from(run[v as usize]) != r
                                    || start.is_fixed(v)
                                {
                                    votes.add(lv, c);
                                }
                            });
                            let (best, most, second) = votes
                                .take_best(cur, start.keep)
                                .unwrap_or((cur, B::Count::default(), B::Count::default()));
                            // The node's own vote changes only if its label
                            // rose: the guard then reads more of its run.
                            if best > cur {
                                leads.set(u, 0);
                                voted.woken.push(place[u as usize]);
                            } else {
                                leads.set(u, B::lead(most, second));
                            }
                            if best == cur {
                                continue;
                            }
                            voted.movers.push((u, best));
                            edges.each(x, |v, _| {
                                let v = at(v);
                                if usize::from(run[v as usize]) == r {
                                    voted.beside.push(v);
                                    return;
                                }
                                // Its label is read only if it has some
                                // lead to lose.
                                if !leads.spent(v)
                                    && !start.is_fixed(v)
                                    && leads.charge(v, cost(label[v as usize], cur, best))
                                {
                                    voted.woken.push(place[v as usize]);
                                }
                            });
                        }
                        voted
                    })
                    .collect()
            };
            drop(list);

            // Write the new labels.
            for v in &voted {
                for &(u, l) in &v.movers {
                    label[u as usize] = l;
                }
                changed += v.movers.len();
            }

            // Charge the neighbours in the run, in parallel, now that all of
            // it has voted. Each node woken is listed once, in its own run.
            let (leads, place) = (&leads, &place);
            let marked: Vec<Vec<u32>> = voted
                .into_par_iter()
                .map(|v| {
                    let mut woken = v.woken;
                    for u in v.beside {
                        if !start.is_fixed(u) && leads.charge(u, 2) {
                            woken.push(place[u as usize]);
                        }
                    }
                    woken
                })
                .collect();
            for i in marked.into_iter().flatten() {
                listed[run_of(&bounds, i as usize)].push(i);
            }
        }
        if changed == 0 {
            converged = true;
            break;
        }
    }
    Labels {
        labels: label,
        sweeps,
        converged,
    }
}

/// Apply `f` to the neighbour across each edge of node `u` in `adj` that
/// `mask` keeps. Without a mask the edge ids are not read.
#[inline(always)]
fn each_kept(adj: &Adjacency, u: u32, mask: Option<&EdgeMask>, mut f: impl FnMut(u32)) {
    match mask {
        None => adj.for_each_neighbor(u, f),
        Some(m) => {
            adj.for_each_neighbor_row(u, |v, e| {
                if m.keep(e) {
                    f(v);
                }
            });
        }
    }
}

const EMPTY: u32 = u32::MAX;

/// A worker's scratch for one node's vote in [`label_propagation_parallel`]:
/// the count of each neighbouring label. An open-addressing table sized to
/// the node's degree (twice it, to a power of two), or, for a hub whose table
/// would be as large as the graph, a dense array over labels. Only the slots
/// a node touched are reset after it, so a worker holds the table of the
/// largest degree it has met, not 8 bytes for every node of the graph.
#[derive(Default)]
struct Votes<C> {
    /// The label in each slot (`EMPTY` when free).
    keys: Vec<u32>,
    counts: Vec<C>,
    /// The slots used, in the order met.
    touched: Vec<u32>,
    /// `64 - log2(capacity)` of the table; 0 when dense.
    shift: u32,
}

impl<C: Copy + Default + PartialOrd + AddAssign> Votes<C> {
    /// Ready the table for a node of `degree` neighbours among `n` labels.
    fn begin(&mut self, degree: usize, n: usize) {
        let cap = (2 * degree).next_power_of_two().max(16);
        let (len, shift) = if cap >= n {
            (n, 0)
        } else {
            (cap, 64 - cap.trailing_zeros())
        };
        if self.keys.len() < len {
            self.keys.resize(len, EMPTY);
            self.counts.resize(len, C::default());
        }
        self.shift = shift;
    }

    /// Count a vote of `c` for label `l`.
    #[inline]
    fn add(&mut self, l: u32, c: C) {
        let slot = if self.shift == 0 {
            l as usize
        } else {
            let mask = (1usize << (64 - self.shift)) - 1;
            let mut i = (u64::from(l).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> self.shift) as usize;
            while self.keys[i] != EMPTY && self.keys[i] != l {
                i = (i + 1) & mask;
            }
            i
        };
        if self.keys[slot] == EMPTY {
            self.keys[slot] = l;
            self.counts[slot] = c;
            self.touched.push(slot as u32);
        } else {
            self.counts[slot] += c;
        }
    }

    /// The label of most votes for a node that holds `cur`, by the serial
    /// rule ([`beats`]: the smallest of those tied, or with `keep` first
    /// `cur`), which does not depend on the order the votes were counted in;
    /// with its votes and the most any other label has; or `None` without
    /// votes; and free the slots.
    fn take_best(&mut self, cur: u32, keep: bool) -> Option<(u32, C, C)> {
        let mut best: Option<(u32, C)> = None;
        let mut second = C::default();
        for &slot in &self.touched {
            let (l, c) = (self.keys[slot as usize], self.counts[slot as usize]);
            self.keys[slot as usize] = EMPTY;
            if best.is_none_or(|best| beats((l, c), best, cur, keep)) {
                second = best.map_or(second, |(_, c)| c);
                best = Some((l, c));
            } else if c > second {
                second = c;
            }
        }
        self.touched.clear();
        best.map(|(l, c)| (l, c, second))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two 4-cliques {0,1,2,3} and {4,5,6,7} joined by a single bridge 3-4.
    fn two_cliques() -> Topology {
        let mut src = Vec::new();
        let mut dst = Vec::new();
        for &(a, b) in &[
            (0, 1),
            (0, 2),
            (0, 3),
            (1, 2),
            (1, 3),
            (2, 3),
            (4, 5),
            (4, 6),
            (4, 7),
            (5, 6),
            (5, 7),
            (6, 7),
            (3, 4), // bridge
        ] {
            src.push(a);
            dst.push(b);
        }
        Topology::build(8, src, dst)
    }

    /// A run reads the in-adjacency for itself and keeps none on the
    /// topology, so a stored index does not grow by one (URSA-158); its
    /// labels are those of a run over a topology that keeps one.
    #[test]
    fn a_run_keeps_no_transpose() {
        use crate::algo::linked::testing::{sparse, CASES};
        for &(seed, n, m) in CASES {
            let (fresh, mask) = sparse(seed, n, m);
            let (kept, _) = sparse(seed, n, m);
            kept.incoming();
            for mask in [None, Some(&mask)] {
                for parallel in [false, true] {
                    assert_eq!(
                        label_propagation(&fresh, mask, 30, Some(3), parallel),
                        label_propagation(&kept, mask, 30, Some(3), parallel),
                        "graph {seed}, masked {}, parallel {parallel}",
                        mask.is_some()
                    );
                    assert!(fresh.incoming_if_built().is_none());
                }
            }
        }
    }

    #[test]
    fn recovers_two_communities() {
        let t = two_cliques();
        let run = label_propagation(&t, None, 20, Some(7), false);
        assert!(run.converged && run.sweeps < 20, "{run:?}");
        let lab = run.labels;
        // Each clique collapses to one label; the two labels differ.
        assert!(lab[0] == lab[1] && lab[1] == lab[2] && lab[2] == lab[3]);
        assert!(lab[4] == lab[5] && lab[5] == lab[6] && lab[6] == lab[7]);
        assert_ne!(lab[0], lab[4]);
    }

    #[test]
    fn deterministic_given_a_seed() {
        let t = two_cliques();
        assert_eq!(
            label_propagation(&t, None, 20, Some(3), false),
            label_propagation(&t, None, 20, Some(3), false)
        );
    }

    /// The compact run (#326) gives the full run's labels.
    #[test]
    fn compact_runs_give_the_full_labels() {
        use crate::algo::linked::testing::{sparse, CASES};
        for &(seed, n, m) in CASES {
            let (t, mask) = sparse(seed, n, m);
            for mask in [None, Some(&mask)] {
                let linked = Linked::of(&t, mask);
                for s in [None, Some(5)] {
                    for iters in [1, 3, 30] {
                        assert_eq!(
                            label_propagation_over(&t, t.incoming(), mask, iters, s, Some(&linked)),
                            label_propagation_over(&t, t.incoming(), mask, iters, s, None),
                            "graph {seed}, masked {}, seed {s:?}, {iters} iterations",
                            mask.is_some()
                        );
                        assert_eq!(
                            label_propagation_parallel(
                                &t,
                                t.incoming(),
                                mask,
                                iters,
                                s,
                                Some(&linked)
                            ),
                            label_propagation_parallel(&t, t.incoming(), mask, iters, s, None),
                            "parallel: graph {seed}, masked {}, seed {s:?}, {iters} iterations",
                            mask.is_some()
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn empty_graph_is_empty() {
        let t = Topology::build(0, vec![], vec![]);
        let run = label_propagation(&t, None, 20, None, false);
        assert!(run.labels.is_empty() && run.converged);
    }

    /// Label propagation as written down, with no skipping: every node votes
    /// in every sweep. Serially, each vote reads the labels as they are; with
    /// `runs`, in the parallel frame: the votes of a run read the labels at
    /// its start, with the guard, and are written after.
    fn every_node_votes(
        t: &Topology,
        mask: Option<&EdgeMask>,
        max_iter: u32,
        seed: u64,
        runs: Option<usize>,
    ) -> Labels {
        let n = t.n_nodes();
        let (order, bounds) = sub_rounds(n, seed, None, runs.unwrap_or(1));
        let mut run = vec![0usize; n];
        for r in 0..bounds.len() - 1 {
            for &u in &order[bounds[r]..bounds[r + 1]] {
                run[u as usize] = r;
            }
        }
        let vote = |label: &[u32], u: u32| {
            let mut counts = std::collections::BTreeMap::new();
            let cur = label[u as usize];
            let mut add = |v: u32| {
                let guarded = runs.is_some() && run[v as usize] == run[u as usize];
                if !guarded || label[v as usize] <= cur {
                    *counts.entry(label[v as usize]).or_insert(0u32) += 1;
                }
            };
            each_kept(t.out(), u, mask, &mut add);
            each_kept(t.incoming(), u, mask, &mut add);
            // The most votes, the smallest label of those tied.
            counts
                .into_iter()
                .max_by_key(|&(l, c)| (c, std::cmp::Reverse(l)))
                .map_or(cur, |(l, _)| l)
        };
        let mut label: Vec<u32> = (0..n as u32).collect();
        let (mut sweeps, mut converged) = (0, false);
        for _ in 0..max_iter {
            sweeps += 1;
            let mut changed = false;
            for r in 0..bounds.len() - 1 {
                let nodes = &order[bounds[r]..bounds[r + 1]];
                let new: Vec<u32> = if runs.is_some() {
                    nodes.iter().map(|&u| vote(&label, u)).collect()
                } else {
                    // Serial: one run, each vote written at once.
                    for &u in nodes {
                        let l = vote(&label, u);
                        changed |= l != label[u as usize];
                        label[u as usize] = l;
                    }
                    continue;
                };
                for (&u, l) in nodes.iter().zip(new) {
                    changed |= l != label[u as usize];
                    label[u as usize] = l;
                }
            }
            if !changed {
                converged = true;
                break;
            }
        }
        Labels {
            labels: label,
            sweeps,
            converged,
        }
    }

    /// Skipping the nodes none of whose neighbours changed (#453), serial and
    /// parallel, gives the labels of voting every node in every sweep.
    #[test]
    fn skipping_settled_nodes_changes_no_label() {
        use crate::algo::linked::testing::{sparse, CASES};
        for &(seed, n, m) in CASES {
            let (t, mask) = sparse(seed, n, m);
            t.incoming();
            for mask in [None, Some(&mask)] {
                for s in [1u64, 5] {
                    for iters in [1, 3, 30] {
                        assert_eq!(
                            label_propagation_over(&t, t.incoming(), mask, iters, Some(s), None),
                            every_node_votes(&t, mask, iters, s, None),
                            "serial: graph {seed}, masked {}, seed {s}, {iters} iterations",
                            mask.is_some()
                        );
                        assert_eq!(
                            label_propagation_parallel(
                                &t,
                                t.incoming(),
                                mask,
                                iters,
                                Some(s),
                                None
                            ),
                            every_node_votes(&t, mask, iters, s, Some(RUNS)),
                            "parallel: graph {seed}, masked {}, seed {s}, {iters} iterations",
                            mask.is_some()
                        );
                    }
                }
            }
        }
    }

    /// Noisy communities with a fringe of paths, whose labels move along for
    /// many sweeps, and hubs that much of both follows: hubs keep a lead while
    /// their neighbours change, and lose it now and then. With parallel edges
    /// and self-loops, and a mask.
    fn hubs(seed: u64) -> (Topology, EdgeMask) {
        use rand::{Rng, SeedableRng};
        let mut rng = rand_chacha::ChaCha8Rng::seed_from_u64(seed);
        let (hubs, core, fringe) = (6u32, 600u32, 300u32);
        let mut edges: Vec<(u32, u32)> = Vec::new();
        for _ in 0..1500 {
            let u = rng.gen_range(0..core);
            let v = match rng.gen_bool(0.7) {
                true => u / 30 * 30 + rng.gen_range(0..30),
                false => rng.gen_range(0..core),
            };
            edges.push((u, v));
        }
        edges.extend((core..core + fringe - 1).map(|u| (u, u + 1)));
        for h in 0..hubs {
            let share = 0.1 * f64::from(h + 1);
            let follows = (0..core + fringe).filter(|_| rng.gen_bool(share));
            edges.extend(follows.map(|u| (u, core + fringe + h)));
        }
        // Numbered at random, so that ties fall either way.
        let n = core + fringe + hubs;
        let name = shuffled_order(n as usize, seed);
        let (src, dst) = edges
            .iter()
            .map(|&(u, v)| (name[u as usize], name[v as usize]))
            .unzip();
        let keep: Vec<bool> = edges.iter().map(|_| rng.gen_bool(0.8)).collect();
        (
            Topology::build(n as usize, src, dst),
            EdgeMask::from_bools(&keep),
        )
    }

    /// A node whose winner keeps a lead over what its neighbours' changes can
    /// take is not voted, with the labels, sweeps and end of voting every node
    /// in every sweep (URSA-234).
    #[test]
    fn skipping_nodes_with_a_lead_changes_no_label() {
        for seed in 0..24 {
            let (t, mask) = hubs(seed);
            for mask in [None, Some(&mask)] {
                for iters in [2, 5, 100] {
                    for (parallel, runs) in [(false, None), (true, Some(RUNS))] {
                        assert_eq!(
                            label_propagation(&t, mask, iters, Some(seed), parallel),
                            every_node_votes(&t, mask, iters, seed, runs),
                            "graph {seed}, masked {}, {iters} iterations, parallel {parallel}",
                            mask.is_some()
                        );
                    }
                }
            }
        }
    }

    /// The same from known labels, against unit weights, which count no lead:
    /// there a node votes after any change.
    #[test]
    fn known_labels_with_a_lead_are_those_of_unit_weights() {
        for seed in 0..24 {
            let (t, mask) = hubs(seed);
            let ones = vec![1.0; t.n_edges()];
            let known: Vec<Option<u32>> = (0..t.n_nodes() as u32)
                .map(|u| (u % 7 == 0).then_some(u % 5))
                .collect();
            for mask in [None, Some(&mask)] {
                for (fixed, parallel) in
                    [(false, false), (false, true), (true, false), (true, true)]
                {
                    let run = |weights| {
                        let s = Some(seed);
                        label_propagation_from(&t, weights, mask, &known, fixed, 100, s, parallel)
                    };
                    assert_eq!(
                        run(None),
                        run(Some(&ones)),
                        "graph {seed}, masked {}, fixed {fixed}, parallel {parallel}",
                        mask.is_some()
                    );
                }
            }
        }
    }

    /// Every way to run: unweighted or weighted, masked or not, serial or in
    /// parallel, over graphs with and without isolated nodes.
    fn each_case(mut f: impl FnMut(&Topology, Option<&[f64]>, Option<&EdgeMask>, bool)) {
        use crate::algo::linked::testing::{sparse, CASES};
        for &(seed, n, m) in CASES {
            let (t, mask) = sparse(seed, n, m);
            let w: Vec<f64> = (0..t.n_edges()).map(|e| (e * 7 % 5) as f64).collect();
            for weights in [None, Some(w.as_slice())] {
                for mask in [None, Some(&mask)] {
                    for parallel in [false, true] {
                        f(&t, weights, mask, parallel);
                    }
                }
            }
        }
    }

    #[test]
    fn unit_weights_change_no_label() {
        each_case(|t, weights, mask, parallel| {
            if weights.is_some() {
                return;
            }
            for w in [1.0, 2.5] {
                let w = vec![w; t.n_edges()];
                assert_eq!(
                    label_propagation_weighted(t, &w, mask, 30, Some(5), parallel),
                    label_propagation(t, mask, 30, Some(5), parallel)
                );
            }
        });
    }

    /// An edge of weight 0 casts no vote: the run is the one without it.
    #[test]
    fn a_weight_of_zero_is_no_edge() {
        each_case(|t, weights, mask, parallel| {
            let (Some(w), None) = (weights, mask) else {
                return;
            };
            let kept = EdgeMask::from_bools(&w.iter().map(|&w| w > 0.0).collect::<Vec<_>>());
            assert_eq!(
                label_propagation_weighted(t, w, None, 30, Some(5), parallel).labels,
                label_propagation_weighted(t, w, Some(&kept), 30, Some(5), parallel).labels
            );
        });
    }

    /// What the result of a run from known labels must be, whatever the
    /// order: fixed labels stay, a node has a label exactly when a path joins
    /// it to a known one, every label is a given one, and once converged (in
    /// the serial run) no node that may change has a neighbouring label with
    /// more votes than its own.
    #[test]
    fn known_labels_spread_as_far_as_they_reach() {
        each_case(|t, weights, mask, parallel| {
            let n = t.n_nodes();
            for every in [1, 7, 50, n + 1] {
                let known: Vec<Option<u32>> = (0..n)
                    .map(|v| (v % every == every / 2).then_some((v * 13 % 5) as u32 * 1_000_000))
                    .collect();
                for fixed in [true, false] {
                    let from = |known: &[Option<u32>]| {
                        label_propagation_from(
                            t,
                            weights,
                            mask,
                            known,
                            fixed,
                            50,
                            Some(3),
                            parallel,
                        )
                    };
                    let run = from(&known);
                    let kept = |e: usize| {
                        mask.is_none_or(|m| m.keep(e as u32)) && weights.is_none_or(|w| w[e] > 0.0)
                    };
                    let keep: Vec<bool> = (0..t.n_edges()).map(kept).collect();
                    let keep = EdgeMask::from_bools(&keep);
                    let component = crate::algo::connected_components_weak(t, Some(&keep));
                    let mut reached = std::collections::HashSet::new();
                    for (v, l) in known.iter().enumerate() {
                        if l.is_some() {
                            reached.insert(component[v]);
                        }
                    }
                    for v in 0..n {
                        let l = run.labels[v];
                        assert_eq!(l != NO_LABEL, reached.contains(&component[v]));
                        assert!(l == NO_LABEL || known.contains(&Some(l)));
                        if fixed && known[v].is_some() {
                            assert_eq!(Some(l), known[v]);
                        }
                    }
                    if parallel || !run.converged {
                        continue;
                    }
                    let inc = t.incoming();
                    for u in (0..n as u32).filter(|&u| !fixed || known[u as usize].is_none()) {
                        let mut votes = std::collections::HashMap::<u32, f64>::new();
                        let mut add =
                            |v: u32, w: f64| *votes.entry(run.labels[v as usize]).or_default() += w;
                        match weights {
                            None => OneEach::new(t, inc, mask).each(u, |v, _| add(v, 1.0)),
                            Some(w) => Weighted::new(t, inc, mask, w).each(u, &mut add),
                        }
                        let own = votes.get(&run.labels[u as usize]).copied();
                        let most = votes.values().copied().reduce(f64::max);
                        assert_eq!(own, most, "node {u}");
                    }
                }
            }
        });
    }

    /// Two cliques with a known node in each: the bridge's end has as many
    /// votes for the other side's label when a sweep first meets it, and a
    /// run that swept from the start could give it, and its clique, away.
    #[test]
    fn a_label_fills_its_own_clique() {
        let t = two_cliques();
        let mut known = vec![None; 8];
        known[0] = Some(40);
        known[7] = Some(9);
        for fixed in [true, false] {
            for parallel in [false, true] {
                for seed in 0..50 {
                    let run = label_propagation_from(
                        &t,
                        None,
                        None,
                        &known,
                        fixed,
                        20,
                        Some(seed),
                        parallel,
                    );
                    assert!(run.converged);
                    assert_eq!(run.labels, [40, 40, 40, 40, 9, 9, 9, 9], "seed {seed}");
                }
            }
        }
    }
}
