//! Random walks over the CSR — the stochastic member of the frontier family.
//!
//! For each start node, `walks_per_node` independent walks each take up to `steps`
//! hops, by default choosing a uniform-random out-neighbour at every step
//! ([`WalkOptions`] and a weight per edge change how, URSA-195). The output is a
//! flat `(walk_id, step, node)` triple stream, ready to feed node2vec-style
//! embedding pipelines. A walk that reaches a node with no out-neighbour stops
//! early (its last emitted step is a dead end).
//!
//! Determinism (spec §Determinism): each walk draws from a stream of its own,
//! the ChaCha stream numbered by its `walk_id` under the one seed, so a given
//! `seed` reproduces the exact same walks on any machine and any thread count,
//! and the walks are taken in parallel (URSA-44). `seed = None` uses a fixed
//! default, so an unseeded run is reproducible too.
//!
//! A step in proportion to the weights reads each node's running total of them
//! by a search from where the draw would land were the weights alike.
//! node2vec's second-order bias is rejection sampling: a step drawn as if there
//! were no bias is kept with probability in proportion to its bias, so no table
//! per edge is needed, and the step back, whose bias can be any number of times
//! the others', is drawn apart ([`Choices::draw_biased`]).
//!
//! What a step reads beside the graph (the totals, the neighbours in ascending
//! order, or decoded, or those a mask keeps) is gathered per node, the first
//! time a walk needs it, and kept for the call (URSA-203, [`Side`]): a few
//! walks on a large graph pay for the nodes they reach, and many decode or
//! sort a hub once. An unweighted step in the plain layout is drawn from the
//! node's own slots, which are sorted into a list only once they have been
//! looked through often. The lists are dropped before the rows are built, so
//! they rarely add to the call's peak memory.

use std::sync::atomic::{AtomicU32, Ordering};

use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;

use super::rng::DEFAULT_SEED;
use crate::parallel::*;
use crate::topology::{Adjacency, Direction, EdgeMask, Topology};

/// A flat column-oriented walk table; the three vectors are row-aligned. `node`
/// holds dense `u32` indices — translation to user ids happens at the Arrow
/// boundary in `ursa-engine`.
pub struct Walks {
    pub walk_id: Vec<i64>,
    pub step: Vec<i64>,
    pub node: Vec<u32>,
}

/// Generate random walks (following out-edges) from each start node. Out-of-range
/// start ids are skipped. `walk_id` numbers the walks `0..` in generation order
/// (all `walks_per_node` walks of the first start, then the next start, …).
pub fn random_walk(
    topo: &Topology,
    starts: &[u32],
    steps: u32,
    walks_per_node: u32,
    seed: Option<u64>,
) -> Walks {
    random_walk_masked(topo, None, starts, steps, walks_per_node, seed)
}

/// [`random_walk`] over the subgraph view `mask` (`None`: the whole graph): each
/// step picks uniformly among the kept out-edges, and a node with none is a dead
/// end.
pub fn random_walk_masked(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    starts: &[u32],
    steps: u32,
    walks_per_node: u32,
    seed: Option<u64>,
) -> Walks {
    let options = WalkOptions::default();
    random_walk_with(
        topo,
        mask,
        None,
        starts,
        steps,
        walks_per_node,
        seed,
        options,
    )
}

/// How a walk steps; the default is [`random_walk`]'s, a uniform choice among
/// the out-edges.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WalkOptions {
    /// The edges a walk steps along: out-edges, in-edges, or both. With `Both`
    /// every edge row can be taken from either end, so two nodes joined each
    /// way are joined by two rows, and a self-loop counts twice at its node.
    pub direction: Direction,
    /// node2vec's p, above 0: stepping back to the previous node weighs `1/p`.
    pub return_factor: f64,
    /// node2vec's q, above 0: stepping to a node that is neither the previous
    /// one nor a neighbour of it (one it has an edge to, read in `direction`)
    /// weighs `1/q`.
    pub in_out_factor: f64,
    /// The probability, in `[0, 1)`, that a step jumps back to the walk's
    /// start instead of following an edge. The step after a jump has no
    /// previous node.
    pub restart: f64,
}

impl Default for WalkOptions {
    fn default() -> Self {
        WalkOptions {
            direction: Direction::Out,
            return_factor: 1.0,
            in_out_factor: 1.0,
            restart: 0.0,
        }
    }
}

/// How many steps drawn without the second-order bias may be refused before
/// one is drawn from the exact distribution, whose cost is a pass over the
/// shorter of two nodes' lists, `shorter` long. A neighbour of the pass, which
/// is looked up in the other list, costs about what a try does, so a step
/// costs at most about twice the cheaper of the two ways.
fn tries_before(shorter: usize) -> usize {
    16 + shorter
}

/// A compressed segment this long is gathered into a list, if the walks take
/// enough steps, where an unbiased step would decode it up to its pick.
const LONG_SEGMENT: u32 = 64;

/// The second-order bias of a step, by where it leads, each relative to the
/// larger of `near` and `far`: so those two are probabilities of keeping a
/// step, and `back` can be above 1.
#[derive(Clone, Copy)]
struct Bias {
    back: f64,
    near: f64,
    far: f64,
}

impl Bias {
    /// `None` for a first-order walk.
    fn of(p: f64, q: f64) -> Option<Bias> {
        let least = q.min(1.0);
        (p != 1.0 || q != 1.0).then_some(Bias {
            // Finite, and so its product with any share of a node's weight.
            back: (least / p).min(1e300),
            near: least,
            far: least / q,
        })
    }
}

/// An array that comes zeroed from the allocator, so that only the pages
/// written take memory, and that threads write apart: see [`Side::list`].
struct Slab<T>(*mut [T]);

// SAFETY: a `Slab` owns its array; what threads do with it is up to the
// callers of `get` and `write`.
unsafe impl<T: Send> Send for Slab<T> {}
// SAFETY: as above.
unsafe impl<T: Send + Sync> Sync for Slab<T> {}

impl<T: Copy> Slab<T> {
    fn new(zeroed: Vec<T>) -> Self {
        Slab(Box::into_raw(zeroed.into_boxed_slice()))
    }

    /// The items from `at` on, `len` of them.
    ///
    /// # Safety
    ///
    /// They are inside the array, and no thread writes them while the slice
    /// is held.
    #[inline(always)]
    unsafe fn get(&self, at: usize, len: usize) -> &[T] {
        debug_assert!(at + len <= self.0.len());
        std::slice::from_raw_parts(self.0.cast::<T>().add(at), len)
    }

