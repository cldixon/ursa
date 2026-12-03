//! Level-by-level breadth-first search that switches direction on large
//! frontiers (#452): the shared engine of `bfs_distances`, `k_hop` and its
//! reached set, and the path statistics' per-source scan.
//!
//! While the frontier is small, a level is expanded **top-down**: each frontier
//! node's neighbours are read, and the unvisited ones join the next level.
//! When the frontier's edges are a large share of the edges not yet explored,
//! a level is expanded **bottom-up** instead: each unvisited node reads its
//! neighbours in the reverse direction and stops at the first one in the
//! frontier (Beamer, Asanović and Patterson, *Direction-Optimizing Breadth-First
//! Search*, SC 2012). On a graph with a small diameter, the two or three middle
//! levels hold most of the nodes; there a top-down step reads nearly every edge
//! and finds most of their ends visited already, while a bottom-up step stops
//! early for most nodes.
//!
//! **What the search finds does not depend on the direction**: a node joins
//! level `d` exactly when it is unvisited and has a neighbour at level `d - 1`,
//! whichever side reads the edge. The **order** of a level does: top-down finds
//! nodes in the order the frontier reaches them, bottom-up in node order. The
//! choice of direction depends only on the graph, the mask and the search, so
//! the order is the same on any number of threads. A caller that returns rows
//! in level order (`k_hop`) therefore returns the same rows, each with the same
//! distance, possibly in another order.
//!
//! A bottom-up step in direction `Out` reads the in-adjacency. It is used only
//! when that is already built or stored (see [`Topology::incoming_is_cheap`]):
//! the search never builds a transpose just to go bottom-up.
//!
//! **A large top-down level is read on every thread** (URSA-81), and comes
//! out exactly as one thread reads it: the same nodes in the same order, each
//! found from the same frontier node. See [`top_down_parallel`]. A search in
//! direction `Out` over a graph whose transpose is not built never goes
//! bottom-up, so without this it ran on one thread from end to end.

use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};

use crate::blocks::{block_count, Blocks};
use crate::parallel::*;
use crate::prefetch::prefetch;
use crate::topology::{Adjacency, Direction, EdgeMask, Topology};

/// Go bottom-up when the frontier's edges exceed `1 / ALPHA` of the edges not
/// yet explored (Beamer et al.'s `alpha`).
const ALPHA: u64 = 14;
/// Go back top-down when the frontier holds fewer than `n / BETA` nodes
/// (Beamer et al.'s `beta`).
const BETA: usize = 24;
/// A bottom-up step reads every node's visited flag, so go bottom-up only when
/// the frontier has at least `n / SCAN` edges: a small search in a large graph
/// with few edges (many isolated nodes, a small component) stays top-down.
const SCAN: u64 = 16;
/// The fewest nodes for which a bottom-up step is split across threads.
const PARALLEL_MIN_NODES: usize = 1 << 16;
/// The fewest frontier edges for which a top-down step is split across
/// threads (URSA-81), as for the crate's other parallel loops over edges. The
/// parallel step takes about 1.3 times the serial loop's CPU time and two
/// forks per wave, so a smaller level gains little or loses.
const TOP_DOWN_PARALLEL_MIN_EDGES: u64 = 1 << 16;
/// How many edge ends ahead a parallel top-down step asks for a claim.
const AHEAD: usize = 16;
/// The frontier edges per thread that a parallel top-down step reads before
/// it marks what they found (a wave, see [`top_down_parallel`]). Of 16Ki to
/// 4Mi, this took the least CPU time on an R-MAT graph of 64M edges; larger
/// waves fork less often. Small in the tests, so that theirs have many waves.
const WAVE_EDGES: u64 = if cfg!(test) { 256 } else { 1 << 16 };

/// The visited flags are a bit per node, in words of this many bits. A word
/// is a `usize` so that it can be shared as an `AtomicUsize`, which has the
/// same layout on every target.
const WORD: usize = usize::BITS as usize;
const SHIFT: u32 = usize::BITS.trailing_zeros();

/// A fixed top-down threshold overriding the default (0: none). See
/// [`set_top_down_parallel_min_edges`].
static TOP_DOWN_MIN_EDGES: AtomicU64 = AtomicU64::new(0);

/// Fix the fewest frontier edges for which a top-down level is read in
/// parallel (`None`: back to the default). Process-wide; for tests that check
/// a search's output does not depend on it, and for timing, not for tuning.
#[doc(hidden)]
pub fn set_top_down_parallel_min_edges(edges: Option<u64>) {
    TOP_DOWN_MIN_EDGES.store(edges.map_or(0, |e| e.max(1)), Relaxed);
}

/// The fewest frontier edges for which a top-down level is read in parallel.
fn top_down_min_edges() -> u64 {
    match TOP_DOWN_MIN_EDGES.load(Relaxed) {
        0 => TOP_DOWN_PARALLEL_MIN_EDGES,
        fixed => fixed,
    }
}

