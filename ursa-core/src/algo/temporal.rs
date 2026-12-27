//! Paths over timestamped edges that respect time (URSA-197): each edge is
//! taken no earlier than the path reached the node it leaves. No NetworkX,
//! igraph or GDS function does this.
//!
//! **Times** are `i64`s that order as the times do. The caller chooses what
//! one means (a day, a nanosecond, the ordered bits of a float): the search
//! only compares them, and what a wait adds to one is the caller's `ready`.
//! An edge departs at one time and arrives at another, not earlier; an
//! instantaneous edge does both at once.
//!
//! **The search** is Dijkstra's, on the key (arrival, edges): waiting at a
//! node is always allowed, so reaching a node earlier never loses a path,
//! and an edge taken gives a key strictly above its start's, as it arrives no
//! earlier and adds one to the count. So edges at equal times chain in
//! whatever order the table has them, where a single scan of the edges in
//! time order would have to repeat each group of equal times until nothing
//! changes. It reads only the edges of the nodes it reaches, and sorts none.
//!
//! **Which path.** Of the paths that reach a node at its earliest arrival,
//! the one that reaches every node on its way at that node's own earliest
//! arrival (there always is one), of the fewest edges of those, then the one
//! whose last step comes from the node first in the graph's node order
//! ([`Topology::original_id`]), then by the edge first in the edge rows. The
//! predecessors therefore form a tree, one per source, and following them
//! gives a path of as many edges as `hops` says.
//!
//! **In parallel** (URSA-249). A search settles one node at a time, and most
//! of its time is spent waiting for memory: an edge's time, then what is
//! known of the node it leads to. So once [`temporal_reach`] has read
//! [`SERIAL_EDGES`] edges, and has many nodes left to read from, it starts
//! again on every thread ([`Shared`]), in two parts, as the arrivals do not
//! depend on the hops:
//!
//! - **The arrivals.** Each step takes the earliest few of the nodes whose
//!   edges are to be read, and reads them at once, lowering the arrivals of
//!   the nodes they lead to. A node may be read before its arrival is final,
//!   and is then read again; taking the earliest first keeps that rare. In
//!   the end every arrival is the earliest there is, whatever the order.
//! - **The paths.** Every edge that gives a node its earliest arrival from
//!   another node's earliest arrival is then known, and a breadth-first
//!   search along those alone finds the fewest edges and, of the edges that
//!   give them, the first in the order above. These edges are few (one or two
//!   a node, if times differ) and were noted when they were read; if they are
//!   many, every edge is read once more instead.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};

use crate::blocks::{block_count, Blocks};
use crate::parallel::*;
use crate::topology::{Adjacency, Direction, EdgeMask, Topology};

/// The window and the waits of a search.
#[derive(Clone, Copy)]
pub struct Timetable<T, R> {
    /// The departure and the arrival of an edge row.
    pub times: T,
    /// The first time an edge may depart from a node reached at a time: not
    /// before it, and no earlier for a later time.
    pub ready: R,
    /// Only edges that depart at this time or later (`None`: any).
    pub start: Option<i64>,
    /// Only edges that arrive at this time or earlier (`None`: any).
    pub end: Option<i64>,
}

/// The nodes reached by time-respecting paths, as parallel vectors, ordered
/// by arrival, then edges, then node order: the sources first.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Arrivals {
    /// The dense node reached.
    pub node: Vec<u32>,
    /// The earliest time it is reached: for a source, the window's start, or
    /// `i64::MIN` without one.
    pub arrival: Vec<i64>,
    /// The number of edges on the path chosen (see the module docs).
    pub hops: Vec<u32>,
    /// The dense node before it on that path; `None` for a source.
    pub predecessor: Vec<Option<u32>>,
}

/// The edges of a path, as parallel vectors, in order. `src` and `dst` are in
/// the direction travelled.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TemporalPath {
    pub src: Vec<u32>,
    pub dst: Vec<u32>,
    /// The edge row taken.
    pub edge: Vec<u32>,
}