    /// Write `items` from `at` on.
    ///
    /// # Safety
    ///
    /// They fit inside the array, and no other thread reads or writes their
    /// places meanwhile.
    unsafe fn write(&self, at: usize, items: &[T]) {
        debug_assert!(at + items.len() <= self.0.len());
        std::ptr::copy_nonoverlapping(items.as_ptr(), self.0.cast::<T>().add(at), items.len());
    }
}

impl<T> Drop for Slab<T> {
    fn drop(&mut self) {
        // SAFETY: from `Box::into_raw` in `new`, and freed only here.
        drop(unsafe { Box::from_raw(self.0) });
    }
}

/// The nodes one step from a node along one [`Side`], a node once per edge,
/// with the running total of the edges' weights if the walks are weighted.
#[derive(Clone, Copy, Default)]
struct List<'a> {
    nodes: &'a [u32],
    running: Option<&'a [f64]>,
}

impl List<'_> {
    /// The weight of the edges `lo..hi`, each 1 if they have none.
    #[inline(always)]
    fn weight(&self, lo: usize, hi: usize) -> f64 {
        match self.running {
            None => (hi - lo) as f64,
            Some(_) if lo == hi => 0.0,
            Some(r) => r[hi - 1] - if lo == 0 { 0.0 } else { r[lo - 1] },
        }
    }

    #[inline(always)]
    fn total(&self) -> f64 {
        self.weight(0, self.nodes.len())
    }

    /// The edges to `v`, in a list in ascending order.
    #[inline(always)]
    fn edges_to(&self, v: u32) -> (usize, usize) {
        let lo = self.nodes.partition_point(|&x| x < v);
        let same = self.nodes[lo..].iter().take_while(|&&x| x == v).count();
        (lo, lo + same)
    }

    /// The node a draw `x` in `[0, weight(lo, hi))` over the edges `lo..hi`
    /// lands on. Their weight must be above 0.
    fn at(&self, lo: usize, hi: usize, x: f64) -> u32 {
        self.nodes[match self.running {
            None => lo + (x as usize).min(hi - lo - 1),
            Some(r) => {
                let before = if lo == 0 { 0.0 } else { r[lo - 1] };
                lo + slot_at(&r[lo..hi], before + x)
            }
        }]
    }
}

/// The nodes one step from a node, to look a node up in: in ascending order,
/// or in slot order and without weights, to be read through.
#[derive(Clone, Copy)]
struct Look<'a> {
    list: List<'a>,
    sorted: bool,
}

impl Look<'_> {
    const NOTHING: Look<'static> = Look {
        list: List {
            nodes: &[],
            running: None,
        },
        sorted: true,
    };

    #[inline(always)]
    fn has(&self, v: u32) -> bool {
        match self.sorted {
            true => self.list.nodes.binary_search(&v).is_ok(),
            false => self.list.nodes.contains(&v),
        }
    }

    /// The weight of the edges to `v`.
    #[inline(always)]
    fn weight_to(&self, v: u32) -> f64 {
        if !self.sorted {
            return self.list.nodes.iter().filter(|&&x| x == v).count() as f64;
        }
        let (lo, hi) = self.list.edges_to(v);
        self.list.weight(lo, hi)
    }
}

/// A worker's buffers for one [`List`] that is not kept.
#[derive(Default)]
struct Gathered {
    nodes: Vec<u32>,
    running: Vec<f64>,
    /// Neighbours with their weights, to sort.
    pairs: Vec<(u32, f64)>,
}

impl Gathered {
    const fn new() -> Gathered {
        Gathered {
            nodes: Vec::new(),
            running: Vec::new(),
            pairs: Vec::new(),
        }
    }
}

/// One adjacency the walks step along, and the lists of the nodes they have
/// reached: what is gathered for a call is gathered for those nodes alone, the
/// first time a walk needs it (URSA-203).
struct Side<'a> {
    adj: &'a Adjacency,
    mask: Option<&'a EdgeMask>,
    /// Per edge row, and what to scale them by ([`scale_of`]).
    weights: Option<(&'a [f64], f64)>,
    /// Whether the lists are in ascending order; in slot order otherwise.
    sorted: bool,
    /// `None` when every list is the adjacency's own segment.
    lists: Option<Lists>,
    /// The lists in slot order, to draw a step from when these are in another:
    /// with no mask and no weights that is the adjacency itself, so a step
    /// needs no list, and with a mask the walks are still those of the graph
    /// of the kept edges.
    in_slots: Option<Box<Side<'a>>>,
}

/// The lists gathered, each in its node's slots.
struct Lists {
    /// Per node: [`Lists::NONE`], [`Lists::BUSY`], [`Lists::OWN`], the list's
    /// length plus [`Lists::LEN`], or, with no list yet, the times the node's
    /// slots were read through instead plus [`Lists::LOOKED`].
    state: Vec<AtomicU32>,
    nodes: Slab<u32>,
    running: Slab<f64>,
}

impl Lists {
    const NONE: u32 = 0;
    /// A thread is writing the list.
    const BUSY: u32 = 1;
    /// The nodes are the adjacency's own segment; only the totals are here.
    const OWN: u32 = 2;
    const LEN: u32 = 3;
    const LOOKED: u32 = u32::MAX - LOOKS;

    /// Whether `state` is that of a list that can be read.
    #[inline(always)]
    fn is_kept(state: u32) -> bool {
        (Self::OWN..Self::LOOKED).contains(&state)
    }
}

/// A segment this short is read through to look a node up, in or out of order.
const SHORT_SEGMENT: usize = 64;

/// How many steps look nodes up in a longer segment that is out of order
/// before it is sorted, which costs about as much as that many passes over it:
/// a few walks then sort nothing (URSA-203).
const LOOKS: u32 = 32;

impl Lists {
    /// Count one more look at `u`'s slots, `nodes`: `true` if they are still
    /// to be read through, `false` if [`Side::list`] is to be used. Which of
    /// the two depends on the other threads, and no walk on which.
    #[inline(always)]
    fn keep_reading(&self, u: u32, nodes: &[u32]) -> bool {
        let state = &self.state[u as usize];
        let seen = state.load(Ordering::Relaxed);
        let next = match seen {
            // In order already: `Side::list` finds so at once.
            Self::NONE if nodes.is_sorted() => return false,
            Self::NONE => Self::LOOKED,
            Self::BUSY => return true,
            u32::MAX => return false,
            _ if Self::is_kept(seen) => return false,
            _ => seen + 1,
        };
        // Lost to another thread's: a look not counted.
        let relaxed = Ordering::Relaxed;
        let _ = state.compare_exchange(seen, next, relaxed, relaxed);
        true
    }
}