/// How a search picks each level's direction. Only the tests force one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Policy {
    /// Beamer et al.'s rule (the default).
    Auto,
    /// Always top-down: the kernels before #452.
    #[cfg_attr(not(test), allow(dead_code))]
    TopDown,
    /// Always bottom-up after the seeds (reading the in-adjacency even in
    /// direction `Out`).
    #[cfg_attr(not(test), allow(dead_code))]
    BottomUp,
}

/// One breadth-first search's state, reusable across searches over the same
/// graph (see [`Frontier::reset`]).
pub(crate) struct Frontier {
    /// The number of nodes.
    n: usize,
    /// Bit `v`: `v` is a seed or has been reached. A bit per node, not a
    /// byte (URSA-81): an eighth of the memory a search reads at random, and
    /// a bottom-up step passes a word of visited nodes with one test.
    visited: Vec<usize>,
    /// The current level.
    frontier: Vec<u32>,
    next: Vec<u32>,
    /// Every node visited by this search, so a reset costs what it reached
    /// (kept only if `track`).
    touched: Vec<u32>,
    /// Whether `touched` is kept: the state is reused for many searches.
    track: bool,
    /// The current level as a bitmap, during a bottom-up step only; all zero
    /// otherwise. Allocated on the first bottom-up step.
    bits: Vec<u64>,
    /// Whether the last step was bottom-up.
    bottom_up: bool,
    /// The edges (adjacency slots in the search's direction) not yet read from
    /// a frontier.
    unexplored: u64,
    /// The current level's edges, as the last [`Frontier::choose`] counted.
    front_edges: u64,
    /// Whether a large step may run on several threads.
    parallel: bool,
    /// The fewest frontier edges for which a top-down step does.
    top_down_min: u64,
    /// The scratch of a parallel top-down step (see [`top_down_parallel`]);
    /// all zero between steps. Allocated on the first one.
    claim: Vec<u32>,
    policy: Policy,
}

impl Frontier {
    /// State for many searches, one after another, over a graph of `n` nodes,
    /// each one among many running in parallel: every step runs on the
    /// calling thread.
    pub(crate) fn new(n: usize) -> Self {
        Self::make(n, false, true)
    }

    /// State for one search over a graph of `n` nodes, whose large steps may
    /// split their scan across threads. It is not [`reset`](Self::reset)
    /// for another search: it does not keep the list of nodes reached.
    pub(crate) fn once(n: usize) -> Self {
        Self::make(n, true, false)
    }

    /// Let this state's large steps split their scan across threads: it is
    /// not one of many searches running in parallel.
    pub(crate) fn parallel(mut self) -> Self {
        self.parallel = true;
        self
    }

