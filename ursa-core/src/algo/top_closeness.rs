//! The `k` nodes of highest closeness (or harmonic) centrality and their exact
//! scores, without scoring every node (URSA-218).
//!
//! After Borassi, Crescenzi and Marino, "Fast and simple computation of top-k
//! closeness centralities" (2015), and Bergamini, Borassi, Crescenzi, Marino
//! and Meyerhenke, "Computing top-k closeness centrality faster in unweighted
//! graphs" (2019): a node's search stops as soon as an upper bound on its score
//! falls below the `k`-th best score found so far. Unlike theirs, 64 searches
//! share a pass, a bit of a word each, as in [`super::closeness`]; a search
//! that stops leaves the pass.
//!
//! # The bound
//!
//! Take a search that has found `r0` nodes at distances summing to `s0`, all
//! those at distance below `d`. Let `r` be how many nodes it finds in the end,
//! `lo <= r <= hi`, and let at most `g` of them be at distance `d`: a node there
//! is a neighbour of one at `d - 1`, so the sum of the degrees at `d - 1` will
//! do. Ignoring direction, one edge of each node at `d - 1` leads back to
//! `d - 2` and is not counted. The other `r - r0 - g`, if there are so many, are
//! at `d + 1` or farther. So the sum of the distances is at least
//!
//! ```text
//! L(r) = s0 + d * min(r - r0, g) + (d + 1) * max(r - r0 - g, 0)
//! ```
//!
//! It is tighter to bound the nodes at the next few distances too. The nodes
//! `i` steps on from distance `d - 1` are at most as many as the walks of `i`
//! edges that begin there, and those are counted once for every node, in a pass
//! over the edges for each `i` ([`Walks`]). So `L` has a term for each of the
//! next distances, as many as it takes until most nodes have a walk for every
//! node they reach: any fewer, and all the nodes past the last are taken to be
//! just one step on, which past that mean distance rules out nobody (URSA-229).
//!
//! Where neighbourhoods overlap, walks count the same node many times, the hubs
//! most of all. So take any set `A` of nodes: up to a distance there are at most
//! `|A|` nodes in it, and outside it at most as many as the walks that end
//! outside it. `A` is best made of the nodes that more than one walk leads to,
//! which is counted for some of the nodes still in question
//! ([`Walks::set_apart`]). On a graph with hubs this rules out nearly all of
//! those that the walks alone leave, without a search.
//!
//! The score is `r / S` or, scaled, `r² / ((n - 1) S)`, `S >= L(r)` being the
//! sum. Ignoring direction `r` is known, the size of the component less one,
//! and the bound is the score with `L(r)` in place of `S`. Otherwise it is the
//! largest over `lo <= r <= hi`, and that is at `lo`, at `hi` or at a place
//! where `L` bends. Between those `L(r) = a + b r` with `b > 0` and `L > 0`, and
//!
//! - `(r / L)' = a / L²` has one sign;
//! - `(r² / L)' = r (2a + b r) / L²` is negative up to `r = -2a / b` and
//!   positive after it, if it changes sign at all. So the scaled score, which
//!   can fall as more is reached (many near nodes, then a few far ones), has no
//!   maximum inside the interval.
//!
//! Harmonic centrality only grows with `r`: its bound is at `hi`, the nodes not
//! found taken at `d`, then `d + 1`.
//!
//! With weights the search is Dijkstra's: once it settles a node at distance
//! `d`, every node still to come is at `d` or farther, and
//! `L(r) = s0 + d (r - r0)`.
//!
//! # Rounding
//!
//! Scores are floats and are compared as the exact function's are, so a bound
//! must be at least the *rounded* score. The integers here are below 2^53, so
//! `r / S` is one correctly rounded division, which keeps order: no margin is
//! needed. Scaled, there are two divisions and a product; for one `r` each of
//! them keeps order, so again none is needed where `r` is known. Where it is
//! not, the bound at one `r` stands for the score at another and three roundings
//! can go either way, so it is raised by a few units in the last place. The sums
//! of floats, harmonic and weighted, get a margin that grows with the number of
//! terms ([`Bound::margin`]).
//!
//! # Ties, and the same result on any number of threads
//!
//! Nodes are ranked by score, then by the graph's node order, a strict order. A
//! search is abandoned only when its node is certain to come after `k` nodes
//! already scored: its bound is below the `k`-th best score, or equal to it
//! and the node is later in order than the `k`-th. The `k`-th best only
//! improves, so that stays true, and no node of the answer is ever abandoned,
//! whichever order the searches run in. That order decides only how much work
//! is done.
//!
//! # Cost
//!
//! `O(n + m)` for each length of walk and each set, up to a fixed number, then
//! the searches. At worst, where every node's score is about the same until the
//! last level, that is no better than scoring every node.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::Mutex;

use super::bfs::{TentativeDistances, TotalF64};
use super::closeness::{
    copy_pays, count_bits, for_each_reached, pass_edges, CompactAdjacency, Fold, PassGraph,
    ScratchPool, Whole, BATCH,
};
use super::components::connected_components_weak;
use super::hierarchy::Condensation;
use super::linked::Linked;
use super::slot_weights::SlotWeighted;
use crate::parallel::*;
use crate::topology::{Adjacency, Direction, EdgeMask, Topology};

/// The nodes of highest centrality, best first.
#[derive(Debug, Clone, PartialEq)]
pub struct TopNodes {
    pub node: Vec<u32>,
    /// The score of each, the bits the exact function gives it.
    pub score: Vec<f64>,
    /// What the search did. It depends on how the threads were scheduled.
    pub work: TopWork,
}

/// How much of the work was avoided. Only the nodes that reach another are
/// counted, as only they need a search.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TopWork {
    /// The nodes that reach another.
    pub nodes: u64,
    /// Those for which a search began: the others' first bound ruled them out.
    pub searched: u64,
    /// The searches that ran to the end.
    pub completed: u64,
    /// The neighbours the searches would have read one at a time.
    pub search_edges: u64,
    /// The neighbours read: fewer, as the searches of a pass share them, and a
    /// level that would read many is searched for from the nodes not yet found.
    pub edges_read: u64,
}

/// The `k` nodes of highest closeness, as [`super::closeness_directed`] (or,
/// with `weights`, [`super::closeness_weighted_directed`]) scores them to the
/// bit: its largest values, equal ones in the graph's node order. Fewer if the
/// graph has fewer nodes. A node that reaches nothing scores 0 and comes last.
pub fn closeness_top_k(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    k: usize,
    dir: Direction,
    wf_improved: bool,
) -> TopNodes {
    let fold = Fold::closeness(topo, wf_improved);
    top_k(topo, weights, mask, k, dir, fold, None)
}

/// The `k` nodes of highest harmonic centrality, as [`super::harmonic`] (or,
/// with `weights`, [`super::harmonic_weighted`]) scores them to the bit; the
/// rest as [`closeness_top_k`].
pub fn harmonic_top_k(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    k: usize,
    dir: Direction,
) -> TopNodes {
    top_k(topo, weights, mask, k, dir, Fold::Harmonic, None)
}

/// `compact` as in `closeness_unweighted`: scratch per linked node (`None`:
/// when that saves memory). The results are the same either way.
fn top_k(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    k: usize,
    dir: Direction,
    fold: Fold,
    compact: Option<bool>,
) -> TopNodes {
    if let Some(m) = mask {
        // Many searches: test the mask once per edge.
        let kept = topo.kept_edges(m);
        let weights = weights.map(|w| kept.gather(w));
        return top_k(
            &kept.topology,
            weights.as_deref(),
            None,
            k,
            dir,
            fold,
            compact,
        );
    }
    let k = k.min(topo.n_nodes());
    if dir != Direction::Out {
        // Built here, not inside a worker.
        topo.incoming();
    }
    let reach = Reach::of(topo, dir);
    let bound = Bound { fold, dir };
    let best = Best::new(k);
    let work = Work::default();
    if k > 0 {
        if let Some(weights) = weights {
            assert_eq!(weights.len(), topo.n_edges(), "a weight per edge");
            weighted(topo, weights, &reach, bound, &best, &work);
        } else {
            let given = Given {
                reach: &reach,
                bound,
                best: &best,
                work: &work,
            };
            let linked = Linked::of(topo, None);
            let edges = pass_edges(topo, None, dir);
            if compact.unwrap_or_else(|| copy_pays(&linked, edges)) {
                let graph = CompactAdjacency::of(topo, None, dir, &linked, edges);
                let reversed = |_| (dir == Direction::Both).then_some(Reversed::Compact(&graph));
                unweighted(
                    topo,
                    &graph,
                    |s| linked.nodes()[s as usize],
                    reversed,
                    given,
                );
            } else {
                let graph = Whole {
                    topo,
                    mask: None,
                    dir,
                };
                let reversed = |at_any_cost: bool| {
                    let ways = match dir {
                        Direction::In => vec![Cow::Borrowed(topo.out())],
                        Direction::Both => {
                            vec![Cow::Borrowed(topo.out()), Cow::Borrowed(topo.incoming())]
                        }
                        Direction::Out if at_any_cost || topo.incoming_is_cheap() => {
                            // For this call only, and without the edge rows.
                            vec![topo.in_neighbors_for_call()]
                        }
                        Direction::Out => return None,
                    };
                    Some(Reversed::Whole(ways))
                };
                unweighted(topo, &graph, |s| s, reversed, given);
            }
        }
    }
    // The nodes that reach nothing score 0. Only zero-weight searches score 0
    // too, and those come before or after them by node order.
    let mut found = best.into_nodes();
    let nothing = (0..topo.n_nodes() as u32)
        .filter(|&o| reach.most[topo.node_of_original(o) as usize] == 0)
        .take(k);
    found.extend(nothing.map(|o| (0.0, o)));
    found.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    found.truncate(k);
    TopNodes {
        node: found.iter().map(|f| topo.node_of_original(f.1)).collect(),
        score: found.iter().map(|f| f.0).collect(),
        work: TopWork {
            nodes: reach.most.iter().filter(|&&r| r > 0).count() as u64,
            searched: work.searched.into_inner(),
            completed: work.completed.into_inner(),
            search_edges: work.search_edges.into_inner(),
            edges_read: work.edges_read.into_inner(),
        },
    }
}