impl<'a> Side<'a> {
    fn new(
        adj: &'a Adjacency,
        mask: Option<&'a EdgeMask>,
        weights: Option<(&'a [f64], f64)>,
        sorted: bool,
    ) -> Side<'a> {
        // Lists are gathered by edge row: build the rows before the loop, not
        // inside a worker.
        if mask.is_some() || weights.is_some() {
            let _ = &adj.edge_ids[..];
        }
        let slots = adj.n_slots();
        let copies = sorted || mask.is_some() || adj.is_packed();
        let lists = (copies || weights.is_some()).then(|| Lists {
            state: zeroed_atomics(adj.offsets.len() - 1),
            nodes: Slab::new(vec![0; if copies { slots } else { 0 }]),
            running: Slab::new(vec![0.0; if weights.is_some() { slots } else { 0 }]),
        });
        Side {
            adj,
            mask,
            weights,
            sorted,
            lists,
            // A compressed segment is in ascending order as it is. A weighted
            // step is drawn from the totals, which only one order has.
            in_slots: (sorted && weights.is_none() && !adj.is_packed())
                .then(|| Box::new(Side::new(adj, mask, None, false))),
        }
    }

    /// The nodes one step from `u` along the edges the mask keeps, gathered
    /// and kept if no walk has needed them before.
    #[inline(always)]
    fn list<'b>(&'b self, u: u32, buf: &'b mut Gathered) -> List<'b> {
        let Some(lists) = &self.lists else {
            return List {
                nodes: self.adj.plain_neighbors(u),
                running: None,
            };
        };
        let state = lists.state[u as usize].load(Ordering::Acquire);
        if !Lists::is_kept(state) {
            return self.gather(lists, u, buf);
        }
        let at = self.adj.offsets[u as usize] as usize;
        // SAFETY: the state was read with `Acquire` after the thread that
        // wrote the list stored it with `Release`, and a list is written
        // once, before its state; it lies in `u`'s slots, so no other list's
        // writer touches it.
        unsafe {
            let nodes = match state {
                Lists::OWN => self.adj.plain_neighbors(u),
                _ => lists.nodes.get(at, (state - Lists::LEN) as usize),
            };
            List {
                nodes,
                running: self.weights.map(|_| lists.running.get(at, nodes.len())),
            }
        }
    }

    /// The nodes one step from `u`, to draw a step without a bias from.
    #[inline(always)]
    fn choices<'b>(&'b self, u: u32, buf: &'b mut Gathered) -> List<'b> {
        self.in_slots.as_deref().unwrap_or(self).list(u, buf)
    }

    /// The nodes one step from `u`, to look nodes up in: [`Side::list`], or
    /// `u`'s own slots while those are few or are not looked at often.
    #[inline(always)]
    fn look<'b>(&'b self, u: u32, buf: &'b mut Gathered) -> Look<'b> {
        if let (None, Some(_), Some(lists)) = (self.mask, &self.in_slots, &self.lists) {
            let nodes = self.adj.plain_neighbors(u);
            if nodes.len() <= SHORT_SEGMENT || lists.keep_reading(u, nodes) {
                let list = List {
                    nodes,
                    running: None,
                };
                return Look {
                    list,
                    sorted: false,
                };
            }
        }
        Look {
            list: self.list(u, buf),
            sorted: true,
        }
    }

    /// Gather `u`'s list into `buf`, and keep it unless another thread is
    /// keeping it: that one is not waited for.
    #[inline(never)]
    fn gather<'b>(&'b self, lists: &Lists, u: u32, buf: &'b mut Gathered) -> List<'b> {
        let own = self.gather_into(u, buf);
        let nodes = match own {
            true => self.adj.plain_neighbors(u),
            false => &buf.nodes[..],
        };
        let state = &lists.state[u as usize];
        // A length that has no state is not kept (none has: a segment's slots
        // are far fewer).
        let done = match own {
            true => Some(Lists::OWN),
            false => u32::try_from(nodes.len())
                .ok()
                .and_then(|n| n.checked_add(Lists::LEN)),
        };
        let done = done.filter(|&s| Lists::is_kept(s));
        let relaxed = Ordering::Relaxed;
        let seen = state.load(relaxed);
        let free = seen == Lists::NONE || seen >= Lists::LOOKED;
        if let (Some(done), true) = (done, free) {
            let taken = state.compare_exchange(seen, Lists::BUSY, relaxed, relaxed);
            if taken.is_ok() {
                let at = self.adj.offsets[u as usize] as usize;
                // SAFETY: a list is no longer than its node's slots, which are
                // inside the arrays; only the thread that took the state from
                // no list to `BUSY` writes them, and none reads them before
                // the state says they are done.
                unsafe {
                    if !own {
                        lists.nodes.write(at, nodes);
                    }
                    if self.weights.is_some() {
                        lists.running.write(at, &buf.running);
                    }
                }
                state.store(done, Ordering::Release);
            }
        }
        List {
            nodes,
            running: self.weights.map(|_| &buf.running[..]),
        }
    }

    /// `u`'s list, in `buf`; `true` if its nodes are not, being the
    /// adjacency's own segment.
    fn gather_into(&self, u: u32, buf: &mut Gathered) -> bool {
        let Gathered {
            nodes,
            running,
            pairs,
        } = buf;
        nodes.clear();
        running.clear();
        let own = self.mask.is_none()
            && !self.adj.is_packed()
            && (!self.sorted || self.adj.plain_neighbors(u).is_sorted());
        let keep = |e: u32| self.mask.is_none_or(|m| m.keep(e));
        let Some((weights, scale)) = self.weights else {
            if !own {
                match self.mask {
                    None => self.adj.for_each_neighbor(u, |v| nodes.push(v)),
                    Some(m) => self.adj.for_each_neighbor_row(u, |v, e| {
                        if m.keep(e) {
                            nodes.push(v);
                        }
                    }),
                }
                if self.sorted && !nodes.is_sorted() {
                    nodes.sort_unstable();
                }
            }
            return own;
        };
        let mut total = 0.0;
        let mut add = |w: f64| {
            total += w * scale;
            running.push(total);
        };
        if own {
            for &e in self.adj.edge_ids(u) {
                add(weights[e as usize]);
            }
            return true;
        }
        pairs.clear();
        self.adj.for_each_neighbor_row(u, |v, e| {
            if keep(e) {
                pairs.push((v, weights[e as usize]));
            }
        });
        if self.sorted {
            // Stable: parallel edges stay in slot order.
            pairs.sort_by_key(|&(v, _)| v);
        }
        for &(v, w) in pairs.iter() {
            nodes.push(v);
            add(w);
        }
        false
    }
}