    fn make(n: usize, parallel: bool, track: bool) -> Self {
        Frontier {
            n,
            visited: vec![0; n.div_ceil(WORD)],
            frontier: Vec::new(),
            next: Vec::new(),
            touched: Vec::new(),
            track,
            bits: Vec::new(),
            bottom_up: false,
            unexplored: 0,
            front_edges: 0,
            parallel,
            top_down_min: top_down_min_edges(),
            claim: Vec::new(),
            policy: Policy::Auto,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_policy(mut self, policy: Policy) -> Self {
        self.policy = policy;
        self
    }

    /// Read a top-down level of at least `edges` edges in parallel.
    #[cfg(test)]
    pub(crate) fn with_top_down_min(mut self, edges: u64) -> Self {
        self.top_down_min = edges;
        self
    }

    /// Start a search from `seeds` (level 0). Out-of-range seeds and repeats
    /// are dropped. The state must be fresh or [`reset`](Self::reset).
    pub(crate) fn start(&mut self, topo: &Topology, dir: Direction, seeds: &[u32]) {
        for &s in seeds {
            if (s as usize) < self.n && !is_set(&self.visited, s) {
                set(&mut self.visited, s);
                self.frontier.push(s);
                if self.track {
                    self.touched.push(s);
                }
            }
        }
        let m = topo.n_edges() as u64;
        self.unexplored = if dir == Direction::Both { 2 * m } else { m };
        self.bottom_up = false;
    }

    /// The current level: the seeds after [`start`](Self::start), then the
    /// nodes the last [`advance`](Self::advance) reached.
    pub(crate) fn level(&self) -> &[u32] {
        &self.frontier
    }

    /// Expand one level: the current level becomes the unvisited nodes with a
    /// neighbour (in `dir`, over kept edges) in it. Returns whether it is
    /// non-empty.
    pub(crate) fn advance(
        &mut self,
        topo: &Topology,
        dir: Direction,
        mask: Option<&EdgeMask>,
    ) -> bool {
        if self.frontier.is_empty() {
            return false;
        }
        let up = self.choose(topo, dir);
        self.bottom_up = up;
        self.next.clear();
        if up {
            self.bottom_up_step(topo, dir, mask);
        } else {
            self.top_down_step(topo, dir, mask);
        }
        if self.track {
            self.touched.extend_from_slice(&self.next);
        }
        std::mem::swap(&mut self.frontier, &mut self.next);
        !self.frontier.is_empty()
    }

    /// Clear the search so the state can start another. Costs what the search
    /// reached, or one pass over the flags if that is less (or the state does
    /// not track what it reached).
    pub(crate) fn reset(&mut self) {
        debug_assert!(self.track, "a one-search state is not reset");
        // A pass writes a word per 64 nodes, in order; a reached node costs
        // a write somewhere.
        if !self.track || self.touched.len() > self.n / 16 {
            self.visited.fill(0);
        } else {
            for &v in &self.touched {
                // Every node of the word that is set is in the list too.
                self.visited[v as usize >> SHIFT] = 0;
            }
        }
        self.touched.clear();
        self.frontier.clear();
        self.next.clear();
    }

    /// The visited flags, one per node: the seeds and every node reached.
    pub(crate) fn into_visited(self) -> Vec<bool> {
        // Zeroed by the allocator: only the reached nodes' flags are written.
        let mut flags = vec![false; self.n];
        for (w, &word) in self.visited.iter().enumerate() {
            let mut set = word;
            while set != 0 {
                flags[w * WORD + set.trailing_zeros() as usize] = true;
                set &= set - 1;
            }
        }
        flags
    }

    /// Whether the next step goes bottom-up, and the bookkeeping for the rule.
    fn choose(&mut self, topo: &Topology, dir: Direction) -> bool {
        let n = self.n;
        let front_edges: u64 = {
            let degree = |adj: &Adjacency| -> u64 {
                self.frontier
                    .iter()
                    .map(|&u| u64::from(adj.degree(u)))
                    .sum()
            };
            match dir {
                Direction::Out => degree(topo.out()),
                Direction::In => degree(topo.incoming()),
                Direction::Both => degree(topo.out()) + degree(topo.incoming()),
            }
        };
        let up = match self.policy {
            Policy::TopDown => false,
            Policy::BottomUp => true,
            Policy::Auto if self.bottom_up => self.frontier.len() >= n / BETA,
            Policy::Auto => {
                front_edges > self.unexplored / ALPHA
                    && front_edges >= n as u64 / SCAN
                    && (dir != Direction::Out || topo.incoming_is_cheap())
            }
        };
        self.unexplored = self.unexplored.saturating_sub(front_edges);
        self.front_edges = front_edges;
        up
    }

    fn top_down_step(&mut self, topo: &Topology, dir: Direction, mask: Option<&EdgeMask>) {
        // The parallel step finds the same level in the same order, so which
        // one runs shows in nothing but the time.
        let split = self.parallel
            && self.front_edges >= self.top_down_min
            && self.frontier.len() > 1
            && current_num_threads() > 1;
        let Frontier {
            visited,
            frontier,
            next,
            claim,
            ..
        } = self;
        if split {
            let marks = Bits(atomic_words(visited));
            top_down_parallel(topo, dir, mask, frontier, claim, &marks, next);
            return;
        }
        for &u in frontier.iter() {
            topo.for_each_neighbor(u, dir, mask, |v| {
                let (w, bit) = (v as usize >> SHIFT, 1usize << (v as usize & (WORD - 1)));
                if visited[w] & bit == 0 {
                    visited[w] |= bit;
                    next.push(v);
                }
            });
        }
    }

    fn bottom_up_step(&mut self, topo: &Topology, dir: Direction, mask: Option<&EdgeMask>) {
        let n = self.n;
        if self.bits.is_empty() {
            self.bits = vec![0u64; n.div_ceil(64)];
        }
        for &u in &self.frontier {
            self.bits[u as usize >> 6] |= 1 << (u & 63);
        }
        // A node joins if an edge leads to it from the frontier: read its
        // edges the other way.
        let (first, second): (&Adjacency, Option<&Adjacency>) = match dir {
            Direction::Out => (topo.incoming(), None),
            Direction::In => (topo.out(), None),
            Direction::Both => (topo.out(), Some(topo.incoming())),
        };
        let bits = &self.bits;
        let joins = |v: u32| {
            reaches(first, v, mask, bits) || second.is_some_and(|adj| reaches(adj, v, mask, bits))
        };
        // The unvisited nodes of word `w` that join, in node order: a word of
        // visited nodes costs one test.
        let scan = |w: usize, word: &mut usize, found: &mut Vec<u32>| {
            let base = w * WORD;
            // The last word may run past the nodes.
            let nodes = if n - base >= WORD {
                usize::MAX
            } else {
                (1 << (n - base)) - 1
            };
            let mut free = !*word & nodes;
            while free != 0 {
                let bit = free.trailing_zeros();
                free &= free - 1;
                let v = (base + bit as usize) as u32;
                if joins(v) {
                    *word |= 1 << bit;
                    found.push(v);
                }
            }
        };
        let threads = current_num_threads();
        if self.parallel && threads > 1 && n >= PARALLEL_MIN_NODES {
            // Each block writes only its own words; the blocks' finds are
            // joined in block order, so the level is in node order as on one
            // thread. The blocks are whole words, of about equal degree in
            // the edges read (see `Blocks`).
            let words = self.visited.len();
            let before = |adj: &Adjacency, w: usize| adj.offsets[(w * WORD).min(n)];
            let blocks = Blocks::with_count(words, block_count(n).min(words), |w| {
                before(first, w) + second.map_or(0, |adj| before(adj, w))
            });
            let parts: Vec<Vec<u32>> = blocks.map_mut(&mut self.visited, |ws, piece| {
                let mut found = Vec::new();
                for (w, word) in ws.zip(piece) {
                    scan(w, word, &mut found);
                }
                found
            });
            for part in parts {
                self.next.extend_from_slice(&part);
            }
        } else {
            for (w, word) in self.visited.iter_mut().enumerate() {
                scan(w, word, &mut self.next);
            }
        }
        for &u in &self.frontier {
            self.bits[u as usize >> 6] = 0;
        }
    }
}

#[inline]
fn is_set(words: &[usize], v: u32) -> bool {
    words[v as usize >> SHIFT] >> (v as usize & (WORD - 1)) & 1 == 1
}

#[inline]
fn set(words: &mut [usize], v: u32) {
    words[v as usize >> SHIFT] |= 1 << (v as usize & (WORD - 1));
}

/// `words`, to be read and written from several threads.
fn atomic_words(words: &mut [usize]) -> &[AtomicUsize] {
    // SAFETY: `AtomicUsize` has the size and alignment of `usize`, and the
    // exclusive borrow lasts as long as the shared one returned.
    unsafe { &*(words as *mut [usize] as *const [AtomicUsize]) }
}

/// `xs`, to be read and written from several threads.
pub(crate) fn atomic_u32s(xs: &mut [u32]) -> &[AtomicU32] {
    // SAFETY: `AtomicU32` has the size and alignment of `u32`, and the
    // exclusive borrow lasts as long as the shared one returned.
    unsafe { &*(xs as *mut [u32] as *const [AtomicU32]) }
}

/// What a search knows of each node, shared by the threads of one
/// [`top_down_parallel`] step.
pub(crate) trait Marks: Sync {
    /// Whether `v` was reached before this step.
    fn seen(&self, v: u32) -> bool;
    /// Record that this step reached `v` from the frontier node `from`.
    /// Called once for each node reached, from any thread.
    fn mark(&self, v: u32, from: u32);
}

/// A bit per node: [`Frontier`]'s visited flags.
struct Bits<'a>(&'a [AtomicUsize]);

impl Marks for Bits<'_> {
    #[inline]
    fn seen(&self, v: u32) -> bool {
        self.0[v as usize >> SHIFT].load(Relaxed) >> (v as usize & (WORD - 1)) & 1 == 1
    }