/// [`TopWork`], as it is counted.
#[derive(Default)]
struct Work {
    searched: AtomicU64,
    completed: AtomicU64,
    search_edges: AtomicU64,
    edges_read: AtomicU64,
}

/// A score and an original id. The greater ranks first: the higher score, then
/// the lower id.
type Ranked = (TotalF64, Reverse<u32>);

/// The `k` best scored so far.
struct Best {
    k: usize,
    /// The worst of them on top.
    heap: Mutex<BinaryHeap<Reverse<Ranked>>>,
    /// The bits of the worst one's score once there are `k`, below every score
    /// before that. It only grows, so an old value is a safe one.
    last: AtomicU64,
}

impl Best {
    fn new(k: usize) -> Best {
        Best {
            k,
            heap: Mutex::new(BinaryHeap::new()),
            last: AtomicU64::new(f64::NEG_INFINITY.to_bits()),
        }
    }

    fn add(&self, score: f64, id: u32) {
        let mut heap = self.heap.lock().unwrap();
        heap.push(Reverse((TotalF64(score), Reverse(id))));
        if heap.len() > self.k {
            heap.pop();
        }
        if heap.len() == self.k {
            if let Some(Reverse((TotalF64(last), _))) = heap.peek() {
                self.last.store(last.to_bits(), Relaxed);
            }
        }
    }

    /// Whether a node whose score is at most `upper` is certain to rank after
    /// the `k` here. See the module on ties.
    #[inline]
    fn beats(&self, upper: f64, id: u32) -> bool {
        let last = f64::from_bits(self.last.load(Relaxed));
        if upper != last {
            return upper < last;
        }
        match self.heap.lock().unwrap().peek() {
            Some(&Reverse((TotalF64(last), Reverse(other)))) => {
                upper < last || (upper == last && id > other)
            }
            None => false,
        }
    }

    fn into_nodes(self) -> Vec<(f64, u32)> {
        let heap = self.heap.into_inner().unwrap();
        heap.into_iter()
            .map(|Reverse((s, id))| (s.0, id.0))
            .collect()
    }
}

/// How many other nodes each node reaches: at least and at most.
struct Reach {
    least: Vec<u32>,
    most: Vec<u32>,
}

impl Reach {
    fn of(topo: &Topology, dir: Direction) -> Reach {
        if dir == Direction::Both {
            // The rest of its component.
            let labels = connected_components_weak(topo, None);
            let mut size = vec![0u32; topo.n_nodes()];
            labels.iter().for_each(|&l| size[l as usize] += 1);
            let most: Vec<u32> = labels.iter().map(|&l| size[l as usize] - 1).collect();
            return Reach {
                least: most.clone(),
                most,
            };
        }
        Reach::directed(topo, dir)
    }

    /// From the strong components, the last in topological order first. A
    /// component reaches itself and what the components after it reach: at least
    /// the most that one of them does, at most all of theirs added up.
    ///
    /// Adding up counts a node twice when two of them reach it. On real graphs
    /// that is mostly the largest component and all that it reaches (`core`
    /// below), so that set is found by a search, and how much of it a component
    /// reaches is bounded apart from the rest.
    fn directed(topo: &Topology, dir: Direction) -> Reach {
        let n = topo.n_nodes();
        let mut components = Condensation::of(topo, None);
        if dir == Direction::In {
            components = components.reversed();
        }
        let count = components.len();
        let size = |c: usize| components.members(c).len() as u64;
        let Some(largest) = (0..count).max_by_key(|&c| size(c)) else {
            return Reach {
                least: vec![],
                most: vec![],
            };
        };
        let in_core: Vec<AtomicBool> = (0..count).map(|_| AtomicBool::new(false)).collect();
        in_core[largest].store(true, Relaxed);
        let mut found = vec![largest];
        let mut core = 0u64;
        while let Some(c) = found.pop() {
            core += size(c);
            // The components that the nodes `from` lead to, once each.
            let next = |from: &[u32]| {
                let mut next = Vec::new();
                for &u in from {
                    topo.for_each_neighbor(u, dir, None, |v| {
                        let d = components.of[v as usize] as usize;
                        if !in_core[d].load(Relaxed) && !in_core[d].swap(true, Relaxed) {
                            next.push(d);
                        }
                    });
                }
                next
            };
            let members = components.members(c);
            if members.len() < 1 << 12 {
                found.extend(next(members));
            } else {
                let next: Vec<Vec<usize>> = members.par_chunks(1 << 8).map(next).collect();
                found.extend(next.into_iter().flatten());
            }
        }
        let beyond_largest = core - size(largest);
        // Per component, itself included: at least so many nodes, at most so
        // many in the core and so many outside it.
        let mut least = vec![0u64; count];
        let mut inside = vec![0u64; count];
        let mut outside = vec![0u64; count];
        let mut met = vec![u32::MAX; count];
        for c in (0..count).rev() {
            if c == largest {
                (least[c], inside[c]) = (core, core);
                continue;
            }
            let (mut far, mut ins, mut outs) = (0u64, 0u64, 0u64);
            for &u in components.members(c) {
                topo.for_each_neighbor(u, dir, None, |v| {
                    let d = components.of[v as usize] as usize;
                    if d != c && met[d] != c as u32 {
                        met[d] = c as u32;
                        far = far.max(least[d]);
                        ins += inside[d];
                        outs += outside[d];
                    }
                });
            }
            if in_core[c].load(Relaxed) {
                // It does not reach the largest, or it would be part of it.
                inside[c] = (ins + size(c)).min(beyond_largest);
            } else {
                inside[c] = ins.min(core);
                outside[c] = (outs + size(c)).min(n as u64 - core);
            }
            least[c] = far + size(c);
        }
        let of = |bound: &dyn Fn(usize) -> u64| -> Vec<u32> {
            let mut out = vec![0u32; n];
            for c in 0..count {
                let reached = (bound(c) - 1) as u32;
                for &v in components.members(c) {
                    out[v as usize] = reached;
                }
            }
            out
        };
        Reach {
            least: of(&|c| least[c]),
            most: of(&|c| inside[c] + outside[c]),
        }
    }
}

/// The bound on a score: see the module.
#[derive(Clone, Copy)]
struct Bound {
    fold: Fold,
    dir: Direction,
}

/// How far a breadth-first search has come.
#[derive(Clone, Copy, Default)]
struct Level {
    /// The nodes found, and the sum of their distances.
    reach: i64,
    sum: i64,
    /// The sum of their inverse distances, for harmonic centrality.
    inverse: f64,
    /// Every node at a distance below this is found.
    next: i64,
}

impl Level {
    /// Nothing found but the source.
    const START: Level = Level {
        reach: 0,
        sum: 0,
        inverse: 0.0,
        next: 1,
    };
}

impl Bound {
    /// The most the score can be for a search at `at` that finds between
    /// `least` and `most` nodes in all, at most `near[i]` of them at distance
    /// `at.next + i`, and the rest beyond those. At least the rounded score,
    /// its margin included.
    fn upper(self, at: Level, near: &[i64], least: i64, most: i64) -> f64 {
        let steps = near.len();
        let least = least.max(at.reach);
        debug_assert!(least <= most);
        // Of the nodes to come if there are `r` in all, how many are at each
        // distance at the least: each as full as it can be, then the rest.
        let split = |r: i64| {
            let mut rest = r - at.reach;
            let full = near.iter().map(move |&cap| {
                let here = rest.min(cap);
                rest -= here;
                (here, rest)
            });
            // The last distance also takes what is left, one farther.
            full.enumerate().flat_map(|(i, (here, rest))| {
                let beyond = if i + 1 == steps { rest } else { 0 };
                [(at.next + i as i64, here), (at.next + steps as i64, beyond)]
            })
        };
        if matches!(self.fold, Fold::Harmonic) {
            let more: f64 = split(most).map(|(d, c)| c as f64 / d as f64).sum();
            return (at.inverse + more) * Bound::margin(most);
        }
        let score = |r: i64| {
            let more: i64 = split(r).map(|(d, c)| d * c).sum();
            self.fold.closeness_of(r as f64, (at.sum + more) as f64)
        };
        if least == most {
            return score(most);
        }
        // Where the sum's slope changes, and the two ends.
        let mut upper = score(least).max(score(most));
        let mut bend = at.reach;
        for &cap in near {
            bend = bend.saturating_add(cap);
            if bend >= most {
                break;
            }
            upper = upper.max(score(bend.max(least)));
        }
        match self.fold {
            Fold::Closeness => upper,
            _ => upper * Bound::margin(0),
        }
    }

    /// Above 1 by more than the relative error of a few operations and two sums
    /// of up to `terms` non-negative floats: one sum is off by at most
    /// `terms * 2^-53` of itself.
    fn margin(terms: i64) -> f64 {
        1.0 + (terms + 8) as f64 * f64::EPSILON
    }
}

/// A node to search from.
struct Candidate {
    upper: f64,
    /// Its original id, which ties go by.
    id: u32,
    slot: u32,
}

/// The largest bound first. No two are equal.
fn sort(candidates: &mut [Candidate]) {
    let by = |a: &Candidate, b: &Candidate| b.upper.total_cmp(&a.upper).then(a.id.cmp(&b.id));
    #[cfg(feature = "rayon")]
    candidates.par_sort_unstable_by(by);
    #[cfg(not(feature = "rayon"))]
    candidates.sort_unstable_by(by);
}

