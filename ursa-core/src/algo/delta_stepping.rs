//! Delta-stepping (URSA-105): the parallel half of the weighted single-source
//! searches, [`super::dijkstra_distances`] and the weighted
//! [`super::distances`].
//!
//! Dijkstra settles one node at a time, the nearest first, so it runs on one
//! thread. Delta-stepping (Meyer and Sanders, *Δ-stepping: a parallelizable
//! shortest path algorithm*, J. Algorithms 2003) keeps the nodes reached in
//! **bins** of distances `delta` wide and relaxes the edges of a whole bin
//! at once, on every thread, again for the nodes that moved within the bin,
//! until the bin is empty. A node may be relaxed more than once, from a
//! distance a later step lowers; that is the price of the parallel step.
//!
//! **The distances are Dijkstra's, bit for bit**, on any number of threads
//! and for any `delta`. A path's length is its weights added up in `f64`
//! from the source on, in both algorithms, so there is no order of summation
//! to differ in. Rounded addition is monotone (`a <= b` gives `a + w <= b +
//! w`), and a weight is at least zero (`a + w >= a`). So both end at the same
//! value, the least such sum over the paths to a node: every value a node is
//! given here is the sum along some path, and when the bins are empty no edge
//! lowers any. Which path a node was last lowered over does depend on the
//! schedule, so nothing here records it; [`tight_tree`] reads the paths off
//! the final distances.
//!
//! **`delta`** comes from the weights and the degrees ([`plan`]): the width
//! under which an average node has [`LIGHT_EDGES`] edges.
//!
//! **A search starts as Dijkstra** and comes here only once it has read
//! some number of edges ([`Handover`]), with what it has settled and
//! queued: a small graph, or a neighbourhood within a cut-off, never pays
//! for a pass over the weights or a fork.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;

use super::frontier::atomic_u32s;
use crate::parallel::*;
use crate::prefetch::prefetch;
use crate::topology::{Adjacency, Direction, EdgeMask, Topology};

/// The edges a search reads as Dijkstra before it goes on here, where the
/// graph is large enough for its kernel (the next two). On R-MAT, random and
/// grid graphs of 500k to 16M edges, on one and on four threads, a handover
/// at 2^16 edges was at least as fast as any later one wherever handing over
/// paid at all: a late one pays for both halves.
const HANDOVER: u64 = 1 << 16;
/// And at least one in this many of the graph's edges, as [`plan`] reads
/// every weight.
const HANDOVER_SHARE: u64 = 64;
/// The fewest edges of a graph on which [`super::distances()`] hands over: its
/// paths take another pass over the edges ([`tight_tree`]) and a sort, which
/// cost 15% on an R-MAT graph of 500k edges and were paid for at 700k to 1M.
pub(crate) const TREE_MIN_GRAPH: u64 = 1_000_000;
/// The fewest entries in Dijkstra's queue with which it hands over, asked once.
/// A grid's frontier is a thin line: its queue is short, so Dijkstra is cheap,
/// and the tree is many levels too small to share. Grids of 4M and 8M edges
/// took 1.2 to 1.4 times the CPU time handed over, and most when they were
/// handed over late, as their queue grew; on R-MAT and random graphs the queue
/// is far past this by then.
pub(crate) const TREE_MIN_QUEUE: usize = 1 << 11;
/// As [`TREE_MIN_GRAPH`], for [`super::shortest_path_weighted`], which takes
/// another pass too ([`first_settled_parents`]) and may meet its target at
/// any moment: on one thread 1.1 to 1.6 times as long handed over at 1M and
/// 1.5M edges, about as long at 2M, and shorter from there on.
pub(crate) const PATH_MIN_GRAPH: u64 = 2_000_000;
/// The edges of an average node that are to weigh at most `delta`: one, so
/// that paths of light edges alone tend to die out rather than branch (see
/// [`plan`]).
const LIGHT_EDGES: f64 = 1.0;
/// The bins of a window; a node further out waits until the window moves.
/// This and the next three are small in the tests, so that their graphs take
/// many windows and many parallel steps.
const BINS: usize = if cfg!(test) { 64 } else { 1024 };
/// The entries a task relaxes.
const CHUNK: usize = if cfg!(test) { 4 } else { 64 };
/// A step of fewer entries than this runs on the calling thread.
const PARALLEL_MIN: usize = if cfg!(test) { 16 } else { 512 };
/// A task goes on with the nodes it moved within the bin itself while they
/// are at most this many, rather than leave them to another step.
const FUSE_MAX: usize = if cfg!(test) { 8 } else { 1024 };
/// The steps such a task goes on for.
const FUSE_STEPS: usize = 64;
/// The nodes relaxed, over and again, per node of the graph before the bins
/// are taken to be too wide.
const PATIENCE: usize = 4;
/// How many edges ahead the distances and the weights are asked for.
const AHEAD: usize = 16;
/// The weights sampled for `delta`.
const SAMPLE: usize = 1 << 14;
/// The elements one task of a pass over an array reads.
const PASS: usize = 1 << 16;

/// A fixed handover overriding the default (0: none). See
/// [`set_delta_stepping_min_edges`].
static FIXED_HANDOVER: AtomicU64 = AtomicU64::new(0);