/// `n` zeros, which take memory once written, as [`Slab`]'s.
fn zeroed_atomics(n: usize) -> Vec<AtomicU32> {
    let mut zeros = std::mem::ManuallyDrop::new(vec![0u32; n]);
    // SAFETY: an `AtomicU32` has the size, alignment and bit validity of a
    // `u32`; the parts are those of a vector that is not used or dropped.
    unsafe { Vec::from_raw_parts(zeros.as_mut_ptr().cast(), zeros.len(), zeros.capacity()) }
}

/// What to scale the weights by so that no node's total overflows: 1 unless
/// they are very large.
fn scale_of(weights: &[f64]) -> f64 {
    let max: Vec<f64> = weights
        .par_chunks(1 << 16)
        .map(|c| c.iter().copied().fold(0.0, f64::max))
        .collect();
    let max = max.into_iter().fold(0.0, f64::max);
    match (max * 2.0 * weights.len() as f64).is_finite() {
        true => 1.0,
        false => 1.0 / max,
    }
}

/// The slot a draw `x` in `[0, total)` lands on, given a node's running totals:
/// never one of weight 0. The total must be above 0.
fn slot_at(running: &[f64], x: f64) -> usize {
    let k = running.partition_point(|&t| t <= x);
    if k < running.len() {
        return k;
    }
    // Rounding took `x` to the total: the last slot with a weight.
    let total = running[running.len() - 1];
    running.partition_point(|&t| t < total)
}

/// [`slot_at`] in the running totals of a whole list, from where `x` would be
/// if the weights were all alike: near it, in most lists, so few of a long
/// list's totals are read.
#[inline(always)]
fn slot_near(running: &[f64], x: f64) -> usize {
    let n = running.len();
    let guess = ((x / running[n - 1] * n as f64) as usize).min(n - 1);
    // The slot is in `lo..=hi`: the totals before `lo` are at most `x`, and
    // that of `hi` is above it, if `hi` is a slot.
    let (mut lo, mut hi) = (0, n);
    let mut reach = 4;
    if running[guess] > x {
        hi = guess;
        while hi > 0 {
            let at = hi.saturating_sub(reach);
            if running[at] <= x {
                lo = at + 1;
                break;
            }
            hi = at;
            reach *= 4;
        }
    } else {
        lo = guess + 1;
        while lo < n {
            let at = (lo + reach).min(n - 1);
            if running[at] > x {
                hi = at;
                break;
            }
            lo = at + 1;
            reach *= 4;
        }
    }
    match lo + running[lo..hi].partition_point(|&t| t <= x) {
        k if k < n => k,
        _ => slot_at(running, x),
    }
}

/// The steps a walk can take from one node: a list per [`Side`] (the second
/// empty for one side).
#[derive(Clone, Copy)]
struct Choices<'a>([List<'a>; 2]);

impl<'a> Choices<'a> {
    /// One step, by weight; `None` at a dead end.
    #[inline(always)]
    fn draw(&self, rng: &mut ChaCha8Rng) -> Option<u32> {
        let [a, b] = &self.0;
        let (Some(ra), rb) = (a.running, b.running.unwrap_or(&[])) else {
            let (na, nb) = (a.nodes.len(), b.nodes.len());
            let k = pick(rng, na + nb)?;
            return Some(if k < na { a.nodes[k] } else { b.nodes[k - na] });
        };
        let (ta, tb) = (a.total(), b.total());
        if ta + tb <= 0.0 {
            return None;
        }
        let x = rng.gen::<f64>() * (ta + tb);
        Some(if x < ta || tb == 0.0 {
            a.nodes[slot_near(ra, x)]
        } else {
            b.nodes[slot_near(rb, x - ta)]
        })
    }