/// Runs `work(0)`, `work(1)`, ... on every thread, each number taken in order
/// by whichever is free, until one returns `false`. (A parallel iterator would
/// begin in the middle of the range, and the best candidates come first.)
fn in_turn(work: impl Fn(usize) -> bool + Sync) {
    let next = AtomicUsize::new(0);
    (0..current_num_threads()).into_par_iter().for_each(
        |_| {
            while work(next.fetch_add(1, Relaxed)) {}
        },
    );
}

/// What the unweighted searches share.
#[derive(Clone, Copy)]
struct Given<'a> {
    reach: &'a Reach,
    bound: Bound,
    best: &'a Best,
    work: &'a Work,
}

/// The longest walks counted: a table of a number per node for each length.
const MAX_STEPS: usize = if cfg!(test) { 6 } else { 16 };
/// How many nodes a set to bound the others by is drawn from.
const SAMPLE: usize = 256;
/// Tighter bounds are looked for while the searches left would read more than
/// this many times the graph's edges.
const BOUND_ABOVE: u64 = 8;
/// The most sets counted between two turns of searches.
const MAX_SETS: usize = if cfg!(test) { 3 } else { 16 };
/// The reverse of a directed graph is built when the searches left would read
/// more than this many times the graph's edges.
const REVERSE_ABOVE: u64 = 64;
/// A level that reads more neighbours than the graph has nodes over this goes
/// over all the nodes, and is pulled if that reads less.
const PUSH_SHARE: u64 = 2;
/// A pull reads a neighbour or more of each node not found, and is not
/// considered for a level that reads no more than so many for each node.
const PULL_ABOVE: u64 = if cfg!(test) { 0 } else { 2 };
/// What a pull would read is told from one node in so many.
const PULL_SAMPLE: usize = if cfg!(test) { 5 } else { 64 };

/// The breadth-first searches, [`BATCH`] at a time, in turns, each twice as
/// long as the one before. After a turn the best scores rule out more of the
/// nodes left, and those give the sets to bound them by ([`Walks::set_apart`]).
/// `reversed` gives the graph's edges the other way, if that is at hand or, when
/// told to, at any cost.
fn unweighted<'a, G: PassGraph>(
    topo: &Topology,
    graph: &G,
    node: impl Fn(u32) -> u32 + Sync,
    reversed: impl Fn(bool) -> Option<Reversed<'a>>,
    given: Given,
) {
    let Given {
        reach,
        bound,
        best,
        work,
    } = given;
    let ends = |slot: u32| {
        let v = node(slot) as usize;
        [reach.least[v], reach.most[v]].map(i64::from)
    };
    let most = |slot: u32| ends(slot)[1];
    let mut walks = Walks::of(graph, bound.dir, most);
    let first = |walks: &Walks, slot: u32| {
        let [least, most] = ends(slot);
        let near = walks.near(graph, slot, &walks.apart);
        bound.upper(Level::START, &near, least, most)
    };
    let mut left: Vec<Candidate> = (0..graph.n_slots() as u32)
        .into_par_iter()
        .filter(|&slot| most(slot) > 0)
        .map(|slot| Candidate {
            upper: first(&walks, slot),
            id: topo.original_id(node(slot)),
            slot,
        })
        .collect();
    sort(&mut left);
    let edges: u64 = walks.steps[0].par_iter().map(|&d| u64::from(d)).sum();
    let pool = ScratchPool::new();
    let pays = Pays::default();
    let mut back = reversed(false);
    // The distances a set was no use for, and the `k`-th best score then.
    let mut idle: Vec<(usize, u64)> = vec![];
    let mut turn = match cfg!(test) {
        true => 5,
        false => BATCH * current_num_threads(),
    };
    loop {
        let now = left.len().min(turn);
        in_turn(|b| {
            // Those after the first that is ruled out have no higher bound, or
            // the same one and a later place.
            let batch = left[..now].chunks(BATCH).nth(b).unwrap_or(&[]);
            let end = batch.iter().position(|c| best.beats(c.upper, c.id));
            let batch = &batch[..end.unwrap_or(batch.len())];
            if batch.is_empty() {
                return false;
            }
            let searches = batch.iter().map(|c| {
                let [least, most] = ends(c.slot);
                Search {
                    slot: c.slot,
                    id: c.id,
                    least,
                    most,
                }
            });
            let pass = Pass {
                graph,
                back: back.as_ref(),
                walks: &walks,
                searches: &searches.collect::<Vec<_>>(),
                bound,
                best,
                pays: &pays,
                work,
            };
            pool.with(|| Scratch::new(graph.n_slots()), |sc| pass.run(sc));
            true
        });
        left.drain(..now);
        let keep = |left: &mut Vec<Candidate>| {
            left.truncate(left.partition_point(|c| !best.beats(c.upper, c.id)));
        };
        keep(&mut left);
        if left.is_empty() {
            return;
        }
        turn *= 2;
        // About what the searches left will read, at most.
        let each = work.edges_read.load(Relaxed) / work.searched.load(Relaxed).max(1);
        let cost = |left: &[Candidate]| match cfg!(test) {
            true => u64::MAX,
            false => left.len() as u64 * each / edges.max(1),
        };
        // A set for the first distance that has room for every node: for as long
        // as it rules many out, and then for the one that comes after. Where
        // that distance has nearly every node, its set holds them all and tells
        // nothing, and one for the distance before may (URSA-246). What was no
        // use is not counted again until the `k`-th best score has moved.
        let last = best.last.load(Relaxed);
        idle.retain(|&(_, then)| then == last);
        let mut tried: Vec<usize> = idle.iter().map(|&(step, _)| step).collect();
        let (mut step, mut again) = (0, false);
        let all = some_of(&left).map(most).max().unwrap_or(0);
        for _ in 0..MAX_SETS {
            if cost(&left) < BOUND_ABOVE {
                break;
            }
            let first_of_step = !again;
            if first_of_step {
                let apart = if tried.len() == idle.len() {
                    &[]
                } else {
                    &walks.apart[..]
                };
                let full = walks.first_full(graph, &left, apart, most);
                let next = [full, full.saturating_sub(1)]
                    .into_iter()
                    .find(|next| (2..=walks.steps.len()).contains(next) && !tried.contains(next));
                let Some(next) = next else { break };
                step = next;
                tried.push(step);
            }
            let before = left.len();
            if walks.set_apart(graph, &left, step, all) {
                left.par_iter_mut()
                    .for_each(|c| c.upper = c.upper.min(first(&walks, c.slot)));
                sort(&mut left);
                keep(&mut left);
            }
            again = left.len() < before / 10 * 9;
            if first_of_step && !again {
                idle.push((step, last));
            }
        }
        if back.is_none() && cost(&left) > REVERSE_ABOVE {
            back = reversed(true);
        }
    }
}

/// The edges a pass reads, the other way.
enum Reversed<'a> {
    Whole(Vec<Cow<'a, Adjacency>>),
    /// Of a graph that is its own reverse.
    Compact(&'a CompactAdjacency),
}

impl Reversed<'_> {
    /// Calls `f` with the neighbours of `v` until it returns `true`.
    #[inline]
    fn any_neighbor(&self, v: u32, mut f: impl FnMut(u32) -> bool) {
        match self {
            Reversed::Whole(ways) => {
                let _ = ways.iter().any(|a| a.any_neighbor(v, &mut f));
            }
            Reversed::Compact(graph) => {
                let _ = graph.neighbors(v).iter().any(|&w| f(w));
            }
        }
    }
}

/// How many walks of one edge, of two and so on leave each node, which is at
/// least how many nodes are at those distances. No count is above the number of
/// nodes: more than that say nothing.
struct Walks {
    steps: Vec<Vec<u32>>,
    /// At most one for each distance, the nearest first ([`Apart::limit`]).
    apart: Vec<Apart>,
}

/// A set of `size` nodes, and how many walks of one edge, of two and so on lead
/// from each node to one outside it. However many lead into the set, they reach
/// no more than `size` nodes there.
struct Apart {
    size: i64,
    steps: Vec<Vec<u32>>,
}

/// For each slot, the sum of `next` over its neighbours, less `back` of the two
/// for each, cut to the number of slots.
fn one_step_more<G: PassGraph>(
    graph: &G,
    next: &[u32],
    back: impl Fn(u32, u32) -> u64 + Sync,
) -> Vec<u32> {
    let n = graph.n_slots() as u64;
    let count = |v: u32| {
        let mut sum = 0u64;
        graph.for_each_neighbor(v, |w| {
            let on = u64::from(next[w as usize]);
            // A count cut to `n` may stand for more: take nothing off.
            sum += if on < n {
                on.saturating_sub(back(v, w))
            } else {
                on
            };
        });
        sum.min(n) as u32
    };
    (0..n as u32).into_par_iter().map(count).collect()
}

/// At most so many nodes at each distance from `slot`: the walks `steps` counts,
/// and one step more, that many from each neighbour.
fn walks_from<G: PassGraph>(graph: &G, steps: &[Vec<u32>], slot: u32) -> Vec<i64> {
    let mut last = 0i64;
    if let Some(walks) = steps.last() {
        graph.for_each_neighbor(slot, |w| last += i64::from(walks[w as usize]));
    }
    let steps = steps.iter().map(|walks| i64::from(walks[slot as usize]));
    steps.chain([last]).collect()
}

/// Up to [`SAMPLE`] of `candidates`, evenly spaced.
fn some_of(candidates: &[Candidate]) -> impl Iterator<Item = u32> + '_ {
    let n = candidates.len().min(SAMPLE);
    (0..n).map(move |i| candidates[i * candidates.len() / n].slot)
}