/// Fix the edges a weighted search reads as Dijkstra before it goes on in
/// parallel (`None`: back to the default; `u64::MAX`: never). Process-wide;
/// for tests that check the output does not depend on it, and for timing, not
/// for tuning.
#[doc(hidden)]
pub fn set_delta_stepping_min_edges(edges: Option<u64>) {
    FIXED_HANDOVER.store(edges.map_or(0, |e| e.max(1)), Relaxed);
}

/// When a search that began as Dijkstra goes on here: once it has read
/// `edges` edges (`u64::MAX`: never), if it then holds `queued` queue entries.
#[derive(Clone, Copy)]
pub(crate) struct Handover {
    pub(crate) edges: u64,
    pub(crate) queued: usize,
}

impl Handover {
    pub(crate) const NEVER: Handover = Handover::after(u64::MAX);

    /// After this many edges, however short the queue.
    pub(crate) const fn after(edges: u64) -> Self {
        Handover { edges, queued: 0 }
    }

    /// Whether to hand over now: `left` is what is left of [`Self::edges`],
    /// and `queue` the entries queued. Yes at most once, as a search that has
    /// come this far without is better off as it is.
    #[inline]
    pub(crate) fn due(self, left: &mut u64, queue: usize) -> bool {
        if *left != 0 {
            return false;
        }
        *left = u64::MAX;
        queue >= self.queued
    }

    /// For a search of this graph by a kernel that hands over on graphs of
    /// `min_graph` edges or more, with `queued` queue entries or more. The
    /// same on one thread as on many: it takes less CPU time than Dijkstra
    /// too, as it has no heap and can ask for memory ahead of its reads.
    pub(crate) fn of(topo: &Topology, min_graph: u64, queued: usize) -> Self {
        let m = topo.n_edges() as u64;
        match FIXED_HANDOVER.load(Relaxed) {
            0 if m < min_graph => Self::NEVER,
            0 => Handover {
                edges: HANDOVER.max(m / HANDOVER_SHARE),
                queued,
            },
            fixed => Self::after(fixed),
        }
    }
}

/// The adjacencies `dir` walks, with their edge ids built.
fn adjacencies(topo: &Topology, dir: Direction) -> (&Adjacency, Option<&Adjacency>) {
    let sides = match dir {
        Direction::Out => (topo.out(), None),
        Direction::In => (topo.incoming(), None),
        Direction::Both => (topo.out(), Some(topo.incoming())),
    };
    sides.0.edge_ids.get();
    if let Some(second) = sides.1 {
        second.edge_ids.get();
    }
    sides
}

/// The edges a node's relaxation reads.
#[inline]
pub(crate) fn edges_of(topo: &Topology, dir: Direction, u: u32) -> u64 {
    let deg = |adj: &Adjacency| adj.degree(u) as u64;
    match dir {
        Direction::Out => deg(topo.out()),
        Direction::In => deg(topo.incoming()),
        Direction::Both => deg(topo.out()) + deg(topo.incoming()),
    }
}

/// What [`plan`] found of a search's weights.
pub(crate) struct Plan {
    /// The bin width.
    pub(crate) delta: f64,
    /// Whether some weight is zero.
    pub(crate) zeros: bool,
}

/// The bin width for these weights, or `None` if the search must stay
/// Dijkstra: a weight is negative, NaN or infinite, or so large that a path's
/// sum could overflow (the argument in the module docs needs none of these).
///
/// Meyer and Sanders bound the repeated work by the paths of light edges
/// (weight at most `delta`), which stay short while a node has a constant
/// number of light edges, whatever the graph: `delta = Θ(1 / degree)` for
/// weights uniform in `0..1`. The constant matters: past about one light
/// edge a node such paths go on branching and run through the whole graph,
/// and with weights over many orders of magnitude a node is then lowered
/// over and over (a grid with log-normal weights took 0.12 s of CPU time at
/// one or two light edges a node, and 57 s at four). Here it is read off the
/// weights instead of assuming their shape: the average node (of those with an
/// edge, over kept edges) has [`LIGHT_EDGES`] edges of weight at most `delta`, so `delta` is
/// that quantile, `LIGHT_EDGES / degree`, of the positive weights. A
/// quantile, unlike the mean, is not moved by a few huge weights, nor put
/// below the smallest weight when all are far from zero. When the degree is
/// below twice [`LIGHT_EDGES`], `delta` stops at the median: a sparse graph
/// may have a dense part, whose edges would all be light. ([`finish`] cuts
/// the bins if they are too wide even so.)
///
/// The quantile is of an even sample of the rows, the same on every run.
pub(crate) fn plan(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    weights: &[f64],
    dir: Direction,
) -> Option<Plan> {
    let (least, greatest) = weights
        .par_chunks(PASS)
        .map(|part| {
            let (mut least, mut most) = (f64::INFINITY, 0.0f64);
            let mut fine = true;
            for &w in part {
                fine &= w >= 0.0;
                least = least.min(w);
                most = most.max(w);
            }
            (least, if fine { most } else { f64::INFINITY })
        })
        .collect::<Vec<(f64, f64)>>()
        .into_iter()
        .fold((f64::INFINITY, 0.0f64), |a, b| (a.0.min(b.0), a.1.max(b.1)));
    if greatest >= f64::MAX / (topo.n_nodes() as f64 + 1.0) {
        return None;
    }

    let (first, second) = adjacencies(topo, dir);
    let linked: usize = [Some(first), second]
        .into_iter()
        .flatten()
        .map(|adj| {
            let ends = &adj.offsets[1..];
            let starts = &adj.offsets[..ends.len()];
            starts
                .par_chunks(PASS)
                .zip(ends.par_chunks(PASS))
                .map(|(a, b)| a.iter().zip(b).filter(|(a, b)| a != b).count())
                .sum::<usize>()
        })
        .max()
        .unwrap_or(0);
    let kept = mask.map_or(topo.n_edges(), |m| m.n_kept());
    let slots = kept as f64 * if dir == Direction::Both { 2.0 } else { 1.0 };
    let degree = (slots / linked.max(1) as f64).max(f64::MIN_POSITIVE);

    let mut sample: Vec<f64> = weights
        .iter()
        .step_by(weights.len().div_ceil(SAMPLE).max(1))
        .copied()
        .filter(|&w| w > 0.0)
        .collect();
    sample.sort_unstable_by(f64::total_cmp);
    let share = (LIGHT_EDGES / degree).min(0.5);
    let delta = match sample.first() {
        None => 1.0,
        Some(_) => sample[(sample.len() as f64 * share) as usize],
    };
    Some(Plan {
        // Wide enough that its reciprocal is finite, and finite itself.
        delta: delta.clamp(1e-300, 1e300),
        zeros: least == 0.0,
    })
}