/// What a search knows of each node. Zero is the clean state of every array,
/// so a search writes only the pages it reaches: `parent[v]` is `v`'s
/// predecessor plus one, 0 while no edge has reached `v`, and the others are
/// read only once it is set. A source is its own predecessor.
struct Search {
    arrival: Vec<i64>,
    hops: Vec<u32>,
    parent: Vec<u32>,
    edge: Vec<u32>,
    settled: Vec<bool>,
    /// The heap's entries, a few of them stale: how wide the search is.
    waiting: usize,
}

/// Search from `sources`, calling `settle` with each node as it is settled,
/// in the order of [`Arrivals`], until it returns false.
fn search<T, R>(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    sources: &[u32],
    dir: Direction,
    table: &Timetable<T, R>,
    mut settle: impl FnMut(&Search, u32) -> bool,
) -> Search
where
    T: Fn(u32) -> (i64, i64),
    R: Fn(i64) -> i64,
{
    let n = topo.n_nodes();
    let mut s = Search {
        arrival: vec![0; n],
        hops: vec![0; n],
        parent: vec![0; n],
        edge: vec![0; n],
        settled: vec![false; n],
        waiting: 0,
    };
    let (start, end) = (
        table.start.unwrap_or(i64::MIN),
        table.end.unwrap_or(i64::MAX),
    );
    let mut heap = BinaryHeap::new();
    for &v in sources {
        if (v as usize) < n && s.parent[v as usize] == 0 {
            s.arrival[v as usize] = start;
            s.parent[v as usize] = v + 1;
            heap.push(Reverse((start, 0u32, topo.original_id(v))));
        }
    }
    while let Some(Reverse((at, hops, o))) = heap.pop() {
        let u = topo.node_of_original(o);
        if s.settled[u as usize] {
            continue; // stale heap entry
        }
        s.settled[u as usize] = true;
        s.waiting = heap.len();
        if !settle(&s, u) {
            break;
        }
        // Nothing is waited for at a source.
        let ready = match hops {
            0 => start,
            _ => (table.ready)(at),
        };
        let mut relax = |v: u32, e: u32| {
            let i = v as usize;
            if s.settled[i] || mask.is_some_and(|m| !m.keep(e)) {
                return;
            }
            let (departs, arrives) = (table.times)(e);
            if departs < ready || departs < start || arrives > end {
                return;
            }
            let better = match s.parent[i] {
                0 => true,
                p => match (arrives, hops + 1).cmp(&(s.arrival[i], s.hops[i])) {
                    std::cmp::Ordering::Less => true,
                    std::cmp::Ordering::Greater => false,
                    // The same key: the heap entry stands.
                    std::cmp::Ordering::Equal => {
                        if (o, e) < (topo.original_id(p - 1), s.edge[i]) {
                            s.parent[i] = u + 1;
                            s.edge[i] = e;
                        }
                        false
                    }
                },
            };
            if better {
                s.arrival[i] = arrives;
                s.hops[i] = hops + 1;
                s.parent[i] = u + 1;
                s.edge[i] = e;
                heap.push(Reverse((arrives, hops + 1, topo.original_id(v))));
            }
        };
        if dir != Direction::In {
            topo.out().for_each_neighbor_row(u, &mut relax);
        }
        if dir != Direction::Out {
            topo.incoming().for_each_neighbor_row(u, &mut relax);
        }
    }
    s
}

/// The edges [`temporal_reach`] reads before it goes on in parallel: a search
/// that ends sooner has nothing to gain from it, nor has one along a long
/// path, whose nodes waiting to be read are never this many.
const SERIAL_EDGES: u64 = if cfg!(test) { 4 } else { 1 << 20 };
const PARALLEL_NODES: usize = if cfg!(test) { 2 } else { 1 << 12 };

/// The nodes a step of the arrivals takes: this share of those waiting, and
/// this many at least. A smaller share reads fewer nodes twice, and looks
/// over the waiting ones more often.
const STEP_SHARE: usize = 32;
const STEP_NODES: usize = if cfg!(test) { 2 } else { 1 << 10 };

/// The most edges noted for the paths, per node of the graph (12 bytes each).
const NOTED_PER_NODE: usize = 4;

/// The arrivals give up, for the serial search, once they have read this many
/// times the graph's edges.
const MAX_READS: u64 = 8;

