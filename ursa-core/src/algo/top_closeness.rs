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
//! next three distances, and four before the search begins, when it costs
//! nothing: that rules out most nodes of a graph whose neighbourhoods overlap
//! little.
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
//! `O(n + m)` to bound every node, then the searches. At worst, where every
//! node's score is about the same until the last level, that is no better than
//! scoring every node.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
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
use crate::topology::{Direction, EdgeMask, Topology};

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
    /// The neighbours read: fewer, as the searches of a pass share them.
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
            let linked = Linked::of(topo, None);
            let edges = pass_edges(topo, None, dir);
            if compact.unwrap_or_else(|| copy_pays(&linked, edges)) {
                let graph = CompactAdjacency::of(topo, None, dir, &linked, edges);
                unweighted(
                    topo,
                    &graph,
                    |s| linked.nodes()[s as usize],
                    &reach,
                    bound,
                    &best,
                    &work,
                );
            } else {
                let graph = Whole {
                    topo,
                    mask: None,
                    dir,
                };
                unweighted(topo, &graph, |s| s, &reach, bound, &best, &work);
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
        let mut in_core = vec![false; count];
        in_core[largest] = true;
        let mut found = vec![largest];
        let mut core = 0u64;
        while let Some(c) = found.pop() {
            core += size(c);
            for &u in components.members(c) {
                topo.for_each_neighbor(u, dir, None, |v| {
                    let d = components.of[v as usize] as usize;
                    if !in_core[d] {
                        in_core[d] = true;
                        found.push(d);
                    }
                });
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
            if in_core[c] {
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

impl Bound {
    /// The most the score can be for a search at `at` that finds between
    /// `least` and `most` nodes in all, at most `near[i]` of them at distance
    /// `at.next + i`, and the rest beyond those. At least the rounded score,
    /// its margin included.
    fn upper<const N: usize>(self, at: Level, near: [i64; N], least: i64, most: i64) -> f64 {
        let least = least.max(at.reach);
        debug_assert!(least <= most);
        // Of the nodes to come if there are `r` in all, how many are at each
        // distance at the least: each as full as it can be, then the rest.
        let split = |r: i64| {
            let mut rest = r - at.reach;
            let full = near.into_iter().map(move |cap| {
                let here = rest.min(cap);
                rest -= here;
                (here, rest)
            });
            // The last distance also takes what is left, one farther.
            full.enumerate().flat_map(|(i, (here, rest))| {
                let beyond = if i + 1 == N { rest } else { 0 };
                [(at.next + i as i64, here), (at.next + N as i64, beyond)]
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
        for cap in near {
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

/// The breadth-first searches, [`BATCH`] at a time.
fn unweighted<G: PassGraph>(
    topo: &Topology,
    graph: &G,
    node: impl Fn(u32) -> u32 + Sync,
    reach: &Reach,
    bound: Bound,
    best: &Best,
    work: &Work,
) {
    let slots = graph.n_slots() as u32;
    let walks = Walks::of(graph, bound.dir);
    let mut candidates: Vec<Candidate> = (0..slots)
        .into_par_iter()
        .filter_map(|slot| {
            let v = node(slot);
            let (least, most) = (reach.least[v as usize], reach.most[v as usize]);
            if most == 0 {
                return None;
            }
            // Three steps from each neighbour.
            let mut four = 0i64;
            graph.for_each_neighbor(slot, |w| four += i64::from(walks.three[w as usize]));
            let of = |walks: &[u32]| i64::from(walks[slot as usize]);
            let near = [of(&walks.one), of(&walks.two), of(&walks.three), four];
            let start = Level {
                next: 1,
                ..Level::default()
            };
            Some(Candidate {
                upper: bound.upper(start, near, i64::from(least), i64::from(most)),
                id: topo.original_id(v),
                slot,
            })
        })
        .collect();
    sort(&mut candidates);
    let pool = ScratchPool::new();
    in_turn(|b| {
        let from = b * BATCH;
        let to = candidates.len().min(from + BATCH);
        // Those after the first that is ruled out have no higher bound, or the
        // same one and a later place.
        let batch = candidates.get(from..to).unwrap_or(&[]);
        let end = batch.iter().position(|c| best.beats(c.upper, c.id));
        let batch = &batch[..end.unwrap_or(batch.len())];
        if batch.is_empty() {
            return false;
        }
        let searches = batch.iter().map(|c| {
            let v = node(c.slot) as usize;
            Search {
                slot: c.slot,
                id: c.id,
                least: i64::from(reach.least[v]),
                most: i64::from(reach.most[v]),
            }
        });
        let searches: Vec<Search> = searches.collect();
        pool.with(
            || Scratch::new(graph.n_slots()),
            |sc| pass(graph, &walks, &searches, bound, best, work, sc),
        );
        true
    });
}

/// How many walks of one, two and three edges leave each node, which is at
/// least how many nodes are at those distances. No count is above the number of
/// nodes: more than that say nothing.
struct Walks {
    one: Vec<u32>,
    two: Vec<u32>,
    three: Vec<u32>,
}

impl Walks {
    /// Ignoring direction, walks that go straight back along the edge they came
    /// by are left out, as they reach nothing new.
    fn of<G: PassGraph>(graph: &G, dir: Direction) -> Walks {
        let n = graph.n_slots() as u64;
        let both = dir == Direction::Both;
        // From `v`, `next[w]` walks go on from each neighbour `w`, `back(v)` of
        // them through `v` again.
        let longer = |next: &[u32], back: &(dyn Fn(u32) -> u64 + Sync)| -> Vec<u32> {
            let count = |v: u32| {
                let back = if both { back(v) } else { 0 };
                let mut sum = 0u64;
                graph.for_each_neighbor(v, |w| {
                    let on = u64::from(next[w as usize]);
                    // A count cut to `n` may stand for more: take nothing off.
                    sum += if on < n { on.saturating_sub(back) } else { on };
                });
                sum.min(n) as u32
            };
            (0..n as u32).into_par_iter().map(count).collect()
        };
        let one: Vec<u32> = (0..n as u32)
            .into_par_iter()
            .map(|v| {
                let mut degree = 0;
                graph.for_each_neighbor(v, |_| degree += 1);
                degree
            })
            .collect();
        let two = longer(&one, &|_| 1);
        let three = longer(&two, &|v| u64::from(one[v as usize]).saturating_sub(1));
        Walks { one, two, three }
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
/// zero, and the lists empty, between passes.
struct Scratch {
    state: Vec<[u64; 2]>,
    frontier: Vec<(u32, u64)>,
    reached: Vec<u32>,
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
}

/// The breadth-first searches of a pass, level by level together, bit `i` of a
/// word for `searches[i]`: as `closeness_batch`, but that a search ends as soon
/// as it has found every node it can reach, or its bound rules it out.
fn pass<G: PassGraph>(
    graph: &G,
    walks: &Walks,
    searches: &[Search],
    bound: Bound,
    best: &Best,
    work: &Work,
    sc: &mut Scratch,
) {
    let Scratch {
        state,
        frontier,
        reached,
        touched,
    } = sc;
    debug_assert!(searches.len() <= BATCH);
    let degree = &walks.one;
    let mut going = 0u64;
    let mut near = [0u64; BATCH];
    for (i, s) in searches.iter().enumerate() {
        let bit = 1u64 << i;
        state[s.slot as usize][0] = bit;
        frontier.push((s.slot, bit));
        touched.push(s.slot);
        near[i] = u64::from(degree[s.slot as usize]);
        going |= bit;
    }
    let (mut search_edges, mut edges_read, mut completed) = (0u64, 0u64, 0u64);
    let mut at = [Level::default(); BATCH];
    let mut level = 1i64;
    while going != 0 {
        search_edges += each_bit(going).map(|i| near[i]).sum::<u64>();
        for &(v, word) in frontier.iter() {
            edges_read += u64::from(degree[v as usize]);
            graph.for_each_neighbor(v, |w| {
                let st = &mut state[w as usize];
                let new = word & !st[0];
                if new != 0 {
                    if st[1] == 0 {
                        reached.push(w);
                    }
                    st[1] |= new;
                }
            });
        }
        frontier.clear();
        for &w in reached.iter() {
            let st = &mut state[w as usize];
            let new = std::mem::take(&mut st[1]);
            if st[0] == 0 {
                touched.push(w);
            }
            st[0] |= new;
            frontier.push((w, new));
        }
        reached.clear();
        let mut found = [0u32; BATCH];
        count_bits(frontier, &mut found);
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
                let score = match bound.fold {
                    Fold::Harmonic => at.inverse,
                    fold => fold.closeness_of(at.reach as f64, at.sum as f64),
                };
                best.add(score, s.id);
                completed += 1;
                going &= !(1 << i);
            }
        }
        if going == 0 {
            break;
        }
        let sums = |walks: &[u32]| {
            let numbers = frontier.iter();
            sum_by_bit(numbers.map(|&(v, word)| (walks[v as usize], word & going)))
        };
        near = sums(degree);
        // At most so many nodes at each of the next three distances. Once the
        // first ones have room for all still to come, the others tell nothing
        // and are not added up.
        let mut room = [[i64::MAX; 3]; BATCH];
        for i in each_bit(going) {
            room[i][0] = near[i] as i64;
            if bound.dir == Direction::Both {
                // Each of these was found along an edge that is of no more use.
                room[i][0] -= i64::from(found[i]);
            }
        }
        for (step, walks) in [(1, &walks.two), (2, &walks.three)] {
            let short =
                |i: usize| room[i][..step].iter().sum::<i64>() < searches[i].most - at[i].reach;
            if !each_bit(going).any(short) {
                break;
            }
            let sums = sums(walks);
            for i in each_bit(going) {
                room[i][step] = sums[i] as i64;
            }
        }
        for i in each_bit(going) {
            let s = &searches[i];
            if best.beats(bound.upper(at[i], room[i], s.least, s.most), s.id) {
                going &= !(1 << i);
            }
        }
        if going != before {
            frontier.retain_mut(|(_, word)| {
                *word &= going;
                *word != 0
            });
        }
        level += 1;
    }
    frontier.clear();
    for &w in touched.iter() {
        state[w as usize][0] = 0;
    }
    touched.clear();
    work.searched.fetch_add(searches.len() as u64, Relaxed);
    work.completed.fetch_add(completed, Relaxed);
    work.search_edges.fetch_add(search_edges, Relaxed);
    work.edges_read.fetch_add(edges_read, Relaxed);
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
/// 64 counters held as bit planes, as in `count_bits`: a number adds its word
/// once for each of its own bits.
fn sum_by_bit(numbers: impl Iterator<Item = (u32, u64)>) -> [u64; BATCH] {
    let mut planes = [0u64; 64];
    for (number, word) in numbers {
        for j in each_bit(u64::from(number)) {
            let (mut j, mut carry) = (j, word);
            while carry != 0 {
                let p = planes[j];
                planes[j] = p ^ carry;
                carry &= p;
                j += 1;
            }
        }
    }
    let mut sums = [0u64; BATCH];
    for (j, &plane) in planes.iter().enumerate() {
        for i in each_bit(plane) {
            sums[i] += 1 << j;
        }
    }
    sums
}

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
                let walks = Walks::of(&graph, dir);
                let reach = Reach::of(&t, dir);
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
                            let near = [sum(&walks.one) - back, sum(&walks.two), sum(&walks.three)];
                            let what = format!("{round} {fold:?} {dir:?} {v} at {level}");
                            for near in [near, [near[0], i64::MAX, i64::MAX]] {
                                let upper = bound.upper(at, near, ends[0], ends[1]);
                                assert!(upper >= exact, "{what}: {upper} < {exact}");
                            }
                        }
                    }
                }
            }
        }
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