impl Walks {
    /// Walks of up to three edges, and longer ones while more than one in 64
    /// nodes has fewer walks than nodes to reach, `most`.
    ///
    /// Ignoring direction, walks that go straight back along the edge they came
    /// by are left out, as they reach nothing new.
    fn of<G: PassGraph>(graph: &G, dir: Direction, most: impl Fn(u32) -> i64 + Sync) -> Walks {
        let slots = graph.n_slots() as u32;
        let degree = |v: u32| {
            let mut degree = 0;
            graph.for_each_neighbor(v, |_| degree += 1);
            degree
        };
        let mut steps: Vec<Vec<u32>> = vec![(0..slots).into_par_iter().map(degree).collect()];
        while steps.len() < MAX_STEPS {
            // Of the walks of `j` edges from `w`, those that begin along the
            // edge to `v` go on from `v`, by as many walks of `j - 1` edges as
            // there are from it, less those that begin along that edge again:
            // so back and forth, down to the one walk of no edge.
            let back = |v: u32, w: u32| {
                if dir != Direction::Both {
                    return 0;
                }
                let mut back = 1i64;
                for (i, walks) in steps[..steps.len() - 1].iter().enumerate() {
                    let at = if (steps.len() - i).is_multiple_of(2) {
                        v
                    } else {
                        w
                    };
                    let on = walks[at as usize];
                    if on >= slots {
                        return 0;
                    }
                    back = i64::from(on) - back;
                }
                back.max(0) as u64
            };
            let next = one_step_more(graph, &steps[steps.len() - 1], back);
            steps.push(next);
            let short = |&v: &u32| {
                let walks = steps.iter().map(|walks| i64::from(walks[v as usize]));
                walks.sum::<i64>() < most(v)
            };
            let short = (0..slots).into_par_iter().filter(short).count();
            if steps.len() >= 3 && short <= slots as usize / 64 {
                break;
            }
        }
        Walks {
            steps,
            apart: vec![],
        }
    }

    /// At most so many nodes at each distance from `slot`: up to any distance,
    /// no more than those numbers add up to are as near.
    fn near<G: PassGraph>(&self, graph: &G, slot: u32, apart: &[Apart]) -> Vec<i64> {
        let mut near = walks_from(graph, &self.steps, slot);
        for apart in apart {
            apart.limit(&mut near, &walks_from(graph, &apart.steps, slot));
        }
        near
    }

    /// The first distance within which [`Self::near`] has room for every node,
    /// for half of some of the `candidates` or more.
    fn first_full<G: PassGraph>(
        &self,
        graph: &G,
        candidates: &[Candidate],
        apart: &[Apart],
        most: impl Fn(u32) -> i64,
    ) -> usize {
        let full = some_of(candidates).map(|slot| {
            let mut room = most(slot);
            let near = self.near(graph, slot, apart);
            let full = near.iter().position(|&cap| {
                room -= cap;
                room <= 0
            });
            full.unwrap_or(near.len()) + 1
        });
        let mut full: Vec<usize> = full.collect();
        full.sort_unstable();
        full.get(full.len() / 2).copied().unwrap_or(0)
    }

    /// Set apart the nodes that more than one walk of up to `step` edges leads
    /// to on average, over some of the `candidates`. A node costs a bound one if
    /// it is in the set, and the walks that lead to it if not, so for them on
    /// average no other set is better. (Any set gives a bound.) `false`, and the
    /// sets as they were, if that is nearly all of the `most` nodes they reach.
    fn set_apart<G: PassGraph>(
        &mut self,
        graph: &G,
        candidates: &[Candidate],
        step: usize,
        most: i64,
    ) -> bool {
        let slots = graph.n_slots() as u32;
        let zeros = || -> Vec<AtomicU64> {
            let zeros = (0..slots).into_par_iter().map(|_| AtomicU64::new(0));
            zeros.collect()
        };
        let mut sampled = 0u64;
        let mut ends = zeros();
        for slot in some_of(candidates) {
            ends[slot as usize].store(1, Relaxed);
            sampled += 1;
        }
        let mut all = vec![0u64; slots as usize];
        for _ in 0..step {
            let next = zeros();
            (0..slots).into_par_iter().for_each(|v| {
                // Cut so that no sum passes 2^64.
                let walks = ends[v as usize].load(Relaxed).min(1 << 31);
                if walks > 0 {
                    graph.for_each_neighbor(v, |w| {
                        next[w as usize].fetch_add(walks, Relaxed);
                    });
                }
            });
            ends = next;
            let both = all.par_iter_mut().zip(&ends);
            both.for_each(|(all, ends)| *all = all.saturating_add(ends.load(Relaxed)));
        }
        let inside = |v: u32| all[v as usize] > sampled;
        let size = (0..slots).into_par_iter().filter(|&v| inside(v)).count() as i64;
        if size > most - most / 64 {
            return false;
        }
        let out = |v: u32| {
            let mut out = 0;
            graph.for_each_neighbor(v, |w| out += u32::from(!inside(w)));
            out
        };
        let mut steps: Vec<Vec<u32>> = vec![(0..slots).into_par_iter().map(out).collect()];
        while steps.len() + 1 < step {
            steps.push(one_step_more(graph, &steps[steps.len() - 1], |_, _| 0));
        }
        self.apart.retain(|a| a.steps.len() != steps.len());
        self.apart.push(Apart { size, steps });
        self.apart.sort_unstable_by_key(|a| a.steps.len());
        true
    }
}

impl Apart {
    /// Lower `near`, at most so many nodes at each of the next distances, by
    /// `out`, at most so many of them outside the set: up to each distance there
    /// are no more than the set and those. Past the last distance of `out` the
    /// numbers in `near` must be still those of the walks, and stay.
    fn limit(&self, near: &mut [i64], out: &[i64]) {
        let steps = near.len().min(out.len());
        let mut within = [0i64; MAX_STEPS + 1];
        let (mut all, mut most) = (0i64, self.size);
        for i in 0..steps {
            all = all.saturating_add(near[i]);
            most = most.saturating_add(out[i]);
            within[i] = all.min(most);
        }
        for i in (1..steps).rev() {
            within[i - 1] = within[i - 1].min(within[i]);
        }
        let mut before = 0;
        for (near, within) in near.iter_mut().zip(&within[..steps]) {
            *near = within - before;
            before = *within;
        }
    }
}

/// The levels told apart in [`Pays`].
const LEVELS: usize = 32;

/// Whether to look ahead from a level. That can cost as much as the search
/// itself, and the levels that rule nodes out are about the same for all.
#[derive(Default)]
struct Pays {
    asked: [AtomicUsize; LEVELS],
    /// How many times in a row it was no use.
    idle: [AtomicUsize; LEVELS],
}

impl Pays {
    fn at(level: i64) -> usize {
        (level as usize).min(LEVELS - 1)
    }

    /// Unless it was no use lately; now and then all the same.
    fn off(&self, level: i64) -> bool {
        let level = Pays::at(level);
        self.idle[level].load(Relaxed) >= 4
            && !self.asked[level]
                .fetch_add(1, Relaxed)
                .is_multiple_of(BATCH / 4)
    }

    /// It ruled out `gone` searches of `all`.
    fn tell(&self, level: i64, gone: u32, all: u32) {
        let idle = &self.idle[Pays::at(level)];
        if gone * 16 >= all {
            idle.store(0, Relaxed);
        } else {
            idle.fetch_add(1, Relaxed);
        }
    }
}

/// One of a pass's searches.
struct Search {
    slot: u32,
    id: u32,
    least: i64,
    most: i64,
}

/// `state[v] = [seen, next]`, and the rest as `ClosenessBatchScratch`'s. All
/// zero, and the lists empty, between passes. In a level that is pulled, `next`
/// is what the frontier hands on.
struct Scratch {
    state: Vec<[u64; 2]>,
    frontier: Vec<(u32, u64)>,
    reached: Vec<(u32, u64)>,
    touched: Vec<u32>,
}

impl Scratch {
    fn new(n: usize) -> Scratch {
        Scratch {
            state: vec![[0; 2]; n],
            frontier: Vec::new(),
            reached: Vec::new(),
            touched: Vec::new(),
        }
    }

    /// The nodes that a frontier node's neighbours are and that its searches
    /// had not found, into `reached`: from each frontier node. Returns how many
    /// neighbours it read.
    fn push<G: PassGraph>(&mut self, graph: &G) -> u64 {
        let (state, reached) = (&mut self.state, &mut self.reached);
        let mut read = 0;
        for &(v, word) in &self.frontier {
            graph.for_each_neighbor(v, |w| {
                read += 1;
                let st = &mut state[w as usize];
                let new = word & !st[0];
                if new != 0 {
                    if st[1] == 0 {
                        reached.push((w, 0));
                    }
                    st[1] |= new;
                }
            });
        }
        for (w, new) in reached {
            *new = std::mem::take(&mut state[*w as usize][1]);
        }
        read
    }

    /// The same where there are many to read: hand every word on, without a
    /// look at what it adds, and then go over all the nodes.
    fn push_all<G: PassGraph>(&mut self, graph: &G) -> u64 {
        let (state, reached) = (&mut self.state, &mut self.reached);
        let mut read = 0;
        for &(v, word) in &self.frontier {
            graph.for_each_neighbor(v, |w| {
                read += 1;
                state[w as usize][1] |= word;
            });
        }
        for (w, [seen, next]) in state.iter_mut().enumerate() {
            let new = std::mem::take(next) & !*seen;
            if new != 0 {
                reached.push((w as u32, new));
            }
        }
        read
    }

    /// The same, from each node that one of the searches `going` has not found:
    /// it reads the nodes it is a neighbour of until it has them all. `None`,
    /// and nothing done, if that would cost more than a push that reads `push`
    /// neighbours: early on few nodes are found by every search, and it reads
    /// nearly the whole graph (URSA-246).
    fn pull(&mut self, back: &Reversed, going: u64, push: u64) -> Option<u64> {
        let (state, reached) = (&mut self.state, &mut self.reached);
        for &(v, word) in &self.frontier {
            state[v as usize][1] = word;
        }
        // The nodes that `w` still lacks, and how many it reads for them.
        let find = |state: &[[u64; 2]], w: usize| {
            let missing = going & !state[w][0];
            let (mut new, mut read) = (0u64, 0u64);
            if missing != 0 {
                back.any_neighbor(w as u32, |v| {
                    read += 1;
                    new |= state[v as usize][1] & missing;
                    new == missing
                });
            }
            (new, read)
        };
        let some = (0..state.len()).step_by(PULL_SAMPLE);
        let cost: u64 = some.map(|w| find(state, w).1).sum();
        // A neighbour pulled costs less than one pushed, which is written to.
        let pays = cost * PULL_SAMPLE as u64 <= push.saturating_mul(3) / 2;
        let mut read = 0;
        if pays {
            for w in 0..state.len() {
                let (new, here) = find(state, w);
                read += here;
                if new != 0 {
                    reached.push((w as u32, new));
                }
            }
        }
        for &(v, _) in &self.frontier {
            state[v as usize][1] = 0;
        }
        pays.then_some(read)
    }