/// The fewest edges worth a block of their own.
const BLOCK_EDGES: u64 = 1 << 12;

/// A time as an integer that is larger for an earlier time, so that 0, which
/// zeroed memory holds, is after every time but `i64::MAX`.
fn code(t: i64) -> u64 {
    !(t as u64 ^ 1 << 63)
}

fn time(code: u64) -> i64 {
    (!code ^ 1 << 63) as i64
}

fn zeros(n: usize) -> Vec<AtomicU32> {
    (0..n).into_par_iter().map(|_| AtomicU32::new(0)).collect()
}

fn wide_zeros(n: usize) -> Vec<AtomicU64> {
    (0..n).into_par_iter().map(|_| AtomicU64::new(0)).collect()
}

/// An edge noted: the node left, the node reached and the edge row.
type Noted = (u32, u32, u32);

/// A search on every thread (see the module docs). Every atomic is `Relaxed`:
/// within a step a thread may read an arrival that another is lowering, and
/// then the node is read again in a later step, which sees all of this one.
struct Shared<'a, T, R> {
    topo: &'a Topology,
    mask: Option<&'a EdgeMask>,
    dir: Direction,
    table: &'a Timetable<T, R>,
    start: i64,
    end: i64,
    /// The sources in range, without repeats.
    sources: Vec<u32>,
    /// The [`code`] of each node's arrival, 0 while it is not reached.
    arrival: Vec<AtomicU64>,
    /// The edges to each node plus one, 0 while they are not known.
    hops: Vec<AtomicU32>,
}