/// A node, and the distance it was given when it was queued: out of date
/// once the node's distance is lower. A node is queued once for each distance
/// it is given, so of its entries exactly one is ever current.
type Entry = (f64, u32);

/// The distances a window of bins covers, `delta` each from `base` on.
#[derive(Clone, Copy)]
struct Window {
    base: f64,
    per: f64,
}

impl Window {
    /// The bin of distance `d >= base` ([`BINS`] or more: past the window).
    /// Rounding may put a distance in the bin beside its own, but never a
    /// greater distance in a lower bin, which is all the search needs.
    #[inline(always)]
    fn bin(self, d: f64) -> usize {
        ((d - self.base) * self.per) as usize
    }
}

/// One thread's queued nodes.
struct Bins {
    bins: Vec<Vec<Entry>>,
    /// Those past the window.
    far: Vec<Entry>,
    /// The nodes relaxed in this window, each time counted.
    work: usize,
}

impl Bins {
    fn new() -> Self {
        Bins {
            bins: vec![Vec::new(); BINS],
            far: Vec::new(),
            work: 0,
        }
    }

    #[inline(always)]
    fn push(&mut self, window: Window, entry: Entry) {
        match self.bins.get_mut(window.bin(entry.0)) {
            Some(bin) => bin.push(entry),
            None => self.far.push(entry),
        }
    }
}

/// The last [`AHEAD`] edges put in, each to come out that many edges later.
struct Delay<T> {
    slots: [T; AHEAD],
    count: usize,
}

impl<T: Copy + Default> Delay<T> {
    fn new() -> Self {
        Delay {
            slots: [T::default(); AHEAD],
            count: 0,
        }
    }

    /// Put `x` in; the one that has waited its turn comes out.
    #[inline(always)]
    fn pass(&mut self, x: T) -> Option<T> {
        let slot = &mut self.slots[self.count % AHEAD];
        let due = std::mem::replace(slot, x);
        self.count += 1;
        (self.count > AHEAD).then_some(due)
    }

    /// Those still waiting, the oldest first.
    fn rest(&self) -> impl Iterator<Item = T> + '_ {
        (self.count.saturating_sub(AHEAD)..self.count).map(|k| self.slots[k % AHEAD])
    }
}

/// An edge under way.
#[derive(Clone, Copy, Default)]
struct Step {
    from: u32,
    to: u32,
    /// The edge's row.
    row: u32,
    /// The distance of `from`.
    d: f64,
}

/// How far a search goes.
#[derive(Clone, Copy)]
pub(crate) enum Limit {
    /// To this distance (infinity: to every node it reaches).
    Distance(f64),
    /// To the distance of this node: as the search finds nearer ways to it,
    /// it leaves out what is further.
    Node(u32),
}

/// What every task of a search reads, and the distances they lower.
struct Search<'a> {
    first: &'a Adjacency,
    second: Option<&'a Adjacency>,
    mask: Option<&'a EdgeMask>,
    weights: &'a [f64],
    limit: Limit,
    /// Each node's distance as its bits, which order as the distances do
    /// (none is negative).
    dist: &'a [AtomicU64],
}