    /// Make the nodes `reached` the frontier.
    fn commit(&mut self) {
        for &(w, new) in &self.reached {
            let seen = &mut self.state[w as usize][0];
            if *seen == 0 {
                self.touched.push(w);
            }
            *seen |= new;
        }
        self.frontier.clear();
        std::mem::swap(&mut self.frontier, &mut self.reached);
    }

    fn clear(&mut self) {
        self.frontier.clear();
        for &w in &self.touched {
            self.state[w as usize][0] = 0;
        }
        self.touched.clear();
    }
}

/// The breadth-first searches of a pass, level by level together, bit `i` of a
/// word for `searches[i]`: as `closeness_batch`, but that a search ends as soon
/// as it has found every node it can reach, or its bound rules it out.
struct Pass<'a, G> {
    graph: &'a G,
    back: Option<&'a Reversed<'a>>,
    walks: &'a Walks,
    searches: &'a [Search],
    bound: Bound,
    best: &'a Best,
    pays: &'a Pays,
    work: &'a Work,
}

impl<G: PassGraph> Pass<'_, G> {
    fn run(&self, sc: &mut Scratch) {
        let searches = self.searches;
        debug_assert!(searches.len() <= BATCH);
        let degree = &self.walks.steps[0];
        // A level that reads no more than this is pushed node by node.
        let few = sc.state.len() as u64 / PUSH_SHARE;
        let mut going = 0u64;
        // The neighbours of each search's frontier.
        let mut near = [0u64; BATCH];
        for (i, s) in searches.iter().enumerate() {
            let bit = 1u64 << i;
            sc.state[s.slot as usize][0] = bit;
            sc.frontier.push((s.slot, bit));
            sc.touched.push(s.slot);
            near[i] = u64::from(degree[s.slot as usize]);
            going |= bit;
        }
        let (mut search_edges, mut edges_read, mut completed) = (0u64, 0u64, 0u64);
        let mut at = [Level::default(); BATCH];
        let mut level = 1i64;
        let mut spare = 0u64;
        while going != 0 {
            let alone = each_bit(going).map(|i| near[i]).sum::<u64>();
            search_edges += alone;
            // Together the searches read no more than each alone.
            let push = match alone > few {
                true => sc
                    .frontier
                    .iter()
                    .map(|f| u64::from(degree[f.0 as usize]))
                    .sum(),
                false => alone,
            };
            let pulled = match self.back {
                Some(back) if push > PULL_ABOVE * sc.state.len() as u64 => {
                    sc.pull(back, going, push)
                }
                _ => None,
            };
            let read = pulled.unwrap_or_else(|| match push > few {
                true => sc.push_all(self.graph),
                false => sc.push(self.graph),
            });
            edges_read += read;
            spare += read / 2;
            sc.commit();
            let mut found = [0u32; BATCH];
            count_bits(&sc.frontier, &mut found);
            // Those that are done first: they can rule out the others.
            let before = going;
            for i in each_bit(before) {
                let (at, found, s) = (&mut at[i], i64::from(found[i]), &searches[i]);
                at.reach += found;
                at.sum += level * found;
                if found != 0 {
                    at.inverse += found as f64 / level as f64;
                }
                at.next = level + 1;
                if found == 0 || at.reach == s.most {
                    let score = match self.bound.fold {
                        Fold::Harmonic => at.inverse,
                        fold => fold.closeness_of(at.reach as f64, at.sum as f64),
                    };
                    self.best.add(score, s.id);
                    completed += 1;
                    going &= !(1 << i);
                }
            }
            if going == 0 {
                break;
            }
            near = sum_from(&sc.frontier, degree, going);
            going = self.not_ruled_out(&sc.frontier, going, &at, &near, &found, &mut spare);
            if going != before {
                sc.frontier.retain_mut(|(_, word)| {
                    *word &= going;
                    *word != 0
                });
            }
            level += 1;
        }
        sc.clear();
        let work = self.work;
        work.searched.fetch_add(searches.len() as u64, Relaxed);
        work.completed.fetch_add(completed, Relaxed);
        work.search_edges.fetch_add(search_edges, Relaxed);
        work.edges_read.fetch_add(edges_read, Relaxed);
    }

    /// Those of the searches `going` whose bound does not rule them out, each
    /// at `at`, with `found` nodes on the frontier and `degrees` neighbours of
    /// those. It may read `spare` counts, and takes off those it does.
    fn not_ruled_out(
        &self,
        frontier: &[(u32, u64)],
        going: u64,
        at: &[Level; BATCH],
        degrees: &[u64; BATCH],
        found: &[u32; BATCH],
        spare: &mut u64,
    ) -> u64 {
        // At most so many nodes at each of the next distances, as far as
        // `known`. Once the first ones have room for all still to come, the
        // others tell nothing and are not added up.
        let mut room = [[0i64; MAX_STEPS]; BATCH];
        for i in each_bit(going) {
            room[i][0] = degrees[i] as i64;
            if self.bound.dir == Direction::Both {
                // Each of these was found along an edge that is of no more use.
                room[i][0] -= i64::from(found[i]);
            }
        }
        let mut known = 1;
        let level = at[going.trailing_zeros() as usize].next;
        let ahead = !self.pays.off(level);
        if ahead {
            // No more counts are read than half the neighbours: where a level
            // has few edges for its nodes there are many levels.
            let mut more = |steps: usize| {
                let left = spare.checked_sub((steps * frontier.len()) as u64);
                *spare = left.unwrap_or(*spare);
                left.is_some()
            };
            for walks in &self.walks.steps[1..] {
                let within = |i: usize| room[i][..known].iter().sum::<i64>();
                if !each_bit(going).any(|i| within(i) < self.searches[i].most - at[i].reach) {
                    break;
                }
                if !more(1) {
                    break;
                }
                let sums = sum_from(frontier, walks, going);
                each_bit(going).for_each(|i| room[i][known] = sums[i] as i64);
                known += 1;
            }
            for apart in &self.walks.apart {
                let within = |i: usize| room[i][..known].iter().sum::<i64>();
                if !each_bit(going).any(|i| within(i) > apart.size) {
                    continue;
                }
                let steps = known.min(apart.steps.len());
                if !more(steps) {
                    break;
                }
                let mut out = [[0i64; MAX_STEPS]; BATCH];
                for (step, walks) in apart.steps[..steps].iter().enumerate() {
                    let sums = sum_from(frontier, walks, going);
                    each_bit(going).for_each(|i| out[i][step] = sums[i] as i64);
                }
                for i in each_bit(going) {
                    apart.limit(&mut room[i][..known], &out[i][..steps]);
                }
            }
        }
        let mut left = going;
        for i in each_bit(going) {
            let s = &self.searches[i];
            let upper = self.bound.upper(at[i], &room[i][..known], s.least, s.most);
            if self.best.beats(upper, s.id) {
                left &= !(1 << i);
            }
        }
        if ahead {
            let gone = (going & !left).count_ones();
            self.pays.tell(level, gone, going.count_ones());
        }
        left
    }
}

/// For each of the searches `going`, the sum of the `numbers` of its nodes on
/// the frontier.
fn sum_from(frontier: &[(u32, u64)], numbers: &[u32], going: u64) -> [u64; BATCH] {
    let of = |&(v, word): &(u32, u64)| (numbers[v as usize], word & going);
    sum_by_bit(frontier.iter().map(of))
}

/// The bits set in `word`, ascending.
fn each_bit(mut word: u64) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        let i = word.trailing_zeros() as usize;
        word &= word.wrapping_sub(1);
        (i < 64).then_some(i)
    })
}

/// For each bit, the sum of the numbers whose word has it set.
///
/// A number is added once for each byte of its word, to the total of the words
/// with that byte there, and those are added up by bit at the end.
fn sum_by_bit(numbers: impl ExactSizeIterator<Item = (u32, u64)> + Clone) -> [u64; BATCH] {
    let mut sums = [0u64; BATCH];
    let bits = |(_, word): (u32, u64)| word.count_ones();
    if numbers.len() < SUM_PLAIN && numbers.clone().map(bits).sum::<u32>() < SUM_PLAIN as u32 {
        for (number, word) in numbers {
            each_bit(word).for_each(|i| sums[i] += u64::from(number));
        }
        return sums;
    }
    let mut totals = [[0u64; 256]; BATCH / 8];
    for (number, word) in numbers {
        for (totals, byte) in totals.iter_mut().zip(word.to_le_bytes()) {
            totals[usize::from(byte)] += u64::from(number);
        }
    }
    for (sums, totals) in sums.chunks_exact_mut(8).zip(&mut totals) {
        // The upper half of the totals are those with the byte's highest bit;
        // added to the lower half, they leave the same for the bit below.
        for (bit, sum) in sums.iter_mut().enumerate().rev() {
            let (low, high) = totals[..2 << bit].split_at_mut(1 << bit);
            *sum = high.iter().sum();
            low.iter_mut()
                .zip(high)
                .for_each(|(low, high)| *low += *high);
        }
    }
    sums
}

/// Numbers for fewer bits than this are added bit by bit in [`sum_by_bit`].
const SUM_PLAIN: usize = 1024;