    /// One step from a node the walk reached from `previous`, by weight times
    /// `bias`; `None` at a dead end. `to_look` is this node's lists, and
    /// `reached` those of the nodes one step from `previous`, to look nodes
    /// up in; `exact` is [`Self::draw_exact`].
    ///
    /// The step back is drawn apart (KnightKing's outlier): it is one node,
    /// so what its bias has above the others' is a share of the whole that is
    /// known at once, however large, and is taken first. The rest is
    /// rejection sampling below the larger of the other two biases, where
    /// most steps are kept, unless that is a bias few steps have. So after
    /// `tries` refusals one step is drawn exactly, which leaves the
    /// distribution as it is and bounds the time.
    #[allow(clippy::too_many_arguments)]
    fn draw_biased(
        &self,
        rng: &mut ChaCha8Rng,
        bias: Bias,
        previous: u32,
        to_look: impl FnOnce() -> [Look<'a>; 2],
        reached: [Look; 2],
        tries: Option<usize>,
        exact: impl FnOnce(&mut ChaCha8Rng) -> Option<u32>,
    ) -> Option<u32> {
        let is_near = |v: u32| reached.iter().any(|r| r.has(v));
        let under = bias.back.min(1.0);
        let least = under.min(bias.near).min(bias.far);
        // What the step back weighs above the rest, over their weight.
        let mut above = 0.0;
        if bias.back > 1.0 {
            let total: f64 = self.0.iter().map(List::total).sum();
            if total > 0.0 {
                let back: f64 = to_look().iter().map(|l| l.weight_to(previous)).sum();
                above = back / total * (bias.back - 1.0);
            }
        }
        let tries = tries.unwrap_or_else(|| {
            let here = self.0[0].nodes.len() + self.0[1].nodes.len();
            let there = reached[0].list.nodes.len() + reached[1].list.nodes.len();
            tries_before(here.min(there))
        });
        for _ in 0..tries {
            if above > 0.0 && rng.gen::<f64>() * (1.0 + above) < above {
                return Some(previous);
            }
            let v = self.draw(rng)?;
            let x = rng.gen::<f64>();
            // Below the least bias, no need to look up which it is.
            let keep = x < least
                || x < match () {
                    _ if v == previous => under,
                    _ if is_near(v) => bias.near,
                    _ => bias.far,
                };
            if keep {
                return Some(v);
            }
        }
        exact(rng)
    }

    /// [`Self::draw_biased`] in one draw, the lists and `reached` being in
    /// ascending order. The nodes with another bias than
    /// `far` cut each list into runs of edges of one bias; the draw falls in
    /// a run, then on an edge of it. They are found from the shorter side: by
    /// looking each neighbour up among `reached`, or each of those among the
    /// neighbours.
    #[inline(never)]
    fn draw_exact(
        &self,
        rng: &mut ChaCha8Rng,
        bias: Bias,
        previous: u32,
        reached: [&[u32]; 2],
    ) -> Option<u32> {
        let whole: f64 = self.0.iter().map(List::total).sum();
        if whole <= 0.0 {
            return None;
        }
        // Each run: its list, its edges, its bias; and their running total.
        let mut runs: Vec<(&List, usize, usize, f64)> = Vec::new();
        let mut running: Vec<f64> = Vec::new();
        let mut total = 0.0;
        for list in &self.0 {
            let mut add = |lo: usize, hi: usize, bias: f64| {
                let weight = list.weight(lo, hi) / whole * bias;
                if weight > 0.0 {
                    total += weight;
                    runs.push((list, lo, hi, bias));
                    running.push(total);
                }
            };
            // The edges before `done` are in a run.
            let mut done = 0;
            let mut other = |lo: usize, hi: usize, v: u32| {
                add(done, lo, bias.far);
                let own = if v == previous { bias.back } else { bias.near };
                add(lo, hi, own);
                done = hi;
            };
            let nodes = list.nodes;
            if nodes.len() <= reached[0].len() + reached[1].len() {
                let (mut lo, mut at) = (0, [0; 2]);
                while lo < nodes.len() {
                    let v = nodes[lo];
                    let hi = lo + nodes[lo..].iter().take_while(|&&x| x == v).count();
                    let mut near = false;
                    for (r, at) in reached.iter().zip(&mut at) {
                        *at = seek(r, *at, v);
                        near |= r.get(*at) == Some(&v);
                    }
                    if v == previous || near {
                        other(lo, hi, v);
                    }
                    lo = hi;
                }
            } else {
                // The three ascending lists of nodes that are not far, as one.
                let mut rest = [reached[0], reached[1], &[previous][..]];
                let mut from = 0;
                while let Some(v) = rest.iter().filter_map(|r| r.first().copied()).min() {
                    for r in rest.iter_mut() {
                        *r = &r[r.iter().take_while(|&&x| x == v).count()..];
                    }
                    let lo = seek(nodes, from, v);
                    let hi = lo + nodes[lo..].iter().take_while(|&&x| x == v).count();
                    if lo < hi {
                        other(lo, hi, v);
                    }
                    from = hi;
                }
            }
            add(done, nodes.len(), bias.far);
        }
        if total <= 0.0 {
            // Every step's bias is too small for a float beside the largest,
            // which only steps of one kind can have: they weigh the same.
            return self.draw(rng);
        }
        let x = rng.gen::<f64>() * total;
        let k = slot_at(&running, x);
        let (list, lo, hi, bias) = runs[k];
        let before = if k == 0 { 0.0 } else { running[k - 1] };
        Some(list.at(lo, hi, (x - before) / bias * whole))
    }
}

/// [`Side::look`] on each side.
#[inline(always)]
fn looks<'b>(
    first: &'b Side,
    second: Option<&'b Side>,
    u: u32,
    [a, b]: &'b mut [Gathered; 2],
) -> [Look<'b>; 2] {
    let b = second.map_or(Look::NOTHING, |s| s.look(u, b));
    [first.look(u, a), b]
}

/// [`Choices::draw_exact`] at `u`, from the lists in ascending order.
#[inline(never)]
fn draw_exact(
    rng: &mut ChaCha8Rng,
    bias: Bias,
    first: &Side,
    second: Option<&Side>,
    u: u32,
    previous: u32,
) -> Option<u32> {
    // Nothing is allocated for lists that are kept.
    let [mut a, mut b, mut c, mut d] = [const { Gathered::new() }; 4];
    let here = [
        first.list(u, &mut a),
        second.map_or(List::default(), |s| s.list(u, &mut b)),
    ];
    let reached = [
        first.list(previous, &mut c).nodes,
        second.map_or(&[][..], |s| s.list(previous, &mut d).nodes),
    ];
    Choices(here).draw_exact(rng, bias, previous, reached)
}

/// The first place from `from` on in the ascending `list` whose value is at
/// least `v`: near `from`, few values are read.
#[inline]
fn seek(list: &[u32], from: usize, v: u32) -> usize {
    let rest = &list[from..];
    let mut reach = 1;
    while reach < rest.len() && rest[reach - 1] < v {
        reach *= 2;
    }
    let lo = reach / 2;
    let hi = reach.min(rest.len());
    from + lo + rest[lo..hi].partition_point(|&x| x < v)
}

/// One of `n`, each as likely; `None` of none.
#[inline(always)]
fn pick(rng: &mut ChaCha8Rng, n: usize) -> Option<usize> {
    // Sampled as a u64, not a usize: `gen_range` over usize draws 64 bits on
    // 64-bit targets and 32 on wasm32, so the same seed would walk differently
    // in the browser.
    (n > 0).then(|| rng.gen_range(0..n as u64) as usize)
}

/// A worker's buffers, for the lists that have to be gathered.
#[derive(Default)]
struct Scratch {
    here: [Gathered; 2],
    look: [Gathered; 2],
    before: [Gathered; 2],
}

/// [`random_walk_masked`], stepping as `options` says, and with `weights` (one
/// finite, non-negative number per edge row) in proportion to them: parallel
/// rows add up, an edge of weight 0 is never taken, and a node whose edges all
/// weigh 0 is a dead end. An edge of weight 0 still makes its ends neighbours
/// for `in_out_factor`.
///
/// A restart is a step like any other, whose node is the walk's start. It is
/// drawn before an edge is, so a walk at a dead end stops there unless that
/// step restarts.
///
/// # Panics
///
/// If `weights` is not one per edge.
#[allow(clippy::too_many_arguments)]
pub fn random_walk_with(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    weights: Option<&[f64]>,
    starts: &[u32],
    steps: u32,
    walks_per_node: u32,
    seed: Option<u64>,
    options: WalkOptions,
) -> Walks {
    walks_trying(
        topo,
        mask,
        weights,
        starts,
        steps,
        walks_per_node,
        seed,
        options,
        None,
    )
}