    #[inline]
    fn mark(&self, v: u32, _from: u32) {
        // Other threads set other bits of the word.
        self.0[v as usize >> SHIFT].fetch_or(1 << (v as usize & (WORD - 1)), Relaxed);
    }
}

/// Each node's parent plus one, 0 while it is not reached: the scratch of
/// `shortest_path`.
pub(crate) struct Parents<'a>(pub(crate) &'a [AtomicU32]);

impl Marks for Parents<'_> {
    #[inline]
    fn seen(&self, v: u32) -> bool {
        self.0[v as usize].load(Relaxed) != 0
    }

    #[inline]
    fn mark(&self, v: u32, from: u32) {
        self.0[v as usize].store(from + 1, Relaxed);
    }
}

/// Whether a top-down step from `frontier` is worth splitting across threads
/// (see [`top_down_parallel`]): there are threads, and the level has enough
/// edges.
pub(crate) fn top_down_goes_parallel(topo: &Topology, dir: Direction, frontier: &[u32]) -> bool {
    let min = top_down_min_edges();
    let both = dir == Direction::Both;
    // Most searches are in a graph too small for any level to be: they pay
    // nothing for the count below.
    if current_num_threads() <= 1
        || frontier.len() <= 1
        || (topo.n_edges() as u64) << u32::from(both) < min
    {
        return false;
    }
    let (first, second) = adjacencies(topo, dir);
    let mut edges = 0u64;
    frontier.iter().any(|&u| {
        edges += u64::from(first.degree(u)) + second.map_or(0, |adj| u64::from(adj.degree(u)));
        edges >= min
    })
}

/// The adjacencies a top-down step in `dir` reads, in the order it reads
/// them.
fn adjacencies(topo: &Topology, dir: Direction) -> (&Adjacency, Option<&Adjacency>) {
    match dir {
        Direction::Out => (topo.out(), None),
        Direction::In => (topo.incoming(), None),
        Direction::Both => (topo.out(), Some(topo.incoming())),
    }
}