impl Search<'_> {
    #[inline(always)]
    fn at(&self, v: u32) -> f64 {
        f64::from_bits(self.dist[v as usize].load(Relaxed))
    }

    /// No distance past this one is needed.
    fn limit(&self) -> f64 {
        match self.limit {
            Limit::Distance(d) => d,
            Limit::Node(v) => self.at(v),
        }
    }

    /// The edges of the current `entries`, to `f`, each once its end's
    /// distance and its weight have been asked for a few edges ahead. An edge
    /// whose end is no further than its start (`skip`) stops before its
    /// weight is read: no weight is negative, so it lowers nothing. Returns
    /// how many entries were current.
    #[inline(always)]
    fn edges(
        &self,
        entries: impl Iterator<Item = Entry> + Clone,
        skip: impl Fn(f64, f64) -> bool,
        mut f: impl FnMut(Step, f64),
    ) -> usize {
        let mut current = 0;
        let mut ends = Delay::<Step>::new();
        let mut rows = Delay::<Step>::new();
        let mut weigh = |s: Step| f(s, s.d + self.weights[s.row as usize]);
        let mut look = |s: Step, rows: &mut Delay<Step>| {
            if !skip(self.at(s.to), s.d) {
                prefetch(self.weights, s.row as usize);
                if let Some(due) = rows.pass(s) {
                    weigh(due);
                }
            }
        };
        let mut ahead = entries.clone().skip(AHEAD / 2);
        for (d, u) in entries {
            if let Some((_, next)) = ahead.next() {
                prefetch(self.dist, next as usize);
                prefetch(&self.first.offsets, next as usize);
            }
            if self.at(u) != d {
                continue;
            }
            current += 1;
            for adj in [Some(self.first), self.second].into_iter().flatten() {
                adj.for_each_neighbor_row(u, |v, e| {
                    if self.mask.is_none_or(|m| m.keep(e)) {
                        prefetch(self.dist, v as usize);
                        if let Some(due) = ends.pass(Step {
                            from: u,
                            to: v,
                            row: e,
                            d,
                        }) {
                            look(due, &mut rows);
                        }
                    }
                });
            }
        }
        for s in ends.rest() {
            look(s, &mut rows);
        }
        for s in rows.rest() {
            weigh(s);
        }
        current
    }

    /// Relax the edges of the current `entries`; the nodes that come nearer
    /// are queued in `bins`.
    fn relax(&self, entries: &[Entry], window: Window, bins: &mut Bins) {
        let limit = self.limit();
        bins.work += self.edges(
            entries.iter().copied().filter(|&(d, _)| d <= limit),
            |to, from| to <= from,
            |step, nd| {
                let slot = &self.dist[step.to as usize];
                if nd < f64::from_bits(slot.load(Relaxed))
                    && nd <= limit
                    && nd < f64::from_bits(slot.fetch_min(nd.to_bits(), Relaxed))
                {
                    bins.push(window, (nd, step.to));
                }
            },
        );
    }

    /// [`Self::relax`], and then the nodes it moved within bin `b`, while
    /// they are few.
    fn relax_on(&self, entries: &[Entry], window: Window, b: usize, bins: &mut Bins, max: usize) {
        self.relax(entries, window, bins);
        for _ in 0..FUSE_STEPS {
            if !(1..=max).contains(&bins.bins[b].len()) {
                break;
            }
            let more = std::mem::take(&mut bins.bins[b]);
            self.relax(&more, window, bins);
        }
    }
}

/// `xs`, to be read and written from several threads.
fn atomic_f64s(xs: &mut [f64]) -> &[AtomicU64] {
    const {
        assert!(align_of::<AtomicU64>() == align_of::<f64>());
        assert!(size_of::<AtomicU64>() == size_of::<f64>());
    }
    // SAFETY: the sizes and alignments are equal (above), every bit pattern
    // is a value of both, and the exclusive borrow lasts as long as the
    // shared one returned.
    unsafe { &*(xs as *mut [f64] as *const [AtomicU64]) }
}

/// Give the nodes no edge has reached (`parent` 0) the distance infinity, as
/// [`finish`] expects of a search whose scratch is zero until it is reached.
pub(crate) fn unreached_to_infinity(dist: &mut [f64], parent: &[u32]) {
    dist.par_chunks_mut(PASS)
        .zip(parent.par_chunks(PASS))
        .for_each(|(dist, parent)| {
            for (d, &p) in dist.iter_mut().zip(parent) {
                if p == 0 {
                    *d = f64::INFINITY;
                }
            }
        });
}