impl<'a, T, R> Shared<'a, T, R>
where
    T: Fn(u32) -> (i64, i64) + Sync,
    R: Fn(i64) -> i64 + Sync,
{
    fn new(
        topo: &'a Topology,
        mask: Option<&'a EdgeMask>,
        sources: &[u32],
        dir: Direction,
        table: &'a Timetable<T, R>,
    ) -> Self {
        let n = topo.n_nodes();
        if dir != Direction::Out {
            // Here, not inside a parallel loop.
            topo.incoming();
        }
        let start = table.start.unwrap_or(i64::MIN);
        let mut sources = sources.to_vec();
        sources.retain(|&v| (v as usize) < n);
        sources.sort_unstable();
        sources.dedup();
        let (arrival, hops) = (wide_zeros(n), zeros(n));
        for &v in &sources {
            arrival[v as usize].store(code(start), Relaxed);
            hops[v as usize].store(1, Relaxed);
        }
        Shared {
            topo,
            mask,
            dir,
            table,
            start,
            end: table.end.unwrap_or(i64::MAX),
            sources,
            arrival,
            hops,
        }
    }

    fn arrival(&self, v: u32) -> u64 {
        self.arrival[v as usize].load(Relaxed)
    }

    fn degree(&self, u: u32) -> u64 {
        degree(self.topo, self.dir, u)
    }

    /// The first time an edge may depart from `u`, reached at the time `at`
    /// is the code of. Nothing is waited for at a source.
    fn ready(&self, u: u32, at: u64) -> i64 {
        match self.hops[u as usize].load(Relaxed) {
            1 => self.start,
            _ => (self.table.ready)(time(at)).max(self.start),
        }
    }

    /// Calls `f(v, e, arrives, known)` for each usable edge `e` of `u`,
    /// reached at `at`, to a node `v` whose arrival `known` is not earlier
    /// than that, if the edge does not arrive later than it. (No edge arrives
    /// before `at`, so most are passed over without reading their time.)
    #[inline(always)]
    fn relax(&self, u: u32, at: u64, mut f: impl FnMut(u32, u32, u64, u64)) {
        let ready = self.ready(u, at);
        let mut edge = |v: u32, e: u32| {
            let known = self.arrival(v);
            if known > at || self.mask.is_some_and(|m| !m.keep(e)) {
                return;
            }
            let (departs, arrives) = (self.table.times)(e);
            if departs >= ready && arrives <= self.end && code(arrives) >= known {
                f(v, e, code(arrives), known);
            }
        };
        if self.dir != Direction::In {
            self.topo.out().for_each_neighbor_row(u, &mut edge);
        }
        if self.dir != Direction::Out {
            self.topo.incoming().for_each_neighbor_row(u, &mut edge);
        }
    }

    /// The nodes of `list` in blocks of about equal degree. A few nodes may
    /// have most of the edges, so a short list is cut by its edges alone.
    fn blocks(&self, list: &[u32]) -> Blocks {
        let degree = |i: usize| self.degree(list[i]);
        let full = current_num_threads() * 8;
        if block_count(list.len()) >= full {
            return Blocks::of_costs(list.len(), degree);
        }
        let mut before = Vec::with_capacity(list.len() + 1);
        before.push(0);
        for i in 0..list.len() {
            before.push(before[i] + degree(i));
        }
        let parts = (before[list.len()] / BLOCK_EDGES).min(full as u64) as usize;
        Blocks::with_count(list.len(), parts, |i| before[i])
    }

    /// Finds every arrival. The edges that may be the last of a chosen path,
    /// with others, if they are no more than `most`; `None` within if they
    /// are. `None` if the arrivals are not found: a time is `i64::MAX`, which
    /// has no code, or they took too long.
    #[allow(clippy::type_complexity)]
    fn arrivals(&self, most: usize) -> Option<Option<Vec<Vec<Noted>>>> {
        let n = self.topo.n_nodes();
        // Bit `v`: `v` is in `waiting` or `next`.
        let queued = wide_zeros(n.div_ceil(64));
        let bit = |v: u32| (&queued[v as usize / 64], 1u64 << (v % 64));
        let last = AtomicBool::new(false);
        let (mut noted, n_noted) = (Some(Vec::new()), AtomicUsize::new(0));
        let limit = MAX_READS * self.topo.n_edges() as u64;
        let mut read = 0;
        let mut waiting: Vec<u32> = Vec::new();
        let mut now = self.sources.clone();
        while !now.is_empty() {
            let blocks = self.blocks(&now);
            // Before any edge is read, so that a node lowered from here on
            // is queued again.
            blocks.for_each(|block| {
                for &u in &now[block] {
                    let (word, bit) = bit(u);
                    word.fetch_and(!bit, Relaxed);
                }
            });
            let parts = blocks.map(|block| {
                let (mut next, mut notes, mut read) = (Vec::new(), Vec::new(), 0);
                for &u in &now[block] {
                    read += self.degree(u);
                    let noting = n_noted.load(Relaxed) <= most;
                    let before = notes.len();
                    self.relax(u, self.arrival(u), |v, e, arrives, known| {
                        // An edge that ties may be on the chosen path, and
                        // one that is behind here is behind in the end.
                        if noting {
                            notes.push((u, v, e));
                        }
                        if arrives == 0 {
                            last.store(true, Relaxed);
                        }
                        if arrives > known
                            && self.arrival[v as usize].fetch_max(arrives, Relaxed) < arrives
                        {
                            let (word, bit) = bit(v);
                            if word.fetch_or(bit, Relaxed) & bit == 0 {
                                next.push(v);
                            }
                        }
                    });
                    n_noted.fetch_add(notes.len() - before, Relaxed);
                }
                (next, notes, read)
            });
            for (next, notes, edges) in parts {
                waiting.extend(next);
                read += edges;
                if let Some(all) = noted.as_mut().filter(|_| !notes.is_empty()) {
                    all.push(notes);
                }
            }
            if n_noted.load(Relaxed) > most {
                noted = None;
            }
            if last.load(Relaxed) || read > limit {
                return None;
            }
            now = self.earliest(&mut waiting);
        }
        Some(noted)
    }

    /// Takes the nodes of the next step out of `waiting`: about the earliest
    /// [`STEP_SHARE`]th of them.
    fn earliest(&self, waiting: &mut Vec<u32>) -> Vec<u32> {
        let len = waiting.len();
        let want = STEP_NODES.max(len / STEP_SHARE);
        if len <= want {
            return std::mem::take(waiting);
        }
        // The arrival that many are before, judged by a sample.
        let sample = waiting.iter().step_by((len / 1024).max(1));
        let mut sample: Vec<u64> = sample.map(|&v| self.arrival(v)).collect();
        sample.sort_unstable();
        let at = sample[sample.len() - 1 - sample.len() * want / len];
        let (now, later): (Vec<u32>, Vec<u32>) = waiting
            .par_iter()
            .copied()
            .partition(|&v| self.arrival(v) >= at);
        *waiting = later;
        now
    }

    /// The nodes reached, each with the last edge of its path as `!0` less
    /// the original id of the node before it, then the row (0 for a source).
    /// `noted` is what [`Shared::arrivals`] gave.
    fn paths(&self, noted: Option<Vec<Vec<Noted>>>) -> (Vec<u32>, Vec<AtomicU64>) {
        let n = self.topo.n_nodes();
        let last = wide_zeros(n);
        // The noted edges that do give a node its arrival, by the node left:
        // those of `u` start at `first[u] - 1`.
        let tight = noted.map(|mut parts| {
            parts.par_iter_mut().for_each(|part| {
                part.retain(|&(u, v, e)| {
                    let (departs, arrives) = (self.table.times)(e);
                    code(arrives) == self.arrival(v) && departs >= self.ready(u, self.arrival(u))
                });
            });
            let mut tight = Vec::with_capacity(parts.iter().map(Vec::len).sum());
            for part in parts {
                tight.extend(part);
            }
            tight.par_sort_unstable();
            let first = zeros(n);
            (0..tight.len()).into_par_iter().for_each(|i| {
                let u = tight[i].0;
                if i == 0 || tight[i - 1].0 != u {
                    first[u as usize].store(i as u32 + 1, Relaxed);
                }
            });
            (tight, first)
        });
        let mut reached = self.sources.clone();
        let mut level = self.sources.clone();
        let mut depth = 1;
        while !level.is_empty() {
            depth += 1;
            level = self.blocks(&level).flat_map(&level, |u, next| {
                let before = u64::from(self.topo.original_id(u)) << 32;
                let mut step = |v: u32, e: u32| {
                    let hops = &self.hops[v as usize];
                    let mut known = hops.load(Relaxed);
                    if known == 0 {
                        match hops.compare_exchange(0, depth, Relaxed, Relaxed) {
                            Ok(_) => {
                                next.push(v);
                                known = depth;
                            }
                            Err(other) => known = other,
                        }
                    }
                    if known == depth {
                        last[v as usize].fetch_max(!(before | u64::from(e)), Relaxed);
                    }
                };
                match &tight {
                    Some((tight, first)) => {
                        let at = first[u as usize].load(Relaxed) as usize;
                        let own = tight[at.max(1) - 1..].iter();
                        own.take_while(|edge| at > 0 && edge.0 == u)
                            .for_each(|&(_, v, e)| step(v, e));
                    }
                    None => self.relax(u, self.arrival(u), |v, e, arrives, known| {
                        if arrives == known {
                            step(v, e);
                        }
                    }),
                }
            });
            reached.extend(&level);
        }
        (reached, last)
    }

    /// The search's result; `None` as [`Shared::arrivals`]. `most` is the
    /// most edges noted.
    fn run(self, most: usize) -> Option<Arrivals> {
        let noted = self.arrivals(most.min(u32::MAX as usize - 1))?;
        let (reached, last) = self.paths(noted);
        let topo = self.topo;
        let mut order: Vec<(i64, u32, u32)> = reached
            .into_par_iter()
            .map(|v| {
                let hops = self.hops[v as usize].load(Relaxed) - 1;
                (time(self.arrival(v)), hops, topo.original_id(v))
            })
            .collect();
        drop((self.arrival, self.hops));
        order.par_sort_unstable();
        let node: Vec<u32> = order
            .par_iter()
            .map(|&(_, _, o)| topo.node_of_original(o))
            .collect();
        let before = |&v: &u32| match last[v as usize].load(Relaxed) {
            0 => None,
            edge => Some(topo.node_of_original((!edge >> 32) as u32)),
        };
        Some(Arrivals {
            predecessor: node.par_iter().map(before).collect(),
            arrival: order.par_iter().map(|key| key.0).collect(),
            hops: order.par_iter().map(|key| key.1).collect(),
            node,
        })
    }
}