/// One top-down step on every thread, with the result of the serial one
/// (URSA-81): `next` gets the nodes not yet seen that have a neighbour (in
/// `dir`, over kept edges) in `frontier`, in the order one thread finds them,
/// and each is marked as reached from the frontier node one thread reaches
/// it from.
///
/// One thread reads the frontier in order, and each node's edges in slot
/// order; a node joins `next` at the first edge that leads to it. So the
/// node belongs to the earliest frontier node with an edge to it, and `next`
/// is the frontier nodes' finds, one frontier node after another. Here a
/// stretch of the frontier is cut into blocks of about equal degree (see
/// [`Blocks`]), and:
///
/// 1. Every block reads its edges. For each end `v` not yet seen it raises
///    `claim[v]` to its frontier node's key (`fetch_max`; an earlier node
///    has a higher key, and 0 is no claim), and keeps `(v, key)` if that
///    raised it. The highest key is that of the earliest frontier node with
///    an edge to `v`, on any schedule, and the block that holds that node
///    kept it once: a second edge from the same node raises nothing.
/// 2. Every block goes through what it kept, in the order it kept it, and
///    passes on each `v` whose claim is still its own: marks it, and clears
///    the claim. The blocks' lists, one after another, are the stretch's
///    part of `next`.
///
/// The edges are read once; step 2 reads only the nodes a block claimed,
/// which are few more than it wins. Nothing depends on the blocks, the
/// thread count or the schedule: a block keeps a node its frontier nodes do
/// not win only to drop it in step 2.
///
/// The frontier is taken a stretch (a **wave**) at a time, in order, each
/// wave marking what it found before the next one reads. In step 1 an end
/// found earlier in the same wave is not yet marked, so it costs a read of
/// its claim, somewhere in four bytes per node, where the serial loop reads
/// a bit it has just set. On a large level most edges lead to nodes the
/// level has found already: read as one wave, an R-MAT graph's levels took
/// 1.7 times the serial loop's CPU time, and in waves 1.3 times. With waves
/// those edges stop at the mark as they do serially, but for the ones found
/// in their own wave.
///
/// `claim` is a slot per node, all zero before and after; it is allocated
/// here the first time (zeroed by the allocator, so the pages of nodes no
/// level claims are never written).
pub(crate) fn top_down_parallel<M: Marks>(
    topo: &Topology,
    dir: Direction,
    mask: Option<&EdgeMask>,
    frontier: &[u32],
    claim: &mut Vec<u32>,
    marks: &M,
    next: &mut Vec<u32>,
) {
    if claim.is_empty() {
        *claim = vec![0u32; topo.n_nodes()];
    }
    let claim = atomic_u32s(claim);
    // The frontier's nodes are distinct, so an index is below the node
    // count, which is at most `u32::MAX`: every key is at least 1.
    let key_of = |i: usize| u32::MAX - i as u32;
    // Resolved here, not by the first task to read an edge.
    let (first, second) = adjacencies(topo, dir);
    // through[i]: the edges of the frontier nodes up to and with `i`.
    let mut through: Vec<u64> = frontier
        .par_iter()
        .map(|&u| u64::from(first.degree(u)) + second.map_or(0, |adj| u64::from(adj.degree(u))))
        .collect();
    let mut total = 0;
    for edges in &mut through {
        total += *edges;
        *edges = total;
    }
    let before = |i: usize| if i == 0 { 0 } else { through[i - 1] };
    // A node costs its edges plus one, as in `Blocks`.
    let cost = |i: usize| before(i) + i as u64;
    let wave_cost = WAVE_EDGES * current_num_threads() as u64;

    let mut lo = 0;
    while lo < frontier.len() {
        // The wave ends at the first node that fills it.
        let full = cost(lo) + wave_cost;
        let (mut a, mut b) = (lo + 1, frontier.len());
        while a < b {
            let mid = a + (b - a) / 2;
            if cost(mid) < full {
                a = mid + 1;
            } else {
                b = mid;
            }
        }
        let hi = a;
        let blocks = Blocks::new(hi - lo, |i| before(lo + i));
        let kept: Vec<Vec<(u32, u32)>> = blocks.map(|block| {
            let mut mine = Vec::new();
            // An end's claim is a read somewhere in an array of every node,
            // so it is asked for here and looked at `AHEAD` ends later, in
            // the same order (key 0: no end waiting).
            let mut waiting = [(0u32, 0u32); AHEAD];
            let mut at = 0;
            let stake = |(v, key): (u32, u32), mine: &mut Vec<(u32, u32)>| {
                let slot = &claim[v as usize];
                // An end claimed by an earlier node costs the read alone.
                if slot.load(Relaxed) < key && slot.fetch_max(key, Relaxed) < key {
                    mine.push((v, key));
                }
            };
            for i in block {
                let key = key_of(lo + i);
                topo.for_each_neighbor(frontier[lo + i], dir, mask, |v| {
                    if !marks.seen(v) {
                        prefetch(claim, v as usize);
                        let due = std::mem::replace(&mut waiting[at], (v, key));
                        at = (at + 1) % AHEAD;
                        if due.1 != 0 {
                            stake(due, &mut mine);
                        }
                    }
                });
            }
            // Those still waiting, the oldest first.
            for k in 0..AHEAD {
                let due = waiting[(at + k) % AHEAD];
                if due.1 != 0 {
                    stake(due, &mut mine);
                }
            }
            mine
        });
        let parts: Vec<Vec<u32>> = kept
            .into_par_iter()
            .map(|mine| {
                let mut won = Vec::new();
                for (v, key) in mine {
                    let slot = &claim[v as usize];
                    if slot.load(Relaxed) == key {
                        // Only this entry holds `v`'s final claim: no one
                        // else marks it or reads the cleared slot as theirs.
                        slot.store(0, Relaxed);
                        marks.mark(v, frontier[(u32::MAX - key) as usize]);
                        won.push(v);
                    }
                }
                won
            })
            .collect();
        for part in parts {
            next.extend_from_slice(&part);
        }
        lo = hi;
    }
}