/// [`random_walk_with`]; the tests set `tries` ([`Choices::draw_biased`]).
#[allow(clippy::too_many_arguments)]
fn walks_trying(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    weights: Option<&[f64]>,
    starts: &[u32],
    steps: u32,
    walks_per_node: u32,
    seed: Option<u64>,
    options: WalkOptions,
    tries: Option<usize>,
) -> Walks {
    if let Some(w) = weights {
        assert_eq!(w.len(), topo.n_edges(), "one weight per edge");
    }
    let bias = Bias::of(options.return_factor, options.in_out_factor);
    let n = topo.n_nodes();
    let seed = seed.unwrap_or(DEFAULT_SEED);
    let starts: Vec<u32> = starts
        .iter()
        .copied()
        .filter(|&s| (s as usize) < n)
        .collect();
    let per_start = walks_per_node as usize;
    let walks = starts.len() * per_start;

    let weights = weights.map(|w| (w, scale_of(w)));
    let side = |adj, sorted| Side::new(adj, mask, weights, sorted || bias.is_some());
    // The order of a list is part of which walk a seed names. A weighted walk
    // against the edges a mask keeps reads them as a transpose of those edges
    // has them, in ascending order.
    let sorted_in = mask.is_some() && weights.is_some();
    let (first, second) = match options.direction {
        Direction::Out => (side(topo.out(), false), None),
        Direction::In => (side(topo.incoming(), sorted_in), None),
        Direction::Both => (
            side(topo.out(), false),
            Some(side(topo.incoming(), sorted_in)),
        ),
    };
    // A step along any edge at all needs no list: the neighbours are counted,
    // and the pick alone is read. In a long compressed segment that is a
    // decode up to it, so there a list is used after all when the lists of the
    // whole graph (4 bytes a slot) would take no more memory than the walks'
    // own rows (20 bytes a step).
    let any_edge = mask.is_none() && weights.is_none();
    let slots = first.adj.n_slots() + second.as_ref().map_or(0, |s| s.adj.n_slots());
    let many = walks.saturating_mul(steps as usize).saturating_mul(5) >= slots;
    let decode_up_to = match first.adj.is_packed() && many {
        true => LONG_SEGMENT,
        false => u32::MAX,
    };
    let nth = |s: &Side, u: u32, k: usize, buf: &mut Gathered| match s.adj.degree(u) {
        d if d < decode_up_to => s.adj.nth_neighbor(u, k),
        _ => s.list(u, buf).nodes.get(k).copied(),
    };

    // The nodes of walk `id`, its start first, appended to `nodes`.
    let walk = |id: usize, nodes: &mut Vec<u32>, scratch: &mut Scratch| {
        let mut rng = ChaCha8Rng::seed_from_u64(seed);
        rng.set_stream(id as u64);
        let start = starts[id / per_start];
        let mut cur = start;
        let mut previous = None;
        nodes.push(cur);
        for _ in 0..steps {
            if options.restart > 0.0 && rng.gen::<f64>() < options.restart {
                (cur, previous) = (start, None);
                nodes.push(cur);
                continue;
            }
            let [here, there] = &mut scratch.here;
            let next = if any_edge && bias.is_none() {
                let a = first.adj.degree(cur) as usize;
                let b = second.as_ref().map_or(0, |s| s.adj.degree(cur) as usize);
                pick(&mut rng, a + b).and_then(|k| match &second {
                    Some(s) if k >= a => nth(s, cur, k - a, there),
                    _ => nth(&first, cur, k, here),
                })
            } else {
                let choices = Choices([
                    first.choices(cur, here),
                    second
                        .as_ref()
                        .map_or(List::default(), |s| s.choices(cur, there)),
                ]);
                match bias.zip(previous) {
                    None => choices.draw(&mut rng),
                    Some((bias, previous)) => {
                        let second = second.as_ref();
                        choices.draw_biased(
                            &mut rng,
                            bias,
                            previous,
                            || looks(&first, second, cur, &mut scratch.look),
                            looks(&first, second, previous, &mut scratch.before),
                            tries,
                            |rng| draw_exact(rng, bias, &first, second, cur, previous),
                        )
                    }
                }
            };
            let Some(next) = next else {
                break; // dead end — the walk stops here
            };
            previous = Some(cur);
            cur = next;
            nodes.push(cur);
        }
    };

    // Runs of consecutive walks, each run one task: its walks' nodes end to
    // end, and each walk's length. The runs are joined in order, so the rows
    // are those of taking the walks one after another.
    let runs: Vec<(Vec<u32>, Vec<u32>)> = (0..walks.div_ceil(WALKS_PER_TASK))
        .into_par_iter()
        .map(|r| {
            let lo = r * WALKS_PER_TASK;
            let hi = (lo + WALKS_PER_TASK).min(walks);
            let mut nodes = Vec::with_capacity((hi - lo) * (steps as usize + 1));
            let mut lens = Vec::with_capacity(hi - lo);
            let mut scratch = Scratch::default();
            for id in lo..hi {
                let before = nodes.len();
                walk(id, &mut nodes, &mut scratch);
                lens.push((nodes.len() - before) as u32);
            }
            (nodes, lens)
        })
        .collect();

    // The lists go before the rows come, so that the two never add up.
    drop((first, second));

    let rows = runs.iter().map(|(nodes, _)| nodes.len()).sum();
    let mut walk_id = Vec::with_capacity(rows);
    let mut step_col = Vec::with_capacity(rows);
    let mut node_col = Vec::with_capacity(rows);
    let mut id = 0i64;
    for (nodes, lens) in runs {
        for len in lens {
            walk_id.extend(std::iter::repeat_n(id, len as usize));
            step_col.extend(0..i64::from(len));
            id += 1;
        }
        node_col.extend_from_slice(&nodes);
    }

    Walks {
        walk_id,
        step: step_col,
        node: node_col,
    }
}

/// How many consecutive walks one task takes. A constant: the walks do not
/// depend on it (each has its own stream), only how the work is shared.
const WALKS_PER_TASK: usize = 256;

#[cfg(test)]
mod tests {
    use super::*;

    /// 0 -> 1 -> 2 -> 3 (a directed line, one choice at each step).
    fn line() -> Topology {
        Topology::build(4, vec![0, 1, 2], vec![1, 2, 3])
    }

    #[test]
    fn walk_follows_the_only_path() {
        // From 0, the single out-edge at each step forces the walk 0,1,2,3.
        let w = random_walk(&line(), &[0], 3, 1, Some(42));
        assert_eq!(w.walk_id, vec![0, 0, 0, 0]);
        assert_eq!(w.step, vec![0, 1, 2, 3]);
        assert_eq!(w.node, vec![0, 1, 2, 3]);
    }