/// Scratch for one Dijkstra, clean between two, as `ClosenessWeightedScratch`.
struct WeightedScratch {
    dist: TentativeDistances,
    settled: Vec<bool>,
    heap: BinaryHeap<Reverse<(TotalF64, u32)>>,
    touched: Vec<u32>,
}

/// The searches by weight, one at a time, those with the most edges first.
fn weighted(
    topo: &Topology,
    weights: &[f64],
    reach: &Reach,
    bound: Bound,
    best: &Best,
    work: &Work,
) {
    let g = SlotWeighted::new(topo, weights, bound.dir, None);
    // No path takes a weight that is not a number or an infinite one: then a
    // node can reach fewer nodes than it is joined to.
    let all_reached = weights.iter().all(|w| w.is_finite());
    // The margin is relative. It covers no sum of distances past the largest
    // float, nor a score so small that it has lost digits; both are far off
    // when the weights add up to less than this. If not, score every node.
    let bounded = weights.iter().filter(|w| w.is_finite()).sum::<f64>() < 1e280;
    let mut candidates: Vec<Candidate> = (0..topo.n_nodes() as u32)
        .into_par_iter()
        .filter(|&v| reach.most[v as usize] > 0)
        .map(|v| {
            let mut degree = 0u32;
            g.for_each(v, |_, _| degree += 1);
            Candidate {
                upper: f64::from(degree),
                id: topo.original_id(v),
                slot: v,
            }
        })
        .collect();
    sort(&mut candidates);
    let pool = ScratchPool::new();
    in_turn(|i| {
        let Some(c) = candidates.get(i) else {
            return false;
        };
        let v = c.slot as usize;
        let least = if all_reached { reach.least[v] } else { 0 };
        let make = || WeightedScratch {
            dist: TentativeDistances::new(topo.n_nodes()),
            settled: vec![false; topo.n_nodes()],
            heap: BinaryHeap::new(),
            touched: Vec::new(),
        };
        pool.with(make, |sc| {
            let ends = [least, reach.most[v]];
            // With no bound to stop at, every search runs to its end.
            search_weighted(&g, c, ends, bound, bounded.then_some(best), work, sc)
                .into_iter()
                .for_each(|score| best.add(score, c.id))
        });
        true
    });
}

/// Dijkstra from `c`: its score, or `None` if `best` rules it out on the way
/// (never, without one). A score is what `closeness_weighted_one` gives: the same
/// distances, added in the same order.
fn search_weighted(
    g: &SlotWeighted<'_>,
    c: &Candidate,
    [least, most]: [u32; 2],
    bound: Bound,
    best: Option<&Best>,
    work: &Work,
    sc: &mut WeightedScratch,
) -> Option<f64> {
    let WeightedScratch {
        dist,
        settled,
        heap,
        touched,
    } = sc;
    let u = c.slot;
    let margin = Bound::margin(i64::from(most));
    let (least, most) = (f64::from(least), f64::from(most));
    let mut edges = 0u64;
    // The nodes settled, the source not counted, and their distances added up,
    // or for harmonic centrality one over each.
    let (mut reached, mut sum) = (0.0f64, 0.0f64);
    let mut done = true;
    dist.set(u, 0.0);
    heap.push(Reverse((TotalF64(0.0), u)));
    while let Some(Reverse((TotalF64(d), v))) = heap.pop() {
        if settled[v as usize] {
            continue;
        }
        if v != u {
            // This node and those still to come are at `d` or farther.
            let upper = match bound.fold {
                Fold::Harmonic => sum + (most - reached) / d,
                fold => [least.max(reached + 1.0), most]
                    .map(|r| match sum + d * (r - reached) {
                        // All at no distance so far.
                        0.0 => f64::INFINITY,
                        sum => fold.closeness_of(r, sum),
                    })
                    .into_iter()
                    .fold(0.0, f64::max),
            };
            if best.is_some_and(|b| b.beats(upper * margin, c.id)) {
                done = false;
                dist.clear(v);
                break;
            }
            reached += 1.0;
            sum += match bound.fold {
                Fold::Harmonic if d > 0.0 => 1.0 / d,
                Fold::Harmonic => 0.0,
                _ => d,
            };
        }
        settled[v as usize] = true;
        touched.push(v);
        if reached == most {
            break;
        }
        g.for_each(v, |w, wt| {
            edges += 1;
            if !settled[w as usize] {
                let nd = d + wt;
                if nd < dist.get(w) {
                    dist.set(w, nd);
                    heap.push(Reverse((TotalF64(nd), w)));
                }
            }
        });
    }
    let score = done.then(|| {
        let (mut reached, mut sum) = (0i64, 0.0f64);
        for_each_reached(dist, touched, u, |d| match bound.fold {
            Fold::Harmonic if d > 0.0 => sum += 1.0 / d,
            Fold::Harmonic => {}
            _ => {
                sum += d;
                reached += 1;
            }
        });
        match bound.fold {
            Fold::Harmonic => sum,
            fold => fold.closeness_of(reached as f64, sum),
        }
    });
    // A search that stopped early leaves nodes with a distance that it did not
    // settle: the one it stopped at, cleared there, and those in the heap.
    for Reverse((_, w)) in heap.drain() {
        dist.clear(w);
    }
    for &w in touched.iter() {
        dist.clear(w);
        settled[w as usize] = false;
    }
    touched.clear();
    work.searched.fetch_add(1, Relaxed);
    work.completed.fetch_add(u64::from(done), Relaxed);
    work.search_edges.fetch_add(edges, Relaxed);
    work.edges_read.fetch_add(edges, Relaxed);
    score
}

#[cfg(test)]
mod tests {
    use super::super::{
        bfs_distances, closeness_directed, closeness_weighted_directed, harmonic, harmonic_weighted,
    };
    use super::*;
    use crate::algo::linked::testing::next;
    use crate::topology::NodeOrder;

    const DIRECTIONS: [Direction; 3] = [Direction::Out, Direction::In, Direction::Both];

    /// The top `k` of `scores`, equal ones in the graph's node order.
    fn ranked(t: &Topology, scores: &[f64], k: usize) -> Vec<(u32, u64)> {
        let mut order: Vec<u32> = (0..scores.len() as u32).collect();
        order.sort_by(|&a, &b| {
            let by_score = scores[b as usize].total_cmp(&scores[a as usize]);
            by_score.then(t.original_id(a).cmp(&t.original_id(b)))
        });
        order.truncate(k);
        let score = |&v: &u32| (v, scores[v as usize].to_bits());
        order.iter().map(score).collect()
    }

    fn found(top: &TopNodes) -> Vec<(u32, u64)> {
        let bits = top.score.iter().map(|s| s.to_bits());
        top.node.iter().copied().zip(bits).collect()
    }

    /// Every form on `t`, against the exact functions, bit for bit.
    fn check(t: &Topology, weights: &[f64], mask: Option<&EdgeMask>, what: &str) {
        let n = t.n_nodes();
        for dir in DIRECTIONS {
            for w in [None, Some(weights)] {
                for form in ["scaled", "unscaled", "harmonic"] {
                    let fold = match form {
                        "harmonic" => Fold::Harmonic,
                        form => Fold::closeness(t, form == "scaled"),
                    };
                    let exact = match (form, w) {
                        ("harmonic", None) => harmonic(t, mask, dir),
                        ("harmonic", Some(w)) => harmonic_weighted(t, w, mask, dir),
                        (form, None) => closeness_directed(t, mask, dir, form == "scaled"),
                        (form, Some(w)) => {
                            closeness_weighted_directed(t, w, mask, dir, form == "scaled")
                        }
                    };
                    for k in [0, 1, 2, 3, 7, n / 2, n, n + 5] {
                        for compact in [Some(false), Some(true)] {
                            let got = top_k(t, w, mask, k, dir, fold, compact);
                            assert_eq!(
                                found(&got),
                                ranked(t, &exact, k),
                                "{what} {form} {dir:?} weighted={} k={k}",
                                w.is_some()
                            );
                            let work = got.work;
                            assert!(work.completed <= work.searched);
                            assert!(work.searched <= work.nodes);
                        }
                    }
                }
            }
        }
    }

    /// `n` nodes and `m` rows, drawn in one of a few ways: evenly, toward the
    /// low numbers, along a line, or without a cycle. Rows repeat and are
    /// self-loops now and then.
    fn random(state: &mut u64, n: u32, m: usize, shape: u64) -> (Vec<u32>, Vec<u32>) {
        let mut below = |n: u32| (next(state) % u64::from(n)) as u32;
        (0..m)
            .map(|_| match shape {
                0 => (below(n), below(n)),
                1 => {
                    let near = below(n) + 1;
                    (below(n), below(near))
                }
                2 => {
                    let u = below(n);
                    (u, (u + below(3)).min(n - 1))
                }
                _ => {
                    let (u, v) = (below(n), below(n));
                    (u.min(v), u.max(v))
                }
            })
            .unzip()
    }

    #[test]
    fn random_graphs_give_the_exact_functions_top_k() {
        let mut state = 218u64;
        for round in 0..192u64 {
            // Past 64 nodes now and then, for more than one pass.
            let n = match round % 8 {
                0 => 70 + next(&mut state) % 60,
                _ => 1 + next(&mut state) % 24,
            } as u32;
            let m = (next(&mut state) % (3 * u64::from(n) + 1)) as usize;
            let (src, dst) = random(&mut state, n, m, round / 8 % 4);
            // Few different weights, so that lengths tie, zero among them.
            let weights: Vec<f64> = (0..m)
                .map(|_| (next(&mut state) % 4) as f64 * 0.3)
                .collect();
            let keep: Vec<bool> = (0..m)
                .map(|_| !next(&mut state).is_multiple_of(4))
                .collect();
            let mask = EdgeMask::from_bools(&keep);
            let order = match round % 3 {
                0 => NodeOrder::InDegree,
                _ => NodeOrder::AsGiven,
            };
            let t = Topology::build_ordered(n as usize, src, dst, order);
            let mask = (round % 4 == 1).then_some(&mask);
            check(&t, &weights, mask, &format!("round {round}, n={n} m={m}"));
        }
    }