/// The edges a search along `dir` reads at `u`.
fn degree(topo: &Topology, dir: Direction, u: u32) -> u64 {
    let of = |a: &Adjacency| u64::from(a.degree(u));
    let out = if dir != Direction::In {
        of(topo.out())
    } else {
        0
    };
    out + if dir != Direction::Out {
        of(topo.incoming())
    } else {
        0
    }
}

/// Every node a time-respecting path along `dir` reaches from `sources`,
/// read as one source, with its earliest arrival (see [`Arrivals`] and the
/// module docs). Every source is an entry of its own; repeated and
/// out-of-range ones are dropped. With a `mask`, only its edges are taken.
pub fn temporal_reach<T, R>(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    sources: &[u32],
    dir: Direction,
    table: &Timetable<T, R>,
) -> Arrivals
where
    T: Fn(u32) -> (i64, i64) + Sync,
    R: Fn(i64) -> i64 + Sync,
{
    if current_num_threads() > 1 {
        if let Some(found) = reach_serially(topo, mask, sources, dir, table, SERIAL_EDGES) {
            return found;
        }
        let shared = Shared::new(topo, mask, sources, dir, table);
        if let Some(found) = shared.run(NOTED_PER_NODE * topo.n_nodes()) {
            return found;
        }
    }
    reach_serially(topo, mask, sources, dir, table, u64::MAX).expect("no limit")
}