    #[test]
    fn walk_stops_at_a_dead_end() {
        // Node 3 has no out-edges; a walk starting at 2 goes 2,3 then stops even
        // though 5 steps were requested.
        let w = random_walk(&line(), &[2], 5, 1, Some(1));
        assert_eq!(w.node, vec![2, 3]);
        assert_eq!(w.step, vec![0, 1]);
    }

    #[test]
    fn multiple_walks_per_node_get_distinct_ids() {
        let w = random_walk(&line(), &[0], 2, 3, Some(7));
        // Three walks, each 3 rows (steps 0,1,2): ids 0,0,0,1,1,1,2,2,2.
        assert_eq!(w.walk_id, vec![0, 0, 0, 1, 1, 1, 2, 2, 2]);
    }

    #[test]
    fn deterministic_given_a_seed() {
        // A branching graph so the RNG actually chooses: 0 -> {1,2,3}.
        let t = Topology::build(4, vec![0, 0, 0], vec![1, 2, 3]);
        let a = random_walk(&t, &[0], 1, 10, Some(99));
        let b = random_walk(&t, &[0], 1, 10, Some(99));
        assert_eq!(a.node, b.node);
    }

    /// Each walk has its own stream: a walk is the same whatever walks are
    /// taken with it, so many starts give the walks each start gives alone
    /// under the walk ids it has there, and a pool of any size gives the
    /// same rows.
    #[test]
    fn walks_have_their_own_streams_on_any_thread_count() {
        // A ring with chords: every node has three out-neighbours.
        let n = 500u32;
        let (src, dst): (Vec<u32>, Vec<u32>) = (0..n)
            .flat_map(|u| {
                [
                    (u, (u + 1) % n),
                    (u, (u * 7 + 3) % n),
                    (u, (u * 13 + 5) % n),
                ]
            })
            .unzip();
        let t = Topology::build(n as usize, src, dst);
        let starts: Vec<u32> = (0..n).collect();
        let all = random_walk(&t, &starts, 6, 3, Some(11));
        assert_eq!(all.node.len(), n as usize * 3 * 7);
        // The same rows from pools of one and of five threads.
        for threads in [1, 5] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap();
            let again = pool.install(|| random_walk(&t, &starts, 6, 3, Some(11)));
            assert_eq!(again.node, all.node, "{threads} threads");
            assert_eq!(again.walk_id, all.walk_id);
            assert_eq!(again.step, all.step);
        }
        // So with every option, whether the neighbours looked up are sorted
        // first (many steps) or read as they are (few).
        let weights: Vec<f64> = (0..t.n_edges()).map(|e| (e % 4) as f64).collect();
        let options = WalkOptions {
            direction: Direction::Both,
            return_factor: 0.5,
            in_out_factor: 2.0,
            restart: 0.1,
        };
        for starts in [&starts[..], &starts[..3]] {
            let run = |threads| {
                let pool = rayon::ThreadPoolBuilder::new().num_threads(threads);
                let w = Some(&weights[..]);
                let walks = || random_walk_with(&t, None, w, starts, 6, 3, Some(11), options);
                pool.build().unwrap().install(walks).node
            };
            assert_eq!(run(1), run(4));
        }
        // Walk ids and steps count up as the walks are listed.
        assert!(all
            .walk_id
            .chunks(7)
            .enumerate()
            .all(|(i, c)| c == [i as i64; 7]));
        assert!(all.step.chunks(7).all(|c| c == [0, 1, 2, 3, 4, 5, 6]));
        // Another seed walks differently; not every walk of a start is the same.
        assert_ne!(random_walk(&t, &starts, 6, 3, Some(12)).node, all.node);
        assert_ne!(all.node[..7], all.node[7..14]);
    }

    #[test]
    fn out_of_range_start_is_skipped() {
        let w = random_walk(&line(), &[99], 3, 1, None);
        assert!(w.node.is_empty());
    }

    #[test]
    fn masked_walks_skip_dropped_edges() {
        // 0 -> {1, 2, 3}; keep only 0->3, so every first step lands on 3.
        let t = Topology::build(4, vec![0, 0, 0], vec![1, 2, 3]);
        let m = EdgeMask::from_bools(&[false, false, true]);
        let w = random_walk_masked(&t, Some(&m), &[0], 2, 5, Some(3));
        assert!(w
            .node
            .iter()
            .enumerate()
            .all(|(i, &v)| w.step[i] != 1 || v == 3));
        // With no kept out-edge the start is a dead end.
        let none = EdgeMask::from_bools(&[false, false, false]);
        assert_eq!(
            random_walk_masked(&t, Some(&none), &[0], 2, 1, None).node,
            vec![0]
        );
    }

    /// The share of walks from 0 through 1 whose second step is each node, with
    /// the options and thread count free to vary.
    fn second_steps(t: &Topology, weights: Option<&[f64]>, options: WalkOptions) -> Vec<f64> {
        let walks = 40_000;
        let w = random_walk_with(t, None, weights, &[0], 2, walks, Some(5), options);
        let mut count = vec![0.0; t.n_nodes()];
        let mut total = 0.0;
        for walk in w.node.chunks(3).filter(|c| c[1] == 1) {
            count[walk[2] as usize] += 1.0;
            total += 1.0;
        }
        assert!(total > 10_000.0);
        count.into_iter().map(|c| c / total).collect()
    }

    /// Both ways to draw a biased step, by refusal and exactly, over sorted
    /// segments, unsorted ones and compressed ones, against the shares
    /// computed by hand.
    #[test]
    fn second_order_steps_have_node2vecs_probabilities() {
        // From 0 to 1, whose edges lead back to 0, to 2 (0's neighbour) and to
        // 3 and 4 (not). Rows out of order, so segments are not sorted.
        let (src, dst) = (
            vec![0, 0, 1, 1, 1, 1, 2, 3, 4],
            vec![2, 1, 4, 0, 3, 2, 0, 0, 0],
        );
        let weights = [1.0, 9.0, 2.0, 1.0, 0.0, 3.0, 1.0, 1.0, 1.0];
        let plain = Topology::build(5, src.clone(), dst.clone());
        let packed = Topology::build(5, src, dst).compressed(None);
        for (p, q) in [
            (0.25, 4.0),
            (4.0, 0.25),
            (1.0, 2.0),
            (1e-4, 1.0),
            (1e6, 1e6),
        ] {
            let options = WalkOptions {
                return_factor: p,
                in_out_factor: q,
                ..Default::default()
            };
            for (w, raw) in [
                (None, [1.0 / p, 0.0, 1.0, 1.0 / q, 1.0 / q]),
                (Some(&weights[..]), [1.0 / p, 0.0, 3.0, 0.0, 2.0 / q]),
            ] {
                let total: f64 = raw.iter().sum();
                for t in [&plain, &packed] {
                    let got = second_steps(t, w, options);
                    for (g, r) in got.iter().zip(raw) {
                        assert!((g - r / total).abs() < 0.015, "p {p} q {q}: {got:?}");
                    }
                }
            }
        }
    }

    /// A step whose only choice is all but forbidden is still taken, and soon.
    #[test]
    fn the_only_way_is_taken_whatever_its_bias() {
        let t = Topology::build(2, vec![0], vec![1]);
        for p in [1e9, 1e300, f64::MAX] {
            let options = WalkOptions {
                direction: Direction::Both,
                return_factor: p,
                in_out_factor: f64::MIN_POSITIVE,
                ..Default::default()
            };
            let w = random_walk_with(&t, None, None, &[0], 4, 1, None, options);
            assert_eq!(w.node, vec![0, 1, 0, 1, 0]);
        }
    }

    /// The two searches of the running totals agree on every draw: weights
    /// alike, skewed, and mostly 0, in short and long lists.
    #[test]
    fn a_search_from_the_guess_finds_the_same_slot() {
        for n in [1usize, 2, 15, 16, 17, 100, 5_000] {
            let kinds: [&dyn Fn(usize) -> f64; 4] = [
                &|i| 1.0 + (i % 3) as f64,
                &|i| 1.5f64.powi((i * 7919 % n) as i32 % 60),
                &|i| if i == n / 3 { 1e9 } else { 1e-3 },
                &|i| if i % 97 == n % 97 || i == 0 { 1.0 } else { 0.0 },
            ];
            for (kind, weight) in kinds.iter().enumerate() {
                let mut total = 0.0;
                let running: Vec<f64> = (0..n)
                    .map(|i| {
                        total += weight(i);
                        total
                    })
                    .collect();
                let draws = (0..2_000).map(|i| total * i as f64 / 2_000.0);
                // On and beside each total, and the total itself.
                let edges = running.iter().flat_map(|&t| [t, t.next_down()]);
                for x in draws.chain(edges) {
                    let slot = slot_near(&running, x);
                    assert_eq!(slot, slot_at(&running, x), "{n} {kind} {x}");
                    assert!(weight(slot) > 0.0);
                }
            }
        }
    }

    #[test]
    fn huge_and_zero_weights() {
        // Two weights whose sum overflows, and one of 0, never taken.
        let t = Topology::build(4, vec![0, 0, 0], vec![1, 2, 3]);
        let step = |w: &[f64]| {
            let w = random_walk_with(&t, None, Some(w), &[0], 1, 1000, None, Default::default());
            let hits = |v| w.node.iter().filter(|&&x| x == v).count();
            [hits(1), hits(2), hits(3)]
        };
        let [a, b, c] = step(&[f64::MAX, 0.0, f64::MAX]);
        assert!(a > 400 && b == 0 && c > 400, "{a} {b} {c}");
        assert_eq!(step(&[0.0, 5e-324, 0.0]), [0, 1000, 0]);
        assert_eq!(step(&[0.0; 3]), [0; 3]);
    }

    /// A mask is the graph without its edges, for every option: the same walks
    /// along out-edges, and along in-edges, whose order in a node's list is
    /// another, walks of the edges kept.
    #[test]
    fn masked_walks_are_walks_of_the_kept_graph() {
        let n = 60u32;
        let (src, dst): (Vec<u32>, Vec<u32>) = (0..n * 6)
            .map(|i| (i * 7919 % n, (i * i + 13 * i + i / 7) % n))
            .unzip();
        let weights: Vec<f64> = (0..src.len()).map(|i| (i % 5) as f64).collect();
        let keep: Vec<bool> = (0..src.len()).map(|i| i % 3 != 0).collect();
        let only = |v: &[u32]| -> Vec<u32> {
            let kept = v.iter().zip(&keep).filter(|(_, k)| **k);
            kept.map(|(x, _)| *x).collect()
        };
        let kept_weights: Vec<f64> = weights
            .iter()
            .zip(&keep)
            .filter(|(_, k)| **k)
            .map(|(w, _)| *w)
            .collect();
        // The steps that can be taken, by whether a weight of 0 rules one out.
        let rows = src.iter().zip(&dst).zip(keep.iter().zip(&weights));
        let steps: Vec<(u32, u32, bool)> = rows
            .filter(|(_, (k, _))| **k)
            .map(|((s, d), (_, w))| (*s, *d, *w > 0.0))
            .collect();
        let part = Topology::build(n as usize, only(&src), only(&dst));
        let whole = Topology::build(n as usize, src, dst);
        let mask = EdgeMask::from_bools(&keep);
        let starts: Vec<u32> = (0..n).collect();
        for direction in [Direction::Out, Direction::In, Direction::Both] {
            for (p, weighted) in [(1.0, false), (1.0, true), (0.5, false), (0.5, true)] {
                let options = WalkOptions {
                    direction,
                    return_factor: p,
                    in_out_factor: 1.0,
                    restart: 0.1,
                };
                let run = |t, m, w| random_walk_with(t, m, w, &starts, 9, 3, None, options);
                let walks = run(&whole, Some(&mask), weighted.then_some(&weights[..]));
                if direction == Direction::Out {
                    let kept = run(&part, None, weighted.then_some(&kept_weights[..]));
                    assert_eq!(walks.node, kept.node, "{p} {weighted}");
                }
                for i in (1..walks.node.len()).filter(|&i| walks.step[i] > 0) {
                    let (a, b) = (walks.node[i - 1], walks.node[i]);
                    let start = walks.node[i - walks.step[i] as usize];
                    let along = |a, b| {
                        let can = |s: &&(u32, u32, bool)| (s.0, s.1) == (a, b);
                        steps.iter().filter(can).any(|s| s.2 || !weighted)
                    };
                    let ok = match direction {
                        Direction::Out => along(a, b),
                        Direction::In => along(b, a),
                        Direction::Both => along(a, b) || along(b, a),
                    };
                    assert!(ok || b == start, "{direction:?} {p} {weighted}: {a} to {b}");
                }
            }
        }
    }
}