    #[test]
    fn ties_go_by_node_order() {
        let graph = |n: u32, edges: Vec<(u32, u32)>, what: &str| {
            let (src, dst): (Vec<u32>, Vec<u32>) = edges.into_iter().unzip();
            let weights = vec![0.1; src.len()];
            check(&Topology::build(n as usize, src, dst), &weights, None, what);
        };
        graph(90, (0..90).map(|v| (v, (v + 1) % 90)).collect(), "cycle");
        let pairs = (0..20u32).flat_map(|u| (0..u).map(move |v| (v, u)));
        graph(20, pairs.collect(), "complete");
        graph(80, (1..80).map(|v| (0, v)).collect(), "star");
        graph(80, (0..79).map(|v| (79, v)).collect(), "star, the hub last");
        graph(150, (0..75).map(|v| (v, v + 75)).collect(), "pairs");
        let triangles =
            (0..40).flat_map(|t| [(0, 1), (1, 2), (2, 0)].map(|e| (3 * t + e.0, 3 * t + e.1)));
        graph(125, triangles.collect(), "triangles and isolated nodes");
        let grid = (0..100u32).flat_map(|v| {
            let right = (v % 10 < 9).then_some((v, v + 1));
            right.into_iter().chain((v < 90).then_some((v, v + 10)))
        });
        graph(100, grid.collect(), "grid");
        graph(5, vec![], "no edges");
        graph(3, vec![(1, 1), (2, 2)], "self-loops");
        graph(0, vec![], "no nodes");
        // A score of zero from a search, among nodes that reach nothing.
        let t = Topology::build(5, vec![1, 3], vec![2, 4]);
        check(&t, &[0.0, 0.0], None, "zero weights");
    }

    #[test]
    fn weights_no_path_takes() {
        // The bound must not count on reaching across them.
        let t = Topology::build(6, vec![0, 1, 2, 3, 4], vec![1, 2, 3, 4, 5]);
        check(&t, &[1.0, f64::NAN, 1.0, 2.0, 1.0], None, "NaN");
        check(&t, &[1.0, f64::INFINITY, 1.0, 2.0, 1.0], None, "infinite");
        let huge = f64::MAX * 0.7;
        check(&t, &[1.0, huge, huge, 2.0, 1.0], None, "past the largest");
        // Sums of distances past the largest float, or scores just above zero.
        let mut state = 11u64;
        for scale in [f64::MAX / 4.0, 1e307, 1e300, 1e290, 1e-300, 5e-324] {
            for round in 0..12 {
                let (src, dst) = random(&mut state, 12, 24, round % 4);
                let weights: Vec<f64> = (0..24)
                    .map(|_| (1 + next(&mut state) % 4) as f64 * scale)
                    .collect();
                let t = Topology::build(12, src, dst);
                check(&t, &weights, None, &format!("weights of {scale:e}"));
            }
        }
    }

    /// The bound itself, at every level of every search: never below the score
    /// the exact function gives.
    #[test]
    fn the_bound_is_never_below_the_score() {
        let mut state = 9u64;
        for round in 0..160u64 {
            let n = 2 + next(&mut state) % 28;
            let m = (next(&mut state) % (3 * n)) as usize;
            let (src, dst) = random(&mut state, n as u32, m, round % 4);
            let t = Topology::build(n as usize, src, dst);
            for dir in DIRECTIONS {
                let graph = Whole {
                    topo: &t,
                    mask: None,
                    dir,
                };
                let reach = Reach::of(&t, dir);
                let most = |v: u32| i64::from(reach.most[v as usize]);
                let mut walks = Walks::of(&graph, dir, most);
                // The sets the kernel picks, for some of the nodes, and any
                // other for the last distance.
                let some: Vec<Candidate> = (0..n as u32)
                    .filter(|v| v % 3 == round as u32 % 3)
                    .map(|slot| Candidate {
                        upper: 0.0,
                        id: slot,
                        slot,
                    })
                    .collect();
                for step in 2..=walks.steps.len().min(2 + round as usize % 5) {
                    walks.set_apart(&graph, &some, step, i64::MAX);
                }
                let inside: Vec<bool> =
                    (0..n).map(|_| next(&mut state).is_multiple_of(2)).collect();
                let out = |v: u32| {
                    let mut out = 0;
                    graph.for_each_neighbor(v, |w| out += u32::from(!inside[w as usize]));
                    out
                };
                let mut steps = vec![(0..n as u32).map(out).collect::<Vec<u32>>()];
                steps.push(one_step_more(&graph, &steps[0], |_, _| 0));
                walks.apart.push(Apart {
                    size: inside.iter().filter(|&&i| i).count() as i64,
                    steps,
                });
                walks.apart.sort_by_key(|a| a.steps.len());
                for (fold, exact) in [
                    (
                        Fold::closeness(&t, true),
                        closeness_directed(&t, None, dir, true),
                    ),
                    (Fold::Closeness, closeness_directed(&t, None, dir, false)),
                    (Fold::Harmonic, harmonic(&t, None, dir)),
                ] {
                    let bound = Bound { fold, dir };
                    for (v, &exact) in exact.iter().enumerate() {
                        let ends = [reach.least[v], reach.most[v]].map(i64::from);
                        if ends[1] == 0 {
                            continue;
                        }
                        let distance = bfs_distances(&t, v as u32, dir);
                        let mut at = Level::default();
                        for level in 0..=distance.iter().copied().max().unwrap() {
                            let level = i64::from(level);
                            let on: Vec<usize> = (0..n as usize)
                                .filter(|&w| i64::from(distance[w]) == level)
                                .collect();
                            if level > 0 {
                                let found = on.len() as i64;
                                at.reach += found;
                                at.sum += level * found;
                                at.inverse += found as f64 / level as f64;
                            }
                            at.next = level + 1;
                            let sum = |walks: &[u32]| -> i64 {
                                on.iter().map(|&w| i64::from(walks[w])).sum()
                            };
                            let back = match dir {
                                Direction::Both if level > 0 => on.len() as i64,
                                _ => 0,
                            };
                            let what = format!("{round} {fold:?} {dir:?} {v} at {level}");
                            let sums = |steps: &[Vec<u32>]| -> Vec<i64> {
                                steps.iter().map(|walks| sum(walks)).collect()
                            };
                            let mut near = sums(&walks.steps);
                            near[0] -= back;
                            let says = |near: &[i64]| {
                                for known in 1..=near.len() {
                                    let upper = bound.upper(at, &near[..known], ends[0], ends[1]);
                                    assert!(upper >= exact, "{what}: {upper} < {exact}");
                                }
                            };
                            says(&near);
                            for apart in &walks.apart {
                                // One set alone, and with those before it.
                                let mut alone = sums(&walks.steps);
                                apart.limit(&mut alone, &sums(&apart.steps));
                                says(&alone);
                                apart.limit(&mut near, &sums(&apart.steps));
                                says(&near);
                            }
                            if level == 0 {
                                says(&walks.near(&graph, v as u32, &[]));
                                says(&walks.near(&graph, v as u32, &walks.apart));
                            }
                        }
                    }
                }
            }
        }
    }

    /// Ignoring direction, the walks counted are those that never go straight
    /// back along the edge they came by.
    #[test]
    fn walks_are_counted_without_going_back() {
        let mut state = 21u64;
        for round in 0..60u64 {
            let n = 2 + next(&mut state) % 12;
            let m = (next(&mut state) % (2 * n)) as usize;
            let (src, dst) = random(&mut state, n as u32, m, round % 4);
            // Each row both ways, `e` and `e ^ 1`.
            let ways: Vec<(u32, u32)> = src
                .iter()
                .zip(&dst)
                .flat_map(|(&u, &v)| [(u, v), (v, u)])
                .collect();
            let t = Topology::build(n as usize, src, dst);
            for dir in DIRECTIONS {
                let graph = Whole {
                    topo: &t,
                    mask: None,
                    dir,
                };
                // Paths have few walks: ask for the most steps there are.
                let walks = Walks::of(&graph, dir, |_| i64::MAX);
                assert_eq!(walks.steps.len(), MAX_STEPS);
                let on = |e: usize| match dir {
                    Direction::Out => e.is_multiple_of(2),
                    Direction::In => !e.is_multiple_of(2),
                    Direction::Both => true,
                };
                // By the way they begin along.
                let mut from: Vec<u64> = (0..ways.len()).map(|e| u64::from(on(e))).collect();
                let mut cut = false;
                for walks in &walks.steps {
                    let mut all = vec![0u64; n as usize];
                    for (way, from) in ways.iter().zip(&from) {
                        all[way.0 as usize] += from;
                    }
                    for (&walks, &all) in walks.iter().zip(&all) {
                        if cut {
                            assert!(u64::from(walks).min(n) >= all.min(n), "{round} {dir:?}");
                        } else {
                            assert_eq!(u64::from(walks).min(n), all.min(n), "{round} {dir:?}");
                        }
                    }
                    cut |= all.iter().any(|&all| all >= n);
                    let longer = (0..ways.len()).map(|e| {
                        let goes_on = |&f: &usize| {
                            ways[f].0 == ways[e].1 && (dir != Direction::Both || f != e ^ 1)
                        };
                        match on(e) {
                            true => (0..ways.len()).filter(goes_on).map(|f| from[f]).sum(),
                            false => 0,
                        }
                    });
                    from = longer.map(|walks: u64| walks.min(1 << 40)).collect();
                }
            }
        }
    }