/// [`temporal_reach`] by [`search`]; `None` once it has read more than
/// `most` edges and has [`PARALLEL_NODES`] waiting.
fn reach_serially<T, R>(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    sources: &[u32],
    dir: Direction,
    table: &Timetable<T, R>,
    most: u64,
) -> Option<Arrivals>
where
    T: Fn(u32) -> (i64, i64),
    R: Fn(i64) -> i64,
{
    let mut out = Arrivals::default();
    let (mut read, mut stopped) = (0, false);
    search(topo, mask, sources, dir, table, |s, v| {
        let before = s.parent[v as usize] - 1;
        out.node.push(v);
        out.arrival.push(s.arrival[v as usize]);
        out.hops.push(s.hops[v as usize]);
        out.predecessor.push(Some(before).filter(|&p| p != v));
        if most < u64::MAX {
            read += degree(topo, dir, v);
            stopped = read > most && s.waiting >= PARALLEL_NODES;
        }
        !stopped
    });
    (!stopped).then_some(out)
}

/// The time-respecting path along `dir` that reaches `target` from `source`
/// earliest (see the module docs for which): no edges if there is none, or if
/// the two are one node.
pub fn earliest_arrival<T, R>(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    source: u32,
    target: u32,
    dir: Direction,
    table: &Timetable<T, R>,
) -> TemporalPath
where
    T: Fn(u32) -> (i64, i64),
    R: Fn(i64) -> i64,
{
    let mut path = TemporalPath::default();
    let found = search(topo, mask, &[source], dir, table, |_, v| v != target);
    if !found.settled.get(target as usize).is_some_and(|&s| s) {
        return path;
    }
    let mut v = target;
    while v != source {
        let before = found.parent[v as usize] - 1;
        path.src.push(before);
        path.dst.push(v);
        path.edge.push(found.edge[v as usize]);
        v = before;
    }
    path.src.reverse();
    path.dst.reverse();
    path.edge.reverse();
    path
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::topology::NodeOrder;

    /// `(from, to, departs, arrives)` rows.
    type Rows = Vec<(u32, u32, i64, i64)>;

    fn next(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// The earliest arrivals by definition: every usable path, extended an
    /// edge at a time without repeating an edge row.
    fn by_brute_force(
        n: usize,
        rows: &Rows,
        source: u32,
        dir: Direction,
        wait: i64,
        window: (i64, i64),
    ) -> Vec<Option<i64>> {
        fn extend(
            rows: &Rows,
            at: (u32, Option<i64>),
            used: &mut Vec<usize>,
            how: (Direction, i64, (i64, i64)),
            best: &mut [Option<i64>],
        ) {
            let (dir, wait, (start, end)) = how;
            for (i, &(a, b, departs, arrives)) in rows.iter().enumerate() {
                let ready = at.1.map_or(start, |t| t + wait);
                if used.contains(&i) || departs < ready.max(start) || arrives > end {
                    continue;
                }
                let mut ends = Vec::new();
                if dir != Direction::In && a == at.0 {
                    ends.push(b);
                }
                if dir != Direction::Out && b == at.0 {
                    ends.push(a);
                }
                for v in ends {
                    let known = &mut best[v as usize];
                    *known = Some(known.map_or(arrives, |k| k.min(arrives)));
                    used.push(i);
                    extend(rows, (v, Some(arrives)), used, how, best);
                    used.pop();
                }
            }
        }
        let mut best = vec![None; n];
        let how = (dir, wait, window);
        extend(rows, (source, None), &mut Vec::new(), how, &mut best);
        best[source as usize] = Some(window.0);
        best
    }

    #[test]
    fn is_the_brute_force() {
        let mut st = 197;
        for case in 0..600 {
            let n = 2 + (next(&mut st) % 5) as usize;
            let duration = case % 2;
            let rows: Rows = (0..1 + next(&mut st) % 8)
                .map(|_| {
                    // Few times, so most cases have ties.
                    let departs = (next(&mut st) % 5) as i64;
                    let long = (next(&mut st) % 3) as i64 * duration;
                    let mut node = || (next(&mut st) % n as u64) as u32;
                    (node(), node(), departs, departs + long)
                })
                .collect();
            let dir = [Direction::Out, Direction::In, Direction::Both][case as usize % 3];
            let wait = (case / 6) % 3;
            let window = [(-1, 9), (1, 9), (0, 3)][(case / 18) as usize % 3];
            let topo = Topology::build(
                n,
                rows.iter().map(|r| r.0).collect(),
                rows.iter().map(|r| r.1).collect(),
            );
            let table = Timetable {
                times: |e: u32| (rows[e as usize].2, rows[e as usize].3),
                ready: |t: i64| t + wait,
                start: Some(window.0),
                end: Some(window.1),
            };
            let got = temporal_reach(&topo, None, &[0], dir, &table);
            let mut arrival = vec![None; n];
            for (&v, &t) in got.node.iter().zip(&got.arrival) {
                arrival[v as usize] = Some(t);
            }
            let want = by_brute_force(n, &rows, 0, dir, wait, window);
            assert_eq!(
                arrival, want,
                "case {case}: {rows:?} {dir:?} {wait} {window:?}"
            );
            // Every path is one, of `hops` edges, and arrives when it says.
            for (i, &v) in got.node.iter().enumerate() {
                let path = earliest_arrival(&topo, None, 0, v, dir, &table);
                assert_eq!(path.edge.len() as u32, got.hops[i], "case {case}: {rows:?}");
                assert_eq!(path.src.last().copied(), got.predecessor[i]);
                let (mut at, mut ready) = (0, window.0);
                for (k, &e) in path.edge.iter().enumerate() {
                    let (a, b, departs, arrives) = rows[e as usize];
                    let (from, to) = (path.src[k], path.dst[k]);
                    let forward = (a, b) == (from, to) && dir != Direction::In;
                    let backward = (b, a) == (from, to) && dir != Direction::Out;
                    assert!(from == at && (forward || backward));
                    assert!(departs >= ready && arrives <= window.1);
                    (at, ready) = (to, arrives + wait);
                }
                assert_eq!(at, v);
                if let Some(&e) = path.edge.last() {
                    assert_eq!(rows[e as usize].3, got.arrival[i]);
                }
            }
        }
    }

    /// The parallel search's rows are the serial one's, whether it notes the
    /// edges of the paths or reads every edge again, on any thread count.
    #[test]
    fn in_parallel_is_the_serial_search() {
        let mut st = 249;
        for case in 0..120u32 {
            let mut draw = |below: u64| next(&mut st) % below;
            // A long path both ways, or random nodes with a few hubs.
            let long = case % 4 == 0;
            let (n, m) = (400, [600, 2_000, 8_000][case as usize % 3]);
            let times = [1, 6, 40, 1_000_000][case as usize / 3 % 4];
            let mut rows: Rows = Vec::new();
            for i in 0..m {
                let (a, b) = match long {
                    true => (i % (n - 1), i % (n - 1) + 1),
                    false if draw(3) == 0 => (draw(8), draw(n)),
                    false => (draw(n), draw(n)),
                };
                let (a, b) = if draw(2) == 0 { (a, b) } else { (b, a) };
                let departs = draw(times) as i64;
                let takes = draw(3) as i64 * i64::from(case % 2);
                rows.push((a as u32, b as u32, departs, departs + takes));
            }
            let dir = [Direction::Out, Direction::In, Direction::Both][case as usize % 3];
            let order = [NodeOrder::AsGiven, NodeOrder::InDegree][case as usize / 2 % 2];
            let (src, dst) = rows.iter().map(|r| (r.0, r.1)).unzip();
            let topo = Topology::build_ordered(n as usize, src, dst, order);
            let keep: Vec<bool> = (0..rows.len()).map(|_| draw(10) < 9).collect();
            let mask = EdgeMask::from_bools(&keep);
            let mask = (case % 5 < 2).then_some(&mask);
            let wait = i64::from(case % 7 / 3);
            let table = Timetable {
                times: |e: u32| (rows[e as usize].2, rows[e as usize].3),
                ready: |t: i64| t + wait,
                start: (case % 3 > 0).then_some(times as i64 / 10),
                end: (case % 4 > 1).then_some(times as i64 * 9 / 10),
            };
            let sources: Vec<u32> = (0..1 + draw(4)).map(|_| draw(n + 9) as u32).collect();
            let serial = reach_serially(&topo, mask, &sources, dir, &table, u64::MAX).unwrap();
            for threads in [1, 4] {
                for most in [usize::MAX, 0, m as usize / 8] {
                    let run = || Shared::new(&topo, mask, &sources, dir, &table).run(most);
                    let found = on_pool(threads, run).expect("found");
                    assert_eq!(
                        found, serial,
                        "case {case}, {threads} threads, {most} noted"
                    );
                }
            }
        }
    }

    fn on_pool<U: Send>(threads: usize, f: impl FnOnce() -> U + Send) -> U {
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

    /// The last time there is has no code: the serial search takes over.
    #[test]
    fn the_last_time_there_is_is_reached() {
        let n = 50u32;
        let topo = Topology::build(n as usize, (0..n - 1).collect(), (1..n).collect());
        let table = Timetable {
            times: |e: u32| match e {
                48 => (i64::MAX, i64::MAX),
                e => (i64::MIN + i64::from(e), i64::MIN + i64::from(e)),
            },
            ready: |t| t,
            start: None,
            end: None,
        };
        let shared = Shared::new(&topo, None, &[0], Direction::Out, &table);
        assert_eq!(shared.run(usize::MAX), None);
        let found = on_pool(4, || {
            temporal_reach(&topo, None, &[0], Direction::Out, &table)
        });
        assert_eq!(found.node, (0..n).collect::<Vec<_>>());
        assert_eq!(found.hops, (0..n).collect::<Vec<_>>());
        assert_eq!(found.arrival[49], i64::MAX);
        assert_eq!(found.arrival[1], i64::MIN);
    }

    #[test]
    fn a_mask_leaves_rows_out_and_unknown_sources_reach_nothing() {
        let topo = Topology::build(3, vec![0, 0, 1], vec![1, 1, 2]);
        let at = [5, 1, 3];
        let table = Timetable {
            times: |e: u32| (at[e as usize], at[e as usize]),
            ready: |t| t,
            start: None,
            end: None,
        };
        let all = temporal_reach(&topo, None, &[0, 0, 9], Direction::Out, &table);
        assert_eq!(all.node, [0, 1, 2]);
        assert_eq!(all.arrival, [i64::MIN, 1, 3]);
        assert_eq!(all.predecessor, [None, Some(0), Some(1)]);
        let mask = EdgeMask::from_bools(&[true, false, true]);
        let some = temporal_reach(&topo, Some(&mask), &[0], Direction::Out, &table);
        assert_eq!((some.node, some.arrival), (vec![0, 1], vec![i64::MIN, 5]));
        let none = temporal_reach(&topo, None, &[9], Direction::Out, &table);
        assert_eq!(none, Arrivals::default());
        let path = earliest_arrival(&topo, None, 9, 0, Direction::Out, &table);
        assert_eq!(path, TemporalPath::default());
    }
}