/// Finish a search that Dijkstra began: lower `dist` to the distances from
/// its source, at most `limit`.
///
/// `dist` holds what Dijkstra has: a settled node's distance, a queued
/// node's distance so far, and infinity elsewhere (and none is `-0.0`).
/// `queued` holds at least every node that is reached but not settled, with
/// that distance; entries out of date are passed over. `delta` is
/// [`plan`]'s. Returns how many nodes it relaxed, each time counted.
#[allow(clippy::too_many_arguments)]
pub(crate) fn finish(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    weights: &[f64],
    dir: Direction,
    limit: Limit,
    delta: f64,
    dist: &mut [f64],
    queued: Vec<Entry>,
) -> usize {
    let (first, second) = adjacencies(topo, dir);
    let search = Search {
        first,
        second,
        mask,
        weights,
        limit,
        dist: atomic_f64s(dist),
    };
    let mut delta = delta;
    let mut far = queued;
    // A node is queued by an edge, so no more nodes than edges are.
    let slots = first.n_slots() + second.map_or(0, Adjacency::n_slots);
    let patience = PATIENCE * topo.n_nodes().min(slots + 1);
    // The nodes relaxed since the start, or since the bins were last cut.
    let mut spent = 0;
    let mut total = 0;
    let mut own: Vec<Mutex<Bins>> = (0..current_num_threads())
        .map(|_| Mutex::new(Bins::new()))
        .collect();
    loop {
        // The next window starts at the nearest node still queued.
        far.retain(|&(d, v)| search.at(v) == d);
        let Some(base) = far.iter().map(|e| e.0).min_by(f64::total_cmp) else {
            return total;
        };
        let window = Window {
            base,
            per: 1.0 / delta,
        };
        let waiting = far.len();
        let bins = own[0].get_mut().unwrap();
        for entry in far.drain(..) {
            bins.push(window, entry);
        }

        let mut too_wide = false;
        'window: for b in 0..BINS {
            loop {
                let work: usize = own.iter_mut().map(|x| x.get_mut().unwrap().work).sum();
                if spent + work > patience {
                    too_wide = true;
                    break 'window;
                }
                let step: Vec<Vec<Entry>> = own
                    .iter_mut()
                    .map(|bins| std::mem::take(&mut bins.get_mut().unwrap().bins[b]))
                    .filter(|part| !part.is_empty())
                    .collect();
                let entries: usize = step.iter().map(Vec::len).sum();
                if entries == 0 {
                    break;
                }
                if entries < PARALLEL_MIN {
                    let bins = own[0].get_mut().unwrap();
                    for part in &step {
                        search.relax_on(part, window, b, bins, PARALLEL_MIN);
                    }
                    continue;
                }
                let tasks: Vec<&[Entry]> = step.iter().flat_map(|p| p.chunks(CHUNK)).collect();
                tasks.par_iter().for_each(|entries| {
                    // Each thread's own, and nothing under the lock waits on
                    // another task, so it is never contended.
                    let mut bins = own[worker_index()].lock().unwrap();
                    search.relax_on(entries, window, b, &mut bins, FUSE_MAX);
                });
            }
        }

        let mut work = 0;
        for bins in &mut own {
            let bins = bins.get_mut().unwrap();
            far.append(&mut bins.far);
            work += std::mem::take(&mut bins.work);
        }
        spent += work;
        total += work;
        if too_wide {
            // The nodes of a bin are relaxed again and again, from distances
            // that later steps lower: a part of the graph has far more light
            // edges per node than the average that `delta` was set by. The
            // same nodes go into narrower bins. In the end a bin holds one
            // distance, and the search is Dijkstra's.
            for bins in &mut own {
                for bin in &mut bins.get_mut().unwrap().bins {
                    far.append(bin);
                }
            }
            delta = (delta / 8.0).max(1e-300);
            spent = 0;
        } else if work < waiting.max(BINS) {
            // Moving the window reads every bin and every node queued past
            // it. When that is more than the window relaxed (weights over
            // many orders of magnitude, with far more bins than nodes), the
            // next bins are wider, so the passes stay few: the width doubles,
            // or the pass is paid for.
            delta = (delta * 2.0).min(1e300);
        }
    }
}

/// The paths of [`super::distances()`] read off the final distances `dist`
/// (infinity: not reached).
///
/// An edge `u -> v` is **tight** when `dist[u] + w == dist[v]`: the last step
/// of a shortest path. The fewest edges on a shortest path to `v` is then
/// `v`'s level in a breadth-first search over the tight edges, and its
/// predecessor by the rule is, of the nodes one level up with a tight edge to
/// it, the one first in node order: both are functions of the distances, so
/// of the graph alone. They are Dijkstra's on the key (distance, edges): a
/// node one level up is no further and has fewer edges, so its key is lower
/// and it is settled, and offers the step, first.
///
/// (Lowering the key (distance, edges) in the search itself would not do. A
/// weight can vanish in the rounding, and then the longer distance with the
/// fewer edges gives the lower key after the step: a value that no node's
/// final key gives, left behind by a distance since lowered.)
///
/// From several sources the search over the tight edges starts from all of
/// them, at no edges each.
///
/// Returns the nodes reached, the sources first, a level after another in no
/// order within a level, with each node's number of edges plus one (0: not
/// reached) and its predecessor's original id (`u32::MAX`: none).
pub(crate) fn tight_tree(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    weights: &[f64],
    dir: Direction,
    dist: &mut [f64],
    sources: &[u32],
) -> (Vec<u32>, Vec<u32>, Vec<u32>) {
    let (first, second) = adjacencies(topo, dir);
    let search = Search {
        first,
        second,
        mask,
        weights,
        limit: Limit::Distance(f64::INFINITY),
        dist: atomic_f64s(dist),
    };
    let n = topo.n_nodes();
    let mut level = vec![0u32; n];
    let mut before = vec![u32::MAX; n];
    for &s in sources {
        level[s as usize] = 1;
    }
    let mut nodes = sources.to_vec();
    let levels = atomic_u32s(&mut level);
    let befores = atomic_u32s(&mut before);
    let (mut lo, mut depth) = (0, 1);
    while lo < nodes.len() {
        depth += 1;
        let expand = |from: &[u32]| {
            let mut found = Vec::new();
            search.edges(
                from.iter().map(|&u| (search.at(u), u)),
                |to, from| to < from,
                |step, nd| {
                    let v = step.to as usize;
                    if nd != search.at(step.to) {
                        return;
                    }
                    let mut at = levels[v].load(Relaxed);
                    if at == 0 {
                        match levels[v].compare_exchange(0, depth, Relaxed, Relaxed) {
                            Ok(_) => {
                                found.push(step.to);
                                at = depth;
                            }
                            // Another task found it, at this same level.
                            Err(now) => at = now,
                        }
                    }
                    if at == depth {
                        befores[v].fetch_min(topo.original_id(step.from), Relaxed);
                    }
                },
            );
            found
        };
        let from = &nodes[lo..];
        let found: Vec<Vec<u32>> = if from.len() < PARALLEL_MIN {
            vec![expand(from)]
        } else {
            from.par_chunks(CHUNK).map(expand).collect()
        };
        lo = nodes.len();
        for part in found {
            nodes.extend_from_slice(&part);
        }
    }
    (nodes, level, before)
}