    #[test]
    fn sums_by_bit() {
        let mut state = 3u64;
        for len in [0, 1, 15, 16, 17, 63, 64, 200, 1023, 1024, 3000] {
            for wide in [false, true] {
                let numbers: Vec<(u32, u64)> = (0..len)
                    .map(|_| {
                        let word = next(&mut state) & next(&mut state);
                        match wide {
                            true => (next(&mut state) as u32, word),
                            false => (next(&mut state) as u32 % 4, word & next(&mut state)),
                        }
                    })
                    .collect();
                let mut want = [0u64; BATCH];
                for &(number, word) in &numbers {
                    each_bit(word).for_each(|i| want[i] += u64::from(number));
                }
                assert_eq!(sum_by_bit(numbers.iter().copied()), want, "{len}");
            }
        }
    }

    /// Several turns of searches, sets to bound the later ones by, levels
    /// pulled and pushed; directed graphs in pieces, where how many nodes each
    /// reaches differs and is known only within bounds.
    #[test]
    fn larger_graphs_give_the_exact_functions_top_k() {
        let mut state = 229u64;
        for round in 0..8u64 {
            let n = 300 + (next(&mut state) % 900) as u32;
            let m = n as usize * (1 + next(&mut state) as usize % 6);
            let (src, dst): (Vec<u32>, Vec<u32>) = match round % 4 {
                shape @ (0 | 1) => random(&mut state, n, m, shape),
                // Four pieces of different sizes with a few rows from each to
                // the next.
                2 => (0..m)
                    .map(|_| {
                        let from = [0, n / 2, n * 3 / 4, n * 7 / 8, n];
                        let piece = (next(&mut state) % 4) as usize;
                        let of = |state: &mut u64, p: usize| {
                            from[p] + (next(state) % u64::from(from[p + 1] - from[p])) as u32
                        };
                        let u = of(&mut state, piece);
                        let on = piece < 3 && next(&mut state).is_multiple_of(50);
                        (u, of(&mut state, piece + usize::from(on)))
                    })
                    .unzip(),
                // Hubs.
                _ => (0..m)
                    .map(|_| {
                        let (u, v) = (next(&mut state) as u32 % n, next(&mut state) as u32 % n);
                        match next(&mut state) % 3 {
                            0 => (u % 7, v),
                            1 => (u, v % 11),
                            _ => (u, v),
                        }
                    })
                    .unzip(),
            };
            let t = Topology::build(n as usize, src, dst);
            for dir in DIRECTIONS {
                for form in ["scaled", "unscaled", "harmonic"] {
                    let (fold, exact) = match form {
                        "harmonic" => (Fold::Harmonic, harmonic(&t, None, dir)),
                        form => (
                            Fold::closeness(&t, form == "scaled"),
                            closeness_directed(&t, None, dir, form == "scaled"),
                        ),
                    };
                    for k in [1, 25] {
                        for compact in [Some(false), Some(true)] {
                            let got = top_k(&t, None, None, k, dir, fold, compact);
                            let want = ranked(&t, &exact, k);
                            assert_eq!(found(&got), want, "{round} {form} {dir:?} k={k}");
                        }
                    }
                }
            }
        }
    }

    /// Past a mean distance of five the first bound once ruled out nobody
    /// (URSA-229).
    #[test]
    fn a_uniform_directed_graph_is_not_searched_from_every_node() {
        let mut state = 229u64;
        let n = 1u32 << 13;
        let (src, dst) = random(&mut state, n, 5 * n as usize, 0);
        let t = Topology::build(n as usize, src, dst);
        for top in [
            closeness_top_k(&t, None, None, 10, Direction::Out, true),
            harmonic_top_k(&t, None, None, 10, Direction::Out),
        ] {
            assert!(top.work.searched < u64::from(n) / 4, "{:?}", top.work);
        }
    }

    /// A level gives the same nodes and words however it is read.
    #[test]
    fn levels_pushed_and_pulled_are_the_same() {
        let mut state = 246u64;
        let (mut pulled, mut left) = (0, 0);
        for round in 0..60u64 {
            let n = 20 + next(&mut state) as u32 % 200;
            let m = (next(&mut state) % (8 * u64::from(n))) as usize;
            let (src, dst) = random(&mut state, n, m, round % 4);
            let t = Topology::build(n as usize, src, dst);
            let graph = Whole {
                topo: &t,
                mask: None,
                dir: Direction::Both,
            };
            let ways = vec![Cow::Borrowed(t.out()), Cow::Borrowed(t.incoming())];
            let back = Reversed::Whole(ways);
            let going = next(&mut state) | 1;
            let mut sc = Scratch::new(n as usize);
            // Nearly all found, so that a pull reads little, or few.
            let most = next(&mut state).is_multiple_of(2);
            for v in 0..n {
                let some = next(&mut state) & next(&mut state);
                let seen = going
                    & if most {
                        !(some & next(&mut state))
                    } else {
                        some
                    };
                let word = seen & next(&mut state);
                sc.state[v as usize][0] = seen;
                if word != 0 {
                    sc.frontier.push((v, word));
                }
            }
            let take = |sc: &mut Scratch| {
                assert!(sc.state.iter().all(|st| st[1] == 0), "{round}");
                let mut reached = std::mem::take(&mut sc.reached);
                reached.sort_unstable();
                reached
            };
            let read = sc.push(&graph);
            let want = take(&mut sc);
            assert_eq!(sc.push_all(&graph), read);
            assert_eq!(take(&mut sc), want, "{round}");
            assert!(sc.pull(&back, going, u64::MAX).is_some());
            assert_eq!(take(&mut sc), want, "{round}");
            // As the kernel asks, for all or for nothing.
            match sc.pull(&back, going, read / 4) {
                Some(_) => {
                    pulled += 1;
                    assert_eq!(take(&mut sc), want, "{round}");
                }
                None => {
                    left += 1;
                    assert_eq!(take(&mut sc), []);
                }
            }
        }
        assert!(pulled > 0 && left > 0, "{pulled} {left}");
    }

    /// Where three steps reach nearly every node a set for that distance holds
    /// them all and rules out nobody; one for two steps does (URSA-246).
    #[test]
    fn a_nearer_set_is_tried_where_one_holds_every_node() {
        let mut state = 246u64;
        // Hubs, groups of nodes that most edges stay within, and one node that a
        // fifth of the others lead to.
        let (n, groups) = (1u32 << 14, 50);
        let mut end = || {
            let x = (next(&mut state) >> 11) as f64 / (1u64 << 53) as f64;
            (x.powi(3) * f64::from(n)) as u32
        };
        let (src, dst): (Vec<u32>, Vec<u32>) = (0..10 * n)
            .map(|e| match (e % 5, end(), end()) {
                (0, u, v) => (u, v),
                (_, u, v) => (u, (v - v % groups + u % groups).min(n - 1)),
            })
            .chain((0..n).step_by(5).map(|v| (v, n)))
            .unzip();
        let t = Topology::build(n as usize + 1, src, dst);
        let top = closeness_top_k(&t, None, None, 30, Direction::Both, true);
        // 3,047 without the nearer set, 540 with it.
        assert!(top.work.searched < 1500, "{:?}", top.work);
    }

    #[test]
    fn reach_is_bounded() {
        let mut state = 7u64;
        for round in 0..200u64 {
            let n = 1 + next(&mut state) % 30;
            let m = (next(&mut state) % (2 * n)) as usize;
            let (src, dst) = random(&mut state, n as u32, m, round % 4);
            let t = Topology::build(n as usize, src, dst);
            for dir in DIRECTIONS {
                let reach = Reach::of(&t, dir);
                for v in 0..n as u32 {
                    let d = bfs_distances(&t, v, dir);
                    let real = d.iter().filter(|&&d| d > 0).count() as u32;
                    let (least, most) = (reach.least[v as usize], reach.most[v as usize]);
                    assert!(least <= real && real <= most, "{round} {dir:?} {v}");
                    assert_eq!(real == 0, most == 0);
                    if dir == Direction::Both {
                        assert_eq!(least, most);
                    }
                }
            }
        }
    }

    #[test]
    fn a_hub_rules_out_its_leaves() {
        // Two hubs joined, 500 leaves each: a leaf's first bound is below.
        let leaves = (0..1000u32).map(|v| (v % 2, v + 2));
        let (src, dst): (Vec<u32>, Vec<u32>) = leaves.chain([(0, 1)]).unzip();
        let t = Topology::build(1002, src, dst);
        let top = closeness_top_k(&t, None, None, 2, Direction::Both, true);
        assert_eq!(top.node, [0, 1]);
        assert!(top.work.completed <= 64 * current_num_threads() as u64);
    }

    #[cfg(feature = "rayon")]
    #[test]
    fn the_same_on_any_number_of_threads() {
        let mut state = 5u64;
        let (n, m) = (700u32, 2100usize);
        for shape in 0..6 {
            let (src, dst) = match shape {
                // Every score a tie: cycles of 7. Many ties: 20 equal stars.
                4 => (0..m as u32)
                    .map(|e| (e % n, e % n / 7 * 7 + (e % n + 1) % 7))
                    .unzip(),
                5 => (0..m as u32).map(|e| (e % n / 35 * 35, e % n)).unzip(),
                _ => random(&mut state, n, m, shape),
            };
            let t = Topology::build(n as usize, src, dst);
            let weights: Vec<f64> = (0..m).map(|_| (1 + next(&mut state) % 5) as f64).collect();
            for dir in DIRECTIONS {
                for w in [None, Some(&weights[..])] {
                    let run = |threads| {
                        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads);
                        pool.build().unwrap().install(|| {
                            let c = closeness_top_k(&t, w, None, 25, dir, true);
                            let h = harmonic_top_k(&t, w, None, 25, dir);
                            (found(&c), found(&h))
                        })
                    };
                    let one = run(1);
                    let exact = match w {
                        None => closeness_directed(&t, None, dir, true),
                        Some(w) => closeness_weighted_directed(&t, w, None, dir, true),
                    };
                    assert_eq!(one.0, ranked(&t, &exact, 25));
                    for threads in [2, 4, 7] {
                        assert_eq!(one, run(threads), "{shape} {dir:?} {threads}");
                    }
                }
            }
        }
    }
}