/// Search states for a parallel loop over many sources, each task borrowing
/// one for a search.
///
/// `map_init(|| Frontier::new(n), ..)` builds a state for every piece rayon
/// splits the loop into, and it splits again each time a piece is stolen: far
/// more pieces than threads. Every state holds a flag per node, so on a large
/// graph that is many n-sized arrays allocated (and, once searched, written).
/// Here a state goes back to the pool when its search ends, so there are at
/// most as many as searches running at once: one per thread, as a search
/// from this pool never waits on the pool's other tasks.
pub(crate) struct FrontierPool {
    n: usize,
    idle: std::sync::Mutex<Vec<Frontier>>,
}

impl FrontierPool {
    /// A pool of states for a graph of `n` nodes; none is built until used.
    pub(crate) fn new(n: usize) -> Self {
        FrontierPool {
            n,
            idle: std::sync::Mutex::new(Vec::new()),
        }
    }

    /// `f` over a state that is fresh or reset. `f` must leave it reset.
    /// What `f` returns cannot depend on which state it got: a reset state
    /// searches as a fresh one does.
    pub(crate) fn with<R>(&self, f: impl FnOnce(&mut Frontier) -> R) -> R {
        let idle = self.idle.lock().unwrap().pop();
        let mut search = idle.unwrap_or_else(|| Frontier::new(self.n));
        let result = f(&mut search);
        self.idle.lock().unwrap().push(search);
        result
    }

    /// The number of states built so far (all idle between searches).
    #[cfg(test)]
    pub(crate) fn built(&self) -> usize {
        self.idle.lock().unwrap().len()
    }
}