/// Each node's parent plus one (0: none), of the shortest path from `source`
/// to `target` that [`super::shortest_path_weighted`] returns, read off the
/// final distances up to the target's, or `None` if they do not tell.
///
/// That search settles nodes in order of distance, and equal ones in order
/// of original id, and a node's parent is the first node settled that gives
/// it its distance. When every node has a tight edge from a strictly nearer
/// one, all nodes of a distance are queued before the first of them settles,
/// so they do settle in order of original id, and the parent is the least by
/// (distance, original id) among those with a tight edge. A node reached
/// only from one at its own distance (a weight of zero, or one that the
/// rounding drops) is queued later than that, and may settle out of order:
/// then this gives up, and the caller searches serially.
pub(crate) fn first_settled_parents(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    weights: &[f64],
    dir: Direction,
    dist: &mut [f64],
    source: u32,
    target: u32,
) -> Option<Vec<u32>> {
    let (first, second) = adjacencies(topo, dir);
    let search = Search {
        first,
        second,
        mask,
        weights,
        limit: Limit::Node(target),
        dist: atomic_f64s(dist),
    };
    let end = search.limit();
    let n = topo.n_nodes();
    let mut parent = vec![0u32; n];
    let parents = atomic_u32s(&mut parent);
    let key = |u: u32| (search.at(u), topo.original_id(u));
    let parts: Vec<u32> = (0..n.div_ceil(PASS) as u32).collect();
    let nodes = |part: u32| {
        let lo = part as usize * PASS;
        lo as u32..(lo + PASS).min(n) as u32
    };
    parts.par_iter().for_each(|&part| {
        search.edges(
            nodes(part)
                .map(|u| (search.at(u), u))
                .filter(|&(d, _)| d < end),
            |to, from| to <= from || to > end,
            |step, nd| {
                if nd != search.at(step.to) {
                    return;
                }
                let slot = &parents[step.to as usize];
                let mut held = slot.load(Relaxed);
                while held == 0 || (step.d, topo.original_id(step.from)) < key(held - 1) {
                    match slot.compare_exchange_weak(held, step.from + 1, Relaxed, Relaxed) {
                        Ok(_) => break,
                        Err(now) => held = now,
                    }
                }
            },
        );
    });
    let told = parts
        .par_iter()
        .map(|&part| {
            nodes(part).all(|v| {
                v == source || search.at(v) > end || parents[v as usize].load(Relaxed) != 0
            })
        })
        .collect::<Vec<bool>>();
    told.into_iter().all(|t| t).then_some(parent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::algo::bfs::{dijkstra_handing_over, weighted_path, Search as Found};
    use crate::algo::distances::dijkstra as rows;
    use crate::algo::linked::testing::next;
    use crate::topology::NodeOrder;

    /// `f` on a pool of each size, and on the calling thread.
    fn on_pools(f: impl Fn(usize) + Sync) {
        f(0);
        #[cfg(feature = "rayon")]
        for threads in [1, 8] {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap()
                .install(|| f(threads));
        }
    }

    /// Weights by kind: what the algorithm could get wrong.
    fn weights(kind: &str, m: usize, st: &mut u64) -> Vec<f64> {
        let mut unit = || (next(st) >> 11) as f64 / (1u64 << 53) as f64;
        (0..m)
            .map(|_| match kind {
                // Sums that round, so the order of adding would show.
                "uniform" => 0.1 + unit(),
                // Many equal paths.
                "ties" => 1.0 + (unit() * 3.0).floor(),
                "zeros" => (unit() * 3.0).floor(),
                "all zero" => 0.0,
                "equal" => 0.1,
                // From 1e-20 to 1e20: small ones vanish in a sum, and a path
                // spans far more bins than a window has.
                "wide" => 10f64.powf(unit() * 40.0 - 20.0),
                "far from zero" => 1000.0 + unit(),
                // No bins: the search stays as it is.
                "infinite" => [1.0, 2.0, f64::INFINITY][(unit() * 3.0) as usize],
                "nan" => [0.5, 2.0, f64::NAN][(unit() * 3.0) as usize],
                "huge" => unit() * f64::MAX,
                _ => unreachable!(),
            })
            .collect()
    }

    const KINDS: [&str; 10] = [
        "uniform",
        "ties",
        "zeros",
        "all zero",
        "equal",
        "wide",
        "far from zero",
        "infinite",
        "nan",
        "huge",
    ];

    /// `m` random edges over `n` nodes, the first tenth of the nodes far
    /// likelier (hubs), some of the rest on no edge.
    fn graph(n: usize, m: usize, st: &mut u64) -> (Vec<u32>, Vec<u32>) {
        let mut end = || {
            let within = if next(st).is_multiple_of(2) {
                n / 10
            } else {
                n
            };
            (next(st) % within.max(1) as u64) as u32
        };
        (0..m).map(|_| (end(), end())).unzip()
    }

    fn bits(xs: &[f64]) -> Vec<u64> {
        xs.iter().map(|x| x.to_bits()).collect()
    }

    /// A path and its costs' bits.
    type Route = Option<(Vec<u32>, Vec<u64>)>;

    fn route(found: Found) -> Result<Route, ()> {
        match found {
            Found::Done(path) => Ok(path.map(|(p, c)| (p, bits(&c)))),
            Found::Unsure => Err(()),
        }
    }

    /// The three weighted searches, handed over after some edges, give what
    /// Dijkstra alone does, bit for bit: every kind of weight, direction,
    /// layout, mask, cut-off and thread count.
    #[test]
    fn handed_over_searches_equal_dijkstra() {
        for (seed, n, m) in [(1, 60, 90), (2, 400, 3000), (3, 2000, 9000)] {
            for kind in KINDS {
                let mut st = seed;
                let (src, dst) = graph(n, m, &mut st);
                let w = weights(kind, m, &mut st);
                let keep: Vec<bool> = (0..m).map(|_| !next(&mut st).is_multiple_of(4)).collect();
                let mask = EdgeMask::from_bools(&keep);
                for (order, packed) in [
                    (NodeOrder::AsGiven, false),
                    (NodeOrder::InDegree, false),
                    (NodeOrder::InDegree, true),
                ] {
                    let t = Topology::build_ordered(n, src.clone(), dst.clone(), order);
                    let t = if packed { t.compressed(None) } else { t };
                    let source = t.node_of_original(1);
                    let ends = [0, n as u32 / 2].map(|o| t.node_of_original(o));
                    for dir in [Direction::Out, Direction::In, Direction::Both] {
                        let whole = dijkstra_handing_over(&t, &w, source, dir, Handover::NEVER);
                        let reached: Vec<f64> =
                            whole.iter().copied().filter(|d| d.is_finite()).collect();
                        let cut = reached.iter().sum::<f64>() / reached.len() as f64;
                        let cases = [(None, None), (Some(&mask), None), (None, Some(cut))];
                        let want = cases.map(|(mk, cut)| {
                            rows(&t, mk, &w, &[source], cut, dir, Handover::NEVER)
                        });
                        // From a set read as one source.
                        let set: Vec<u32> = [1, 3, n as u32 / 2, n as u32 - 1]
                            .map(|o| t.node_of_original(o))
                            .to_vec();
                        let from_set = cases
                            .map(|(mk, cut)| rows(&t, mk, &w, &set, cut, dir, Handover::NEVER));
                        let paths = |mk, handover| {
                            ends.map(|end| {
                                route(weighted_path(&t, mk, &w, source, end, dir, handover))
                            })
                        };
                        let routes = [None, Some(&mask)].map(|mk| paths(mk, Handover::NEVER));
                        on_pools(|threads| {
                            let at = format!("{kind} n={n} {order:?} {packed} {dir:?} {threads}");
                            for handover in [0, m as u64 / 3].map(Handover::after) {
                                assert_eq!(
                                    bits(&dijkstra_handing_over(&t, &w, source, dir, handover)),
                                    bits(&whole),
                                    "{at}"
                                );
                                for ((mk, cut), want) in cases.iter().zip(&want) {
                                    let got = rows(&t, *mk, &w, &[source], *cut, dir, handover);
                                    assert_eq!(bits(&got.distance), bits(&want.distance), "{at}");
                                    assert_eq!(got.node, want.node, "{at}");
                                    assert_eq!(got.hops, want.hops, "{at}");
                                    assert_eq!(got.predecessor, want.predecessor, "{at}");
                                }
                                // Not on the largest graph, for the time it takes.
                                let sets = cases.iter().zip(&from_set);
                                for ((mk, cut), want) in sets.filter(|_| n <= 400) {
                                    let got = rows(&t, *mk, &w, &set, *cut, dir, handover);
                                    assert_eq!(bits(&got.distance), bits(&want.distance), "{at}");
                                    assert_eq!(got.node, want.node, "{at}");
                                    assert_eq!(got.hops, want.hops, "{at}");
                                    assert_eq!(got.predecessor, want.predecessor, "{at}");
                                }
                                for (mk, want) in [None, Some(&mask)].into_iter().zip(&routes) {
                                    for (got, want) in paths(mk, handover).iter().zip(want) {
                                        // Unsure only where a weight can vanish.
                                        match got {
                                            Err(()) => assert_eq!(kind, "wide", "{at}"),
                                            got => assert_eq!(got, want, "{at}"),
                                        }
                                    }
                                }
                            }
                        });
                    }
                }
            }
        }
    }

    /// The distances do not depend on the bin width, however bad.
    #[test]
    fn any_width_gives_the_distances() {
        let mut st = 5;
        let (n, m) = (3000, 20_000);
        let (src, dst) = graph(n, m, &mut st);
        let t = Topology::build(n, src, dst);
        for kind in ["uniform", "zeros", "wide"] {
            let w = weights(kind, m, &mut st);
            let want = dijkstra_handing_over(&t, &w, 0, Direction::Out, Handover::NEVER);
            for delta in [1e-300, 1e-9, 0.01, 1.0, 1e6, 1e300] {
                on_pools(|threads| {
                    let mut dist = vec![f64::INFINITY; n];
                    dist[0] = 0.0;
                    let limit = Limit::Distance(f64::INFINITY);
                    let queued = vec![(0.0, 0)];
                    finish(
                        &t,
                        None,
                        &w,
                        Direction::Out,
                        limit,
                        delta,
                        &mut dist,
                        queued,
                    );
                    assert_eq!(bits(&dist), bits(&want), "{kind} {delta} {threads}");
                });
            }
        }
    }

    /// The shorter of two ways comes with more edges, and the difference is
    /// lost in the next sum: the row counts the edges of the shorter way, as
    /// Dijkstra does.
    #[test]
    fn a_vanishing_difference_keeps_dijkstras_path() {
        // 0 -> 2 at 1 + 2^-52, 0 -> 1 -> 2 at 1; 2 -> 3 of weight 2^60.
        let t = Topology::build(4, vec![0, 0, 1, 2], vec![2, 1, 2, 3]);
        let w = [1.0 + f64::EPSILON, 0.5, 0.5, 2f64.powi(60)];
        for handover in [0, 1, u64::MAX].map(Handover::after) {
            let d = rows(&t, None, &w, &[0], None, Direction::Out, handover);
            assert_eq!(d.node, [0, 1, 2, 3]);
            assert_eq!(d.hops, [0, 1, 2, 3]);
        }
    }

    /// A grid whose light edges are many, under weights over many orders of
    /// magnitude, in bins far too wide: the search would lower the same nodes
    /// thousands of times, and cuts the bins instead.
    #[test]
    fn bins_too_wide_are_cut() {
        let side = 64u32;
        let (mut src, mut dst) = (Vec::new(), Vec::new());
        for u in 0..side * side {
            let right = (u % side + 1 < side).then_some(u + 1);
            let down = (u + side < side * side).then_some(u + side);
            for v in [right, down].into_iter().flatten() {
                src.extend([u, v]);
                dst.extend([v, u]);
            }
        }
        let mut st = 3;
        let w = weights("wide", src.len(), &mut st);
        let n = (side * side) as usize;
        let t = Topology::build(n, src, dst);
        let want = dijkstra_handing_over(&t, &w, 0, Direction::Out, Handover::NEVER);
        on_pools(|threads| {
            let mut dist = vec![f64::INFINITY; n];
            dist[0] = 0.0;
            let (limit, queued) = (Limit::Distance(f64::INFINITY), vec![(0.0, 0)]);
            let relaxed = finish(&t, None, &w, Direction::Out, limit, 1e20, &mut dist, queued);
            assert_eq!(bits(&dist), bits(&want), "{threads}");
            assert!(
                relaxed < 200 * n,
                "{threads} threads: {relaxed} for {n} nodes"
            );
        });
    }

    /// A long path is one node a bin: many steps, all of them small.
    #[test]
    fn a_long_path_is_walked() {
        let n = 20_000u32;
        let t = Topology::build(n as usize, (0..n - 1).collect(), (1..n).collect());
        let w: Vec<f64> = (0..n - 1).map(|i| 0.1 + f64::from(i % 7)).collect();
        for handover in [0, 5000].map(Handover::after) {
            let got = rows(&t, None, &w, &[0], None, Direction::Out, handover);
            assert_eq!(
                got,
                rows(&t, None, &w, &[0], None, Direction::Out, Handover::NEVER)
            );
            let path = |h| route(weighted_path(&t, None, &w, 0, n - 1, Direction::Out, h));
            assert!(path(handover).is_ok());
            assert_eq!(path(handover), path(Handover::NEVER));
        }
    }

    /// The width leaves the average node about [`LIGHT_EDGES`] light edges,
    /// whatever the weights' shape, and there is none for weights the search
    /// cannot take.
    #[test]
    fn the_width_follows_the_weights() {
        let mut st = 9;
        let (n, m) = (1000, 16_000);
        let (src, dst) = graph(n, m, &mut st);
        let t = Topology::build(n, src, dst);
        let plan = |w: &[f64]| plan(&t, None, w, Direction::Out);
        for kind in ["uniform", "wide", "far from zero"] {
            let w = weights(kind, m, &mut st);
            let delta = plan(&w).unwrap().delta;
            let light = w.iter().filter(|&&x| x <= delta).count() as f64;
            let nodes = (0..n as u32).filter(|&u| t.out().degree(u) > 0).count() as f64;
            let per_node = light / nodes / LIGHT_EDGES;
            assert!((0.7..1.4).contains(&per_node), "{kind}: {per_node}");
        }
        assert!(plan(&weights("zeros", m, &mut st)).unwrap().zeros);
        assert!(!plan(&weights("uniform", m, &mut st)).unwrap().zeros);
        for bad in [-1.0, f64::NAN, f64::INFINITY, f64::MAX] {
            let mut w = vec![1.0; m];
            w[m / 2] = bad;
            assert!(plan(&w).is_none(), "{bad}");
        }
        let empty = Topology::build(3, vec![], vec![]);
        assert!(super::plan(&empty, None, &[], Direction::Both).is_some());
    }
}