/// Whether one of `v`'s neighbours in `adj`, over a kept edge, is set in
/// `bits`. Stops at the first.
#[inline]
fn reaches(adj: &Adjacency, v: u32, mask: Option<&EdgeMask>, bits: &[u64]) -> bool {
    let set = |u: u32| bits[u as usize >> 6] >> (u & 63) & 1 == 1;
    match mask {
        None => adj.any_neighbor(v, set),
        Some(m) => {
            let ids = adj.edge_ids(v);
            let mut k = 0;
            adj.any_neighbor(v, |u| {
                let e = ids[k];
                k += 1;
                set(u) && m.keep(e)
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// splitmix64.
    fn next(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn random(n: usize, m: usize, seed: u64) -> (Topology, EdgeMask) {
        let mut st = seed;
        let (src, dst): (Vec<u32>, Vec<u32>) = (0..m)
            .map(|_| {
                (
                    (next(&mut st) % n as u64) as u32,
                    (next(&mut st) % n as u64) as u32,
                )
            })
            .unzip();
        let keep: Vec<bool> = (0..m).map(|_| !next(&mut st).is_multiple_of(3)).collect();
        (Topology::build(n, src, dst), EdgeMask::from_bools(&keep))
    }

    /// Each level, sorted, from `seeds` to depth `k`.
    fn levels(
        t: &Topology,
        mask: Option<&EdgeMask>,
        seeds: &[u32],
        k: u32,
        dir: Direction,
        policy: Policy,
        parallel: bool,
    ) -> Vec<Vec<u32>> {
        let mut f = Frontier::make(t.n_nodes(), parallel, !parallel).with_policy(policy);
        f.start(t, dir, seeds);
        let mut out = vec![{
            let mut l = f.level().to_vec();
            l.sort_unstable();
            l
        }];
        for _ in 0..k {
            if !f.advance(t, dir, mask) {
                break;
            }
            let mut l = f.level().to_vec();
            l.sort_unstable();
            out.push(l);
        }
        out
    }

    #[test]
    fn every_policy_finds_the_same_levels() {
        // Sparse with many isolated nodes, and dense; sizes on either side of
        // the parallel threshold.
        for (n, m) in [(300, 200), (300, 3000), (70_000, 60_000), (70_000, 500_000)] {
            let (t, mask) = random(n, m, n as u64 ^ m as u64);
            for dir in [Direction::Out, Direction::In, Direction::Both] {
                for mk in [None, Some(&mask)] {
                    for seeds in [vec![0u32], vec![3, 3, 1, n as u32 + 5]] {
                        let want = levels(&t, mk, &seeds, 1000, dir, Policy::TopDown, false);
                        for (policy, parallel) in [
                            (Policy::BottomUp, false),
                            (Policy::BottomUp, true),
                            (Policy::Auto, false),
                            (Policy::Auto, true),
                        ] {
                            let got = levels(&t, mk, &seeds, 1000, dir, policy, parallel);
                            assert_eq!(got, want, "n={n} m={m} {dir:?} {policy:?} {parallel}");
                        }
                    }
                }
            }
        }
    }

    /// `f` on a pool of `threads` threads (on the calling thread without
    /// `rayon`).
    fn on_pool<T: Send>(threads: usize, f: impl FnOnce() -> T + Send) -> T {
        #[cfg(feature = "rayon")]
        return rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .unwrap()
            .install(f);
        #[cfg(not(feature = "rayon"))]
        {
            let _ = threads;
            f()
        }
    }

    /// A multigraph skewed towards a few hubs scattered over the ids, with
    /// self-loops, repeated edges and nodes with no edge, in the plain and
    /// the compressed layout, and a mask.
    fn skewed(n: u32, m: usize, seed: u64) -> ([Topology; 2], EdgeMask) {
        let mut st = seed;
        let pick = |st: &mut u64| {
            let x = (next(st) % (1 << 20)) as f64 / (1 << 20) as f64;
            let rank = (x * x * x * (n - n / 8) as f64) as u64;
            (rank.wrapping_mul(0x9E37_79B9) % u64::from(n)) as u32
        };
        let mut src = Vec::with_capacity(m);
        let mut dst = Vec::with_capacity(m);
        while src.len() < m {
            let (s, d) = (pick(&mut st), pick(&mut st));
            match next(&mut st) % 16 {
                0 => {
                    src.push(s);
                    dst.push(s);
                }
                1 => {
                    src.extend([s, s, s]);
                    dst.extend([d, d, d]);
                }
                _ => {
                    src.push(s);
                    dst.push(d);
                }
            }
        }
        let keep: Vec<bool> = (0..src.len())
            .map(|_| !next(&mut st).is_multiple_of(3))
            .collect();
        let plain = Topology::build(n as usize, src.clone(), dst.clone());
        let packed = Topology::build(n as usize, src, dst).compressed(None);
        ([plain, packed], EdgeMask::from_bools(&keep))
    }

    /// One top-down step as one thread takes it: the next level in the order
    /// found, and each node's parent plus one written to `parent`.
    fn serial_step(
        t: &Topology,
        dir: Direction,
        mask: Option<&EdgeMask>,
        frontier: &[u32],
        parent: &mut [u32],
    ) -> Vec<u32> {
        let mut found = Vec::new();
        for &u in frontier {
            t.for_each_neighbor(u, dir, mask, |v| {
                if parent[v as usize] == 0 {
                    parent[v as usize] = u + 1;
                    found.push(v);
                }
            });
        }
        found
    }

    #[test]
    fn a_parallel_top_down_step_is_the_serial_one() {
        for (n, m, seed) in [(40u32, 300, 1), (700, 6000, 2), (5000, 30_000, 3)] {
            let (layouts, mask) = skewed(n, m, seed);
            for (t, threads) in layouts.iter().zip([[1, 3], [2, 8]]) {
                // Built before the pools' tasks ask for it.
                t.incoming();
                for dir in [Direction::Out, Direction::In, Direction::Both] {
                    for mk in [None, Some(&mask)] {
                        for seeds in [vec![0u32], vec![n - 1, 5, 17, 6]] {
                            for threads in threads {
                                let what = format!("n={n} {dir:?} {seeds:?} {threads} threads");
                                on_pool(threads, || {
                                    let mut want_parent = vec![0u32; n as usize];
                                    for &s in &seeds {
                                        want_parent[s as usize] = s + 1;
                                    }
                                    let mut parent = want_parent.clone();
                                    let mut frontier = seeds.clone();
                                    let mut claim = Vec::new();
                                    let mut levels = 0;
                                    while !frontier.is_empty() {
                                        let want =
                                            serial_step(t, dir, mk, &frontier, &mut want_parent);
                                        let mut got = Vec::new();
                                        top_down_parallel(
                                            t,
                                            dir,
                                            mk,
                                            &frontier,
                                            &mut claim,
                                            &Parents(atomic_u32s(&mut parent)),
                                            &mut got,
                                        );
                                        assert_eq!(got, want, "{what}, level {levels}");
                                        assert_eq!(parent, want_parent, "{what}, level {levels}");
                                        assert!(claim.iter().all(|&c| c == 0), "{what}");
                                        frontier = got;
                                        levels += 1;
                                    }
                                    assert!(levels > 2, "{what}: a search of several levels");
                                });
                            }
                        }
                    }
                }
            }
        }
    }

    /// Every level of a search, in the order found, and the visited flags.
    fn ordered_levels(
        t: &Topology,
        mask: Option<&EdgeMask>,
        seeds: &[u32],
        dir: Direction,
        mut f: Frontier,
    ) -> (Vec<Vec<u32>>, Vec<bool>) {
        f.start(t, dir, seeds);
        let mut out = vec![f.level().to_vec()];
        while f.advance(t, dir, mask) {
            out.push(f.level().to_vec());
        }
        (out, f.into_visited())
    }

    #[test]
    fn a_search_split_across_threads_finds_each_level_in_the_same_order() {
        // Sizes on either side of the bottom-up step's parallel threshold.
        for (n, m, seed) in [(700u32, 6000, 4), (70_000, 400_000, 5)] {
            let (layouts, mask) = skewed(n, m, seed);
            for t in &layouts {
                t.incoming();
                for dir in [Direction::Out, Direction::In, Direction::Both] {
                    for mk in [None, Some(&mask)] {
                        for policy in [Policy::TopDown, Policy::Auto] {
                            let seeds = [3u32, n - 1, 3];
                            let serial = Frontier::make(n as usize, false, true);
                            let want =
                                ordered_levels(t, mk, &seeds, dir, serial.with_policy(policy));
                            for threads in [1, 2, 3, 8] {
                                let got = on_pool(threads, || {
                                    let split = Frontier::once(n as usize)
                                        .with_policy(policy)
                                        .with_top_down_min(1);
                                    ordered_levels(t, mk, &seeds, dir, split)
                                });
                                assert!(
                                    got == want,
                                    "n={n} {dir:?} {policy:?} masked={} {threads} threads",
                                    mk.is_some()
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn visited_flags_end_at_the_last_node() {
        // Node counts around a word of flags: a bottom-up step must not find
        // the bits past the last node.
        for n in [1u32, 63, 64, 65, 127, 128, 130] {
            let t = Topology::build(n as usize, (1..n).collect(), vec![0; n as usize - 1]);
            let mut f = Frontier::new(n as usize).with_policy(Policy::BottomUp);
            f.start(&t, Direction::In, &[0]);
            assert_eq!(f.advance(&t, Direction::In, None), n > 1);
            assert_eq!(f.level(), (1..n).collect::<Vec<u32>>());
            assert!(!f.advance(&t, Direction::In, None));
            f.reset();
            assert!(f.visited.iter().all(|&w| w == 0));
            f.start(&t, Direction::Out, &[n - 1]);
            f.advance(&t, Direction::Out, None);
            let reached = f.into_visited();
            assert_eq!(reached.len(), n as usize);
            assert_eq!(reached.iter().filter(|&&r| r).count(), 2.min(n as usize));
        }
    }

    #[test]
    fn a_bottom_up_level_is_in_node_order_and_reset_clears_it() {
        // 0 -> {5, 3, 4}: top-down finds them in edge order, bottom-up in id order.
        let t = Topology::build(6, vec![0, 0, 0], vec![5, 3, 4]);
        let mut f = Frontier::new(6).with_policy(Policy::BottomUp);
        f.start(&t, Direction::Out, &[0]);
        assert!(f.advance(&t, Direction::Out, None));
        assert_eq!(f.level(), [3, 4, 5]);
        assert!(!f.advance(&t, Direction::Out, None));
        f.reset();
        assert!(f.bits.iter().all(|&w| w == 0));
        let mut f2 = Frontier::new(6).with_policy(Policy::TopDown);
        f2.start(&t, Direction::Out, &[0]);
        f2.advance(&t, Direction::Out, None);
        assert_eq!(f2.level(), [5, 3, 4]);
        // Reused after a reset, the state searches again from scratch.
        f.start(&t, Direction::In, &[4]);
        assert!(f.advance(&t, Direction::In, None));
        assert_eq!(f.level(), [0]);
        assert!(f.into_visited() == [true, false, false, false, true, false]);
    }

    #[test]
    fn a_pool_builds_no_more_states_than_threads() {
        let (t, _) = random(3000, 12_000, 11);
        let sources: Vec<u32> = (0..3000).collect();
        let reach = |f: &mut Frontier, s: u32| {
            f.start(&t, Direction::Out, &[s]);
            let mut found = Vec::new();
            while f.advance(&t, Direction::Out, None) {
                found.extend_from_slice(f.level());
            }
            f.reset();
            found
        };
        let pool = FrontierPool::new(3000);
        let got: Vec<Vec<u32>> = sources
            .par_iter()
            .map(|&s| pool.with(|f| reach(f, s)))
            .collect();
        assert!((1..=current_num_threads()).contains(&pool.built()));
        // A borrowed state finds what a fresh one does, in the same order.
        for (&s, found) in sources.iter().zip(&got).step_by(97) {
            assert_eq!(found, &reach(&mut Frontier::new(3000), s));
        }
    }

    #[test]
    fn out_stays_top_down_without_a_cheap_in_adjacency() {
        // A star: the rule would go bottom-up at once, but direction `Out` on
        // a graph whose transpose is not built must not build one.
        let n = 2000u32;
        let t = Topology::build(n as usize, vec![0; 1999], (1..n).collect());
        let mut f = Frontier::new(n as usize);
        f.start(&t, Direction::Out, &[0]);
        f.advance(&t, Direction::Out, None);
        assert!(!f.bottom_up);
        assert!(t.incoming_if_built().is_none());
        // Once it is built, the same search goes bottom-up.
        t.incoming();
        let mut f = Frontier::new(n as usize);
        f.start(&t, Direction::Out, &[0]);
        f.advance(&t, Direction::Out, None);
        assert!(f.bottom_up);
        assert_eq!(f.level().len(), 1999);
    }
}
