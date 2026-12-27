//! Leiden's local moving, and the serial Louvain's: serial in effect, most of
//! its work done in parallel (URSA-202, URSA-249).
//!
//! Local moving takes nodes off a queue one at a time, and each decides on the
//! state the ones before it left. Most of a visit does not depend on that
//! order much, though: it reads the communities of the node's neighbours and
//! adds up the weight into each, and few of them change between two visits
//! close together. So on more than one thread, [`move_nodes`] takes a batch
//! off the queue and
//!
//! 1. **looks ahead** ([`Batch::look`]), in parallel: the weight from each
//!    node into each community around it, and what a move there is worth, all
//!    as things stand before the batch;
//! 2. **settles** ([`Mover::settle`]) the nodes one at a time in the queue's
//!    order. What was found holds but for the communities the batch has
//!    changed so far ([`Changed`]), whose worth is taken again, and for the
//!    neighbours in the batch that moved, whose weight goes from one community
//!    to the other. Only the best few communities near a node are compared, as
//!    long as a bound shows that none of the others can have overtaken them;
//! 3. **wakes** ([`Mover::wake`]) the movers' neighbours, found in parallel
//!    and queued in the order one thread would.
//!
//! Every decision compares the same numbers, bit for bit, as visiting the
//! nodes one by one, so neither the thread count nor the size of a batch
//! changes a result. A weight can only be taken from a sum again when sums are
//! exact ([`Graph::exact`]): with other weights, a node whose neighbour moved
//! in its batch is visited anew.

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::Mutex;

use crate::parallel::*;
use crate::prefetch::prefetch;

use super::louvain::{
    renumber, Graph, Weight, Weights, MAX_SWEEPS, PREFETCH, SWEEP_GAIN_THRESHOLD,
};
use super::rng::shuffled_order;

/// The least gain that counts as one, as in Louvain's local moving.
pub(super) const EPS: f64 = 1e-12;

/// No weight yet: weights are never negative, and no sum of them, or of their
/// differences, is this.
pub(super) const UNMET: f64 = f64::NEG_INFINITY;

/// A community: its mass, and the weight into it from the node being visited.
/// Side by side, as a visit reads both, so a community costs one cache miss.
#[derive(Clone, Copy)]
struct Cell {
    /// [`UNMET`] until the visited node has an edge into the community. While a
    /// batch settles, what the visited node's weight into it has changed by.
    into: f64,
    total: f64,
}

/// Add `w` to `into`, the weight into `group`, listing the group when first
/// met.
#[inline(always)]
pub(super) fn tally(into: &mut f64, met: &mut Vec<u32>, group: u32, w: f64) {
    if *into == UNMET {
        *into = w;
        met.push(group);
    } else {
        *into += w;
    }
}

/// Set in a node's community while it is in the batch at hand, so that a scan
/// of its neighbours finds the few such without a second read of each. (A
/// graph of so many nodes that ids reach this bit is moved on one thread.)
const IN_BATCH: u32 = 1 << 31;

/// The slot of a node waiting in the queue.
const QUEUED: u32 = u32::MAX;
/// Of one neither waiting nor in the batch.
const IDLE: u32 = u32::MAX - 1;

/// How much a batch holds: this many adjacency slots, or nodes. Large enough
/// that starting the threads costs little beside it, small enough for what the
/// look ahead finds to stay in cache and mostly hold.
const BATCH_SLOTS: usize = 1 << 18;
const BATCH_NODES: usize = 1 << 13;

/// The fewest threads that look ahead: it takes about half as much work again
/// as visiting the nodes one by one, so on two it wins nothing.
const SHARED_THREADS: usize = 3;

/// Work (adjacency slots) too small to share among threads.
const SHARED_FROM: usize = 1 << 13;

/// What a community is worth to a node, and whether a node may leave for an
/// empty one.
pub(super) trait Rule: Copy + Sync {
    /// Whether a node better off alone moves to a community of its own.
    const ALONE: bool;
    /// What a node of mass `mu` is worth in a community of mass `total` (its
    /// own not counted) that it has weight `into` into. It never rises with
    /// `total`.
    fn worth(self, mu: f64, into: f64, total: f64) -> f64;
    /// What a unit of `mu * total` takes from it, but for rounding.
    fn scale(self) -> f64;
}

/// Leiden's rule, `scale` as given.
#[derive(Clone, Copy)]
struct Scaled(f64);

impl Rule for Scaled {
    const ALONE: bool = true;
    #[inline(always)]
    fn worth(self, mu: f64, into: f64, total: f64) -> f64 {
        into - self.0 * mu * total
    }
    fn scale(self) -> f64 {
        self.0
    }
}

/// Louvain's: a node only moves to a neighbouring community, and the worth is
/// rounded as `louvain::one_level_in` always has.
#[derive(Clone, Copy)]
pub(super) struct Neighboring {
    pub(super) resolution: f64,
    pub(super) m2: f64,
}

impl Rule for Neighboring {
    const ALONE: bool = false;
    #[inline(always)]
    fn worth(self, mu: f64, into: f64, total: f64) -> f64 {
        into - self.resolution * total * mu / self.m2
    }
    fn scale(self) -> f64 {
        self.resolution / self.m2
    }
}

/// What local moving came to.
#[derive(Debug, PartialEq)]
pub(super) struct Moved {
    /// The new communities, contiguous, and their number.
    pub(super) comm: Vec<u32>,
    pub(super) communities: usize,
    /// The gain in edge weight.
    pub(super) gain: f64,
    /// Node visits, moves, and work in nodes and adjacency slots.
    pub(super) visits: usize,
    pub(super) moves: usize,
    pub(super) work: usize,
}

/// Local moving over `graph` from the communities `comm` (contiguous): the new
/// communities (contiguous), their number, and the gain in edge weight.
///
/// Louvain's queue and stops (see `louvain::one_level`), with two
/// differences: it starts from a partition, not from single nodes, and a node
/// better off alone moves to an empty community.
pub(super) fn move_nodes<W: Weight>(
    graph: &Graph,
    ws: &[W],
    mass: &[f64],
    scale: f64,
    seed: u64,
    comm: Vec<u32>,
) -> (Vec<u32>, usize, f64) {
    let share = Share::of_threads();
    let moved = move_nodes_by(graph, ws, mass, scale, seed, comm, share);
    (moved.comm, moved.communities, moved.gain)
}

/// How [`move_nodes`] cuts its work: [`BATCH_SLOTS`], [`BATCH_NODES`] and
/// [`SHARED_FROM`], which tests set to cut it elsewhere.
#[derive(Clone, Copy)]
pub(super) struct Share {
    pub(super) slots: usize,
    pub(super) nodes: usize,
    pub(super) from: usize,
}

impl Share {
    /// The cut for the threads there are.
    pub(super) fn of_threads() -> Share {
        Share {
            slots: BATCH_SLOTS,
            nodes: BATCH_NODES,
            from: if current_num_threads() >= SHARED_THREADS {
                SHARED_FROM
            } else {
                usize::MAX
            },
        }
    }
}

fn move_nodes_by<W: Weight>(
    graph: &Graph,
    ws: &[W],
    mass: &[f64],
    scale: f64,
    seed: u64,
    comm: Vec<u32>,
    share: Share,
) -> Moved {
    let sweep = graph.n() + graph.n_slots();
    let pace = Pace::new(graph.m2, sweep, SWEEP_GAIN_THRESHOLD, MAX_SWEEPS);
    let order = shuffled_order(graph.n(), seed);
    move_in_order(graph, ws, mass, Scaled(scale), order, comm, pace, share)
}

/// [`move_nodes`] by `rule`, visiting the nodes in `order` first, until `pace`
/// says to stop.
#[allow(clippy::too_many_arguments)]
pub(super) fn move_in_order<W: Weight, R: Rule>(
    graph: &Graph,
    ws: &[W],
    mass: &[f64],
    rule: R,
    order: Vec<u32>,
    comm: Vec<u32>,
    mut pace: Pace,
    share: Share,
) -> Moved {
    let mut mover = Mover::new(graph, ws, mass, rule, comm);
    let mut queue: VecDeque<u32> = order.into();
    let mut batch = Batch::default();
    'moving: while !queue.is_empty() {
        let work = batch.fill(graph, &queue, share);
        if work < share.from || graph.n() > IN_BATCH as usize {
            for _ in 0..batch.nodes.len() {
                let u = queue.pop_front().expect("the batch is the queue's front");
                // The order is random, so ask for the next nodes' places early:
                // for the next one's adjacency, and for what finds the one
                // after's.
                if let Some(&next) = queue.get(1) {
                    mover.expect(next);
                }
                if let Some(&next) = queue.front() {
                    mover.expect_neighbors(next);
                }
                if pace.stops_before() {
                    break 'moving;
                }
                mover.slot[u as usize].store(IDLE, Relaxed);
                let gained = mover.visit(u);
                if let Some(gained) = gained {
                    pace.gained(gained);
                    mover.queue_neighbors(u, &mut queue);
                }
                if pace.done(graph.degree(u) + 1) {
                    break 'moving;
                }
            }
            continue;
        }
        queue.drain(..batch.nodes.len());
        batch.look(&mover, share.from);
        if mover.settle(&mut batch, &mut pace) {
            break;
        }
        mover.wake(&mut batch, share.from, &mut queue);
    }
    let c = mover.size.iter().filter(|&&s| s > 0).count();
    let comm: Vec<u32> = (0..graph.n() as u32).map(|u| mover.comm(u)).collect();
    drop((mover, queue, batch));
    Moved {
        comm: renumber(&comm),
        communities: c,
        gain: pace.total + pace.since_check,
        visits: pace.visits,
        moves: pace.moves,
        work: pace.work,
    }
}

/// When local moving stops: once a sweep's worth of visits gains less than a
/// threshold, or after so many of them.
pub(super) struct Pace {
    m2: f64,
    /// The work of a sweep, in nodes and adjacency slots.
    sweep: usize,
    /// The work to stop at.
    budget: usize,
    threshold: f64,
    /// Visits of nodes without an edge, which do nothing but add to the work:
    /// those before each of the first visits, and after the last of them.
    gaps: Vec<u32>,
    tail: u32,
    visits: usize,
    moves: usize,
    work: usize,
    next_check: usize,
    since_check: f64,
    /// What was gained up to the last check.
    total: f64,
}

impl Pace {
    pub(super) fn new(m2: f64, sweep: usize, threshold: f64, max_sweeps: usize) -> Pace {
        Pace {
            m2,
            sweep,
            budget: sweep.saturating_mul(max_sweeps),
            threshold,
            gaps: Vec::new(),
            tail: 0,
            visits: 0,
            moves: 0,
            work: 0,
            next_check: sweep,
            since_check: 0.0,
            total: 0.0,
        }
    }

    /// With visits of nodes that are not in the graph, as they have no edge:
    /// `gaps[i]` before the `i`-th visit, and `tail` after those.
    pub(super) fn with_gaps(mut self, gaps: Vec<u32>, tail: u32) -> Pace {
        (self.gaps, self.tail) = (gaps, tail);
        self
    }

    fn gained(&mut self, gain: f64) {
        self.moves += 1;
        self.since_check += gain;
    }

    /// Count the visits of nodes without an edge due before the next visit;
    /// whether to stop at one of them.
    #[inline(always)]
    fn stops_before(&mut self) -> bool {
        let run = match self.gaps.get(self.visits) {
            Some(&gap) => gap,
            None if self.visits == self.gaps.len() => self.tail,
            None => return false,
        };
        // Each adds one, so a check falls on the one that reaches it.
        let end = self.work + run as usize;
        while end >= self.next_check {
            self.work = self.next_check;
            if self.check() {
                return true;
            }
        }
        self.work = end;
        false
    }

    /// Count a visit's work; whether to stop after it.
    #[inline(always)]
    fn done(&mut self, work: usize) -> bool {
        self.visits += 1;
        self.work += work;
        self.work >= self.next_check && self.check()
    }

    /// Whether to stop, a sweep's worth of work after the last check.
    fn check(&mut self) -> bool {
        let gain = std::mem::take(&mut self.since_check);
        self.total += gain;
        self.next_check = self.work + self.sweep;
        gain * 2.0 / self.m2 < self.threshold || self.work >= self.budget
    }
}

/// The state nodes move in.
struct Mover<'a, W, R> {
    graph: &'a Graph,
    ws: &'a [W],
    mass: &'a [f64],
    rule: R,
    /// No worth is off by more than this for each unit of a node's mass, for
    /// all the rounding in it.
    rounding: f64,
    /// Whether weights can be taken from a sum again: sums are exact, and a
    /// weight of 0 never makes a community met.
    exact: bool,
    /// Each node's community, with [`IN_BATCH`].
    comm: Vec<AtomicU32>,
    /// Each node's place in the batch at hand, [`QUEUED`] or [`IDLE`].
    slot: Vec<AtomicU32>,
    cells: Vec<Cell>,
    size: Vec<u32>,
    empty: Vec<u32>,
    /// The communities the visited node has an edge into.
    met: Vec<u32>,
    /// The communities a move to could beat staying, with their gains.
    better: Vec<(u32, f64)>,
}

impl<'a, W: Weight, R: Rule> Mover<'a, W, R> {
    fn new(
        graph: &'a Graph,
        ws: &'a [W],
        mass: &'a [f64],
        rule: R,
        comm: Vec<u32>,
    ) -> Mover<'a, W, R> {
        let n = graph.n();
        let alone = Cell {
            into: UNMET,
            total: 0.0,
        };
        let mut cells = vec![alone; n];
        let mut size = vec![0u32; n];
        for (&c, &m) in comm.iter().zip(mass) {
            cells[c as usize].total += m;
            size[c as usize] += 1;
        }
        Mover {
            graph,
            ws,
            mass,
            rule,
            rounding: 1e-14 * rule.scale() * mass.iter().sum::<f64>(),
            exact: graph.exact
                && match &graph.weights {
                    Weights::Counts(_) => true,
                    Weights::Floats(ws) => ws.par_iter().all(|&w| w > 0.0),
                },
            comm: comm.into_iter().map(AtomicU32::new).collect(),
            slot: (0..n).map(|_| AtomicU32::new(QUEUED)).collect(),
            cells,
            empty: (0..n as u32).filter(|&c| size[c as usize] == 0).collect(),
            size,
            met: Vec::new(),
            better: Vec::new(),
        }
    }

    /// How many entries node `u`'s adjacency has.
    fn degree(&self, u: u32) -> usize {
        self.graph.offsets[u as usize + 1] - self.graph.offsets[u as usize]
    }

    fn comm(&self, u: u32) -> u32 {
        self.comm[u as usize].load(Relaxed) & !IN_BATCH
    }

    /// Node `u` is visited after the next: ask for what finds its adjacency.
    fn expect(&self, u: u32) {
        prefetch(&self.graph.offsets, u as usize);
        prefetch(&self.comm, u as usize);
        prefetch(self.mass, u as usize);
    }

    /// Node `u` is visited next: ask for its adjacency.
    fn expect_neighbors(&self, u: u32) {
        let at = self.graph.offsets[u as usize];
        if at < self.ws.len() {
            prefetch(&self.graph.targets, at);
            prefetch(self.ws, at);
        }
    }

    /// What a node of mass `mu` is worth in a community of mass `total` (its
    /// own not counted) that it has weight `into` into.
    #[inline(always)]
    fn worth(&self, mu: f64, into: f64, total: f64) -> f64 {
        self.rule.worth(mu, into.max(0.0), total)
    }

    /// Visit node `u` as things stand: what it gained, if it moved.
    fn visit(&mut self, u: u32) -> Option<f64> {
        let (graph, ws) = (self.graph, self.ws);
        let (from, mu) = (self.comm(u), self.mass[u as usize]);
        let (nbrs, wts) = graph.neighbors(ws, u);
        for (i, (&v, &w)) in nbrs.iter().zip(wts).enumerate() {
            if let Some(&ahead) = nbrs.get(i + PREFETCH) {
                prefetch(&self.comm, ahead as usize);
            }
            if let Some(&ahead) = nbrs.get(i + PREFETCH / 2) {
                prefetch(&self.cells, self.comm(ahead) as usize);
            }
            let c = self.comm(v);
            tally(&mut self.cells[c as usize].into, &mut self.met, c, w.get());
        }
        let stay = self.leave(from, mu, self.cells[from as usize].into);
        let mut met = std::mem::take(&mut self.met);
        for c in met.drain(..) {
            let cell = &mut self.cells[c as usize];
            let into = std::mem::replace(&mut cell.into, UNMET);
            let total = cell.total;
            self.consider(c, from, self.worth(mu, into, total), stay);
        }
        self.met = met;
        let (to, gain) = self.join(from, mu, stay);
        (to != from).then(|| {
            self.comm[u as usize].store(to, Relaxed);
            gain
        })
    }

    /// Take a node of mass `mu` out of its community `from`, which it has
    /// weight `into` into: what staying is worth.
    #[inline(always)]
    fn leave(&mut self, from: u32, mu: f64, into: f64) -> f64 {
        self.size[from as usize] -= 1;
        let cell = &mut self.cells[from as usize];
        cell.total -= mu;
        let total = cell.total;
        self.worth(mu, into, total)
    }

    /// Keep community `c`, worth `gain`, if that could beat staying.
    #[inline(always)]
    fn consider(&mut self, c: u32, from: u32, gain: f64, stay: f64) {
        if c != from && gain > stay + EPS {
            self.better.push((c, gain));
        }
    }

    /// Put the node taken out of `from` in the best of the communities
    /// considered, back, or, where that is better, in an empty one: the
    /// community, and the gain over staying.
    #[inline(always)]
    fn join(&mut self, from: u32, mu: f64, stay: f64) -> (u32, f64) {
        // In ascending community id, so that a tie goes to the smallest.
        if self.better.len() > 1 {
            self.better.sort_unstable_by_key(|&(c, _)| c);
        }
        let (mut to, mut best) = (from, stay);
        for (c, gain) in self.better.drain(..) {
            if gain > best + EPS {
                (to, best) = (c, gain);
            }
        }
        // Alone, a node is worth 0.
        if R::ALONE && self.size[from as usize] > 0 && best < -EPS {
            to = (self.empty.pop()).expect("a community of two leaves one empty");
            best = 0.0;
        } else if R::ALONE && to != from && self.size[from as usize] == 0 {
            self.empty.push(from);
        }
        self.cells[to as usize].total += mu;
        self.size[to as usize] += 1;
        (to, best - stay)
    }

    /// Queue the neighbours of `u`, which moved, that are outside its new
    /// community and not waiting.
    fn queue_neighbors(&self, u: u32, queue: &mut VecDeque<u32>) {
        let to = self.comm(u);
        for &v in self.graph.neighbors(self.ws, u).0 {
            if self.comm(v) != to {
                self.queue(v, queue);
            }
        }
    }

    /// Queue node `v` unless it waits there.
    #[inline(always)]
    fn queue(&self, v: u32, queue: &mut VecDeque<u32>) {
        let slot = &self.slot[v as usize];
        if slot.load(Relaxed) != QUEUED {
            slot.store(QUEUED, Relaxed);
            queue.push_back(v);
        }
    }

    /// Settle the nodes of a batch looked ahead at, in order. Whether to stop
    /// there.
    fn settle(&mut self, batch: &mut Batch, pace: &mut Pace) -> bool {
        batch.changed.clear();
        batch.lost.clear();
        batch.losses.clear();
        batch.shifts.clear();
        batch.movers.clear();
        batch.last_shift.clear();
        batch.last_shift.resize(batch.nodes.len(), NONE);
        for look in &batch.looks[..batch.used] {
            for (i, seen) in look.seen.iter().enumerate() {
                if let Some(ahead) = look.seen.get(i + PREFETCH / 2) {
                    prefetch(&self.cells, ahead.from as usize);
                    prefetch(&self.size, ahead.from as usize);
                    prefetch(&self.comm, ahead.node as usize);
                }
                if pace.stops_before() {
                    return true;
                }
                let (u, from) = (seen.node, seen.from);
                let last = batch.last_shift[seen.slot as usize];
                let before = self.cells[from as usize].total;
                let (to, gain) = if last != NONE && !self.exact {
                    match self.visit(u) {
                        None => (from, 0.0),
                        Some(gain) => (self.comm(u), gain),
                    }
                } else {
                    let mu = seen.mass;
                    self.shift(&batch.shifts, last);
                    let into_from = seen.into_from + self.shifted(from);
                    let stay = self.leave(from, mu, into_from);
                    // What the others are worth at most, now.
                    let most = seen.rest
                        + (self.rule.scale() * mu * batch.losses.most) * (1.0 + 1e-9)
                        + mu * self.rounding
                        + 1e-9 * seen.into_all;
                    let known = last == NONE
                        && self.weigh_best(look, seen, &batch.changed, None, most, stay);
                    if !known {
                        self.better.clear();
                        let may_gain = if last == NONE {
                            &batch.lost
                        } else {
                            &batch.changed
                        };
                        let again = Some((may_gain, last != NONE));
                        if !self.weigh_best(look, seen, &batch.changed, again, seen.rest, stay) {
                            self.better.clear();
                            self.shift(&batch.shifts, last);
                            self.shifted(from);
                            self.weigh_all(look, seen, last != NONE, stay);
                        }
                    }
                    self.join(from, mu, stay)
                };
                self.comm[u as usize].store(to, Relaxed);
                if to != from {
                    pace.gained(gain);
                    batch.changed.add(from);
                    batch.changed.add(to);
                    if self.size[from as usize] > 0 {
                        batch.lost.add(from);
                        batch.losses.add(from, seen.mass);
                    }
                    batch.movers.push((u, seen.slot));
                    for &(slot, weight) in &look.inside[seen.inside.clone()] {
                        let last = &mut batch.last_shift[slot as usize];
                        batch.shifts.push(Shift {
                            from,
                            to,
                            weight,
                            before: *last,
                        });
                        *last = batch.shifts.len() as u32 - 1;
                    }
                } else if self.cells[from as usize].total.to_bits() != before.to_bits() {
                    // Out and in again can round.
                    batch.changed.add(from);
                    batch.lost.add(from);
                    let total = self.cells[from as usize].total;
                    batch.losses.add(from, (before - total).max(0.0));
                }
                if pace.done(seen.degree as usize + 1) {
                    return true;
                }
            }
        }
        false
    }

    /// Consider the communities near a node whose worth matters: the best the
    /// look ahead saw and, with `again`, those that could have come to be
    /// worth more since. None of the others is worth more than `rest`. Whether
    /// that settles it; if not, nothing considered counts.
    ///
    /// Without a neighbour that moved, the ones to look at again are those
    /// that lost mass. With one (`again.1`; its weights are in the cells) they
    /// are among all that changed.
    fn weigh_best(
        &mut self,
        look: &Look,
        seen: &Seen,
        changed: &Changed,
        again: Option<(&Changed, bool)>,
        rest: f64,
        stay: f64,
    ) -> bool {
        let mu = seen.mass;
        // What a community must be worth to count, and to be taken for one of
        // the others: between the two, which is chosen may hang on those.
        let bar = stay + EPS;
        let (floor, low) = match rest > bar {
            true => (rest + EPS, rest + EPS + EPS),
            false => (bar, bar),
        };
        let mut known = true;
        let mut most = f64::NEG_INFINITY;
        let mut weigh = |better: &mut Vec<(u32, f64)>, c: u32, gain: f64| {
            if gain > low {
                better.push((c, gain));
                most = most.max(gain);
            } else if gain > floor {
                known = false;
            }
        };
        for near in &look.best[seen.best.clone()] {
            if !changed.has(near.comm) {
                weigh(&mut self.better, near.comm, near.gain);
            } else if !matches!(again, Some((_, true))) {
                let total = self.cells[near.comm as usize].total;
                let gain = self.worth(mu, near.into, total);
                weigh(&mut self.better, near.comm, gain);
            }
        }
        let Some((may_gain, shifted)) = again else {
            return known && (rest <= bar || most > low);
        };
        for (i, &c) in look.comm[seen.near.clone()].iter().enumerate() {
            if c != seen.from && may_gain.has(c) {
                let into = look.into[seen.near.start + i] + self.shifted(c);
                // No weight into it once some moved: every neighbour there has
                // left. (Otherwise, its edges there weigh nothing.)
                if into > 0.0 || !shifted {
                    let gain = self.worth(mu, into, self.cells[c as usize].total);
                    weigh(&mut self.better, c, gain);
                }
            }
        }
        // The communities only neighbours in the batch moved to.
        let mut met = std::mem::take(&mut self.met);
        for c in met.drain(..) {
            let into = self.shifted(c);
            if into > 0.0 {
                let gain = self.worth(mu, into, self.cells[c as usize].total);
                weigh(&mut self.better, c, gain);
            }
        }
        self.met = met;
        // The others: none beats staying, or one that is kept beats them all.
        known && (rest <= bar || most > low)
    }

    /// Consider every community near a node, its neighbours' moves in the
    /// cells.
    fn weigh_all(&mut self, look: &Look, seen: &Seen, shifted: bool, stay: f64) {
        let mu = seen.mass;
        for i in seen.near.clone() {
            let c = look.comm[i];
            if c == seen.from {
                continue;
            }
            let into = look.into[i] + self.shifted(c);
            if into > 0.0 || !shifted {
                let gain = self.worth(mu, into, self.cells[c as usize].total);
                self.consider(c, seen.from, gain, stay);
            }
        }
        let mut met = std::mem::take(&mut self.met);
        for c in met.drain(..) {
            let into = self.shifted(c);
            if into > 0.0 {
                let gain = self.worth(mu, into, self.cells[c as usize].total);
                self.consider(c, seen.from, gain, stay);
            }
        }
        self.met = met;
    }

    /// Take from community `c`'s cell what the visited node's weight into it
    /// changed by.
    #[inline(always)]
    fn shifted(&mut self, c: u32) -> f64 {
        match std::mem::replace(&mut self.cells[c as usize].into, UNMET) {
            UNMET => 0.0,
            by => by,
        }
    }

    /// Note in the cells how the visited node's weights have changed: the list
    /// of `shifts` that ends in `last`.
    #[inline(always)]
    fn shift(&mut self, shifts: &[Shift], mut last: u32) {
        while last != NONE {
            let s = shifts[last as usize];
            let mut add =
                |c: u32, w: f64| tally(&mut self.cells[c as usize].into, &mut self.met, c, w);
            add(s.from, -s.weight);
            add(s.to, s.weight);
            last = s.before;
        }
    }

    /// Queue the neighbours of the batch's movers as [`Mover::queue_neighbors`]
    /// would after each: those outside the mover's new community that were not
    /// waiting then. The nodes after a mover in the batch still were, and a
    /// node moves once in a batch, so the others are where they were then.
    fn wake(&self, batch: &mut Batch, shared_from: usize, queue: &mut VecDeque<u32>) {
        let find = |found: &mut Vec<u32>, movers: &[(u32, u32)]| {
            for (i, &(u, slot)) in movers.iter().enumerate() {
                if let Some(&(next, _)) = movers.get(i + 1) {
                    self.expect_neighbors(next);
                }
                let to = self.comm(u);
                let nbrs = self.graph.neighbors(self.ws, u).0;
                for (i, &v) in nbrs.iter().enumerate() {
                    if let Some(&ahead) = nbrs.get(i + PREFETCH) {
                        prefetch(&self.comm, ahead as usize);
                    }
                    if self.comm(v) != to {
                        let theirs = self.slot[v as usize].load(Relaxed);
                        if theirs < slot || theirs == IDLE {
                            found.push(v);
                        }
                    }
                }
            }
        };
        let work = |&(u, _): &(u32, u32)| self.degree(u) + 1;
        let pieces = cut(&batch.movers, work, shared_from);
        if batch.woken.len() < pieces.len() {
            batch.woken.resize_with(pieces.len(), Vec::new);
        }
        let woken = &mut batch.woken[..pieces.len()];
        let movers = &batch.movers;
        let run = |(found, piece): (&mut Vec<u32>, &Range<usize>)| {
            found.clear();
            find(found, &movers[piece.clone()]);
        };
        if pieces.len() > 1 {
            woken.par_iter_mut().zip(pieces.par_iter()).for_each(run);
        } else {
            woken.iter_mut().zip(&pieces).for_each(run);
        }
        for &u in &batch.nodes {
            self.slot[u as usize].store(IDLE, Relaxed);
        }
        for &v in woken.iter().flatten() {
            self.queue(v, queue);
        }
    }
}

/// `items` in pieces of about equal `work`, a few per thread, or whole when
/// all of it is under `shared_from`.
fn cut<T>(items: &[T], work: impl Fn(&T) -> usize, shared_from: usize) -> Vec<Range<usize>> {
    let total: usize = items.iter().map(&work).sum();
    let size = match total < shared_from {
        true => usize::MAX,
        false => (total / (8 * current_num_threads())).max(1),
    };
    let mut pieces = Vec::new();
    let (mut start, mut filled) = (0, 0);
    for (i, item) in items.iter().enumerate() {
        filled += work(item);
        if filled >= size {
            pieces.push(start..i + 1);
            (start, filled) = (i + 1, 0);
        }
    }
    if start < items.len() {
        pieces.push(start..items.len());
    }
    pieces
}

/// The nodes taken off the queue together, and what is found of them.
#[derive(Default)]
struct Batch {
    nodes: Vec<u32>,
    /// What each piece of the batch looked at, the first `used` of them.
    looks: Vec<Look>,
    used: usize,
    tallies: Vec<Mutex<Places>>,
    /// The communities changed so far, and those of them that lost mass and
    /// have some left.
    changed: Changed,
    lost: Changed,
    losses: Losses,
    /// The neighbours that moved of the nodes after them in the batch, each
    /// node's as a list that ends in `last_shift`.
    shifts: Vec<Shift>,
    last_shift: Vec<u32>,
    /// The nodes that moved, with their places in the batch.
    movers: Vec<(u32, u32)>,
    woken: Vec<Vec<u32>>,
}

/// No [`Shift`].
const NONE: u32 = u32::MAX;

/// A neighbour of a node went from one community to another.
#[derive(Clone, Copy)]
struct Shift {
    from: u32,
    to: u32,
    weight: f64,
    /// The node's shift before this one.
    before: u32,
}

/// How many of the communities near a node the look ahead ranks.
const BEST: usize = 8;

/// What a look ahead at a piece of the batch found.
#[derive(Default)]
struct Look {
    seen: Vec<Seen>,
    /// The communities near each node, its own too, and its weight into each.
    comm: Vec<u32>,
    into: Vec<f64>,
    /// The [`BEST`] of them for each node.
    best: Vec<Near>,
    /// Neighbours later in the batch, by place, with the edge's weight.
    inside: Vec<(u32, f64)>,
}

/// A node as the look ahead found it.
struct Seen {
    node: u32,
    slot: u32,
    from: u32,
    degree: u32,
    mass: f64,
    /// Its weight into its own community.
    into_from: f64,
    near: Range<usize>,
    best: Range<usize>,
    /// Its weight into all communities.
    into_all: f64,
    /// What the best of the communities not among the best is worth.
    rest: f64,
    inside: Range<usize>,
}

/// Another community a node has an edge into, and what a move there is worth.
#[derive(Clone, Copy, Default)]
struct Near {
    comm: u32,
    into: f64,
    gain: f64,
}

/// A worker's table from communities to their places in [`Look::comm`].
///
/// An entry is a community and the count of those met by the worker before it,
/// so the entries of the nodes before are known as old and never cleared.
#[derive(Default)]
struct Places {
    table: Vec<u64>,
    met: u32,
}

impl Places {
    /// Ready the table for a node of `degree` neighbours: the count its
    /// entries start from, and the shift that hashes for its size.
    fn begin(&mut self, degree: usize) -> (u32, u32) {
        let size = (2 * degree).next_power_of_two().max(16);
        if self.table.len() < size {
            self.table = vec![0; size];
            self.met = 0;
        }
        if self.met as usize + degree >= u32::MAX as usize {
            self.table.fill(0);
            self.met = 0;
        }
        // An entry of 0 is no entry: counts start from 1.
        (self.met + 1, 32 - size.trailing_zeros())
    }
}

impl Batch {
    /// Take the nodes at the front of `queue`, which stay there, up to a
    /// batch: their work.
    fn fill(&mut self, graph: &Graph, queue: &VecDeque<u32>, share: Share) -> usize {
        self.nodes.clear();
        let mut work = 0;
        for (i, &u) in queue.iter().enumerate().take(share.nodes) {
            if let Some(&ahead) = queue.get(i + PREFETCH) {
                prefetch(&graph.offsets, ahead as usize);
            }
            self.nodes.push(u);
            work += graph.offsets[u as usize + 1] - graph.offsets[u as usize] + 1;
            if work >= share.slots {
                break;
            }
        }
        work
    }

    /// Look at every node of the batch as things stand.
    fn look<W: Weight, R: Rule>(&mut self, mover: &Mover<W, R>, shared_from: usize) {
        let nodes = &self.nodes;
        for (slot, &u) in nodes.iter().enumerate() {
            if let Some(&ahead) = nodes.get(slot + PREFETCH) {
                prefetch(&mover.comm, ahead as usize);
                prefetch(&mover.slot, ahead as usize);
            }
            mover.slot[u as usize].store(slot as u32, Relaxed);
            let comm = &mover.comm[u as usize];
            comm.store(comm.load(Relaxed) | IN_BATCH, Relaxed);
        }
        let pieces = cut(nodes, |&u| mover.degree(u) + 1, shared_from);
        if self.looks.len() < pieces.len() {
            self.looks.resize_with(pieces.len(), Look::default);
        }
        self.used = pieces.len();
        let threads = current_num_threads().max(1);
        if self.tallies.len() < threads {
            self.tallies.resize_with(threads, Mutex::default);
        }
        let tallies = &self.tallies;
        self.looks[..pieces.len()]
            .par_iter_mut()
            .zip(pieces.par_iter())
            .for_each(|(look, piece)| {
                let mut tally = tallies[worker_index() % tallies.len()]
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                look.at(mover, nodes, piece.clone(), &mut tally);
            });
    }
}

impl Look {
    fn at<W: Weight, R: Rule>(
        &mut self,
        mover: &Mover<W, R>,
        nodes: &[u32],
        piece: Range<usize>,
        places: &mut Places,
    ) {
        self.seen.clear();
        self.comm.clear();
        self.into.clear();
        self.best.clear();
        self.inside.clear();
        for slot in piece {
            let u = nodes[slot];
            if let Some(&next) = nodes.get(slot + 2) {
                mover.expect(next);
            }
            if let Some(&next) = nodes.get(slot + 1) {
                mover.expect_neighbors(next);
            }
            let from = mover.comm(u);
            let mu = mover.mass[u as usize];
            let (near, best, inside) = (self.comm.len(), self.best.len(), self.inside.len());
            let (nbrs, wts) = mover.graph.neighbors(mover.ws, u);
            let (first, shift) = places.begin(nbrs.len());
            let mask = (1usize << (32 - shift)) - 1;
            for (i, (&v, &w)) in nbrs.iter().zip(wts).enumerate() {
                if let Some(&ahead) = nbrs.get(i + PREFETCH) {
                    prefetch(&mover.comm, ahead as usize);
                }
                let mut c = mover.comm[v as usize].load(Relaxed);
                if c & IN_BATCH != 0 {
                    c &= !IN_BATCH;
                    let theirs = mover.slot[v as usize].load(Relaxed);
                    if theirs > slot as u32 {
                        self.inside.push((theirs, w.get()));
                    }
                }
                let mut at = (c.wrapping_mul(0x9E37_79B1) >> shift) as usize;
                loop {
                    let entry = places.table[at];
                    let count = entry as u32;
                    if count < first {
                        let place = (self.comm.len() - near) as u32;
                        places.table[at] = u64::from(c) << 32 | u64::from(first + place);
                        self.comm.push(c);
                        self.into.push(w.get());
                        prefetch(&mover.cells, c as usize);
                        break;
                    }
                    if (entry >> 32) as u32 == c {
                        self.into[near + (count - first) as usize] += w.get();
                        break;
                    }
                    at = (at + 1) & mask;
                }
            }
            places.met += (self.comm.len() - near) as u32;
            let (mut into_from, mut into_all) = (0.0, 0.0);
            let mut rest = f64::NEG_INFINITY;
            // The least gain among the best, once there are enough.
            let mut bar = f64::NEG_INFINITY;
            for (&c, &into) in self.comm[near..].iter().zip(&self.into[near..]) {
                into_all += into;
                if c == from {
                    into_from = into;
                    continue;
                }
                let gain = mover.worth(mu, into, mover.cells[c as usize].total);
                if gain <= bar {
                    rest = rest.max(gain);
                    continue;
                }
                let new = Near {
                    comm: c,
                    into,
                    gain,
                };
                let ranked = &mut self.best[best..];
                if ranked.len() < BEST {
                    self.best.push(new);
                } else {
                    let least = ranked.iter_mut().min_by(|a, b| a.gain.total_cmp(&b.gain));
                    let least = least.expect("some are ranked");
                    rest = rest.max(least.gain);
                    *least = new;
                }
                let ranked = &self.best[best..];
                if ranked.len() == BEST {
                    bar = ranked.iter().fold(f64::INFINITY, |b, x| b.min(x.gain));
                }
            }
            self.seen.push(Seen {
                node: u,
                slot: slot as u32,
                from,
                degree: mover.graph.degree(u) as u32,
                mass: mu,
                into_from,
                into_all,
                near: near..self.comm.len(),
                best: best..self.best.len(),
                rest,
                inside: inside..self.inside.len(),
            });
        }
    }
}

/// The communities a batch has changed so far: one bit each, shared by those
/// that hash alike, so that asking after one costs no cache miss. One that
/// did not change may be said to have, which only costs time.
struct Changed(Vec<u64>);

const CHANGED_BITS: u32 = 18;

impl Default for Changed {
    fn default() -> Changed {
        Changed(vec![0; 1 << (CHANGED_BITS - 6)])
    }
}

impl Changed {
    #[inline(always)]
    fn at(c: u32) -> (usize, u64) {
        let bit = c.wrapping_mul(0x9E37_79B1) >> (32 - CHANGED_BITS);
        ((bit >> 6) as usize, 1 << (bit & 63))
    }

    #[inline(always)]
    fn has(&self, c: u32) -> bool {
        let (word, bit) = Changed::at(c);
        self.0[word] & bit != 0
    }

    #[inline(always)]
    fn add(&mut self, c: u32) {
        let (word, bit) = Changed::at(c);
        self.0[word] |= bit;
    }

    fn clear(&mut self) {
        self.0.fill(0);
    }
}

/// How much mass the communities of a batch have lost: a sum for all that hash
/// alike, so at least each one's own.
struct Losses {
    sums: Vec<f64>,
    /// The largest.
    most: f64,
}

const LOSS_BITS: u32 = 12;

impl Default for Losses {
    fn default() -> Losses {
        Losses {
            sums: vec![0.0; 1 << LOSS_BITS],
            most: 0.0,
        }
    }
}

impl Losses {
    #[inline(always)]
    fn add(&mut self, c: u32, mass: f64) {
        let sum = &mut self.sums[(c.wrapping_mul(0x9E37_79B1) >> (32 - LOSS_BITS)) as usize];
        *sum += mass;
        self.most = self.most.max(*sum);
    }

    fn clear(&mut self) {
        self.sums.fill(0.0);
        self.most = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::super::louvain::by_weights;
    use super::*;
    use crate::topology::Topology;

    /// Local moving as it was before it looked ahead: the nodes one by one.
    fn one_by_one<W: Weight>(
        graph: &Graph,
        ws: &[W],
        mass: &[f64],
        scale: f64,
        seed: u64,
        mut comm: Vec<u32>,
    ) -> (Vec<u32>, usize, f64) {
        let n = graph.n();
        let alone = Cell {
            into: UNMET,
            total: 0.0,
        };
        let mut cells = vec![alone; n];
        let mut size = vec![0u32; n];
        for (&c, &m) in comm.iter().zip(mass) {
            cells[c as usize].total += m;
            size[c as usize] += 1;
        }
        let mut empty: Vec<u32> = (0..n as u32).filter(|&c| size[c as usize] == 0).collect();
        let mut queue: VecDeque<u32> = shuffled_order(n, seed).into();
        let mut queued = vec![true; n];
        // The communities the visited node has an edge into.
        let mut met: Vec<u32> = Vec::new();
        // The communities a move to could beat staying, with their gains.
        let mut better: Vec<(u32, f64)> = Vec::new();

        let sweep = n + ws.len();
        let (mut work, mut next_check) = (0usize, sweep);
        let (mut gained, mut since_check) = (0.0f64, 0.0f64);
        while let Some(u) = queue.pop_front() {
            queued[u as usize] = false;
            // The order is random, so ask for the next nodes' places early: for
            // the next one's adjacency, and for what finds the one after's.
            if let Some(&next) = queue.get(1) {
                prefetch(&graph.offsets, next as usize);
                prefetch(&comm, next as usize);
                prefetch(mass, next as usize);
            }
            if let Some(&next) = queue.front() {
                let at = graph.offsets[next as usize];
                if at < ws.len() {
                    prefetch(&graph.targets, at);
                    prefetch(ws, at);
                }
            }
            let (from, mu) = (comm[u as usize], mass[u as usize]);
            let (nbrs, wts) = graph.neighbors(ws, u);
            for (i, (&v, &w)) in nbrs.iter().zip(wts).enumerate() {
                if let Some(&ahead) = nbrs.get(i + PREFETCH) {
                    prefetch(&comm, ahead as usize);
                }
                if let Some(&ahead) = nbrs.get(i + PREFETCH / 2) {
                    prefetch(&cells, comm[ahead as usize] as usize);
                }
                let c = comm[v as usize];
                tally(&mut cells[c as usize].into, &mut met, c, w.get());
            }
            // Without u in it, what staying is worth; then the best move, in
            // ascending community id, so that a tie goes to the smallest.
            cells[from as usize].total -= mu;
            size[from as usize] -= 1;
            let worth = |cell: Cell| cell.into.max(0.0) - scale * mu * cell.total;
            let stay = worth(cells[from as usize]);
            let (mut to, mut best) = (from, stay);
            let bar = stay + EPS;
            for c in met.drain(..) {
                let gain = worth(cells[c as usize]);
                cells[c as usize].into = UNMET;
                if c != from && gain > bar {
                    better.push((c, gain));
                }
            }
            if better.len() > 1 {
                better.sort_unstable_by_key(|&(c, _)| c);
            }
            for (c, gain) in better.drain(..) {
                if gain > best + EPS {
                    (to, best) = (c, gain);
                }
            }
            // Alone, a node is worth 0.
            if size[from as usize] > 0 && best < -EPS {
                to = empty.pop().expect("a community of two leaves one empty");
                best = 0.0;
            } else if to != from && size[from as usize] == 0 {
                empty.push(from);
            }
            cells[to as usize].total += mu;
            size[to as usize] += 1;
            if to != from {
                comm[u as usize] = to;
                since_check += best - stay;
                for &v in nbrs {
                    if comm[v as usize] != to && !std::mem::replace(&mut queued[v as usize], true) {
                        queue.push_back(v);
                    }
                }
            }
            work += nbrs.len() + 1;
            if work >= next_check {
                gained += since_check;
                if since_check * 2.0 / graph.m2 < SWEEP_GAIN_THRESHOLD || work >= sweep * MAX_SWEEPS
                {
                    since_check = 0.0;
                    break;
                }
                since_check = 0.0;
                next_check = work + sweep;
            }
        }
        gained += since_check;
        let c = size.iter().filter(|&&s| s > 0).count();
        (renumber(&comm), c, gained)
    }

    /// A seeded stream of numbers below a bound (an LCG's high bits).
    fn stream(mut x: u64) -> impl FnMut(u32) -> u32 {
        move |below| {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((x >> 33) % u64::from(below)) as u32
        }
    }

    /// `n` nodes in groups of `size`, `inside` edges within a group for each
    /// edge between any two nodes, and half of the edges at a few hubs.
    fn graph(n: u32, m: usize, size: u32, inside: u32, seed: u64) -> Topology {
        let mut next = stream(seed);
        let (mut src, mut dst) = (Vec::new(), Vec::new());
        for _ in 0..m {
            let u = if next(2) == 0 { next(5) } else { next(n) };
            let v = match next(inside + 1) {
                0 => next(n),
                _ => (u / size * size + next(size)).min(n - 1),
            };
            src.push(u);
            dst.push(v);
        }
        Topology::build(n as usize, src, dst)
    }

    #[test]
    fn looking_ahead_changes_nothing() {
        let mut moved = 0;
        for seed in 0..12u64 {
            let mut next = stream(seed + 1000);
            let n = 20 + next(400);
            let m = (n * (1 + next(8))) as usize;
            let t = graph(n, m, 5 + next(40), next(6), seed);
            // None; whole numbers; with zeros among them; ones whose sums
            // depend on their order.
            let whole: Vec<f64> = (0..m).map(|_| f64::from(1 + next(4))).collect();
            let zeros: Vec<f64> = (0..m).map(|_| f64::from(next(3))).collect();
            let rough: Vec<f64> = whole.iter().map(|w| w.sqrt() / 3.0).collect();
            for weights in [None, Some(&whole), Some(&zeros), Some(&rough)] {
                let g = Graph::from_topology(&t, weights.map(|w| &w[..]), None, None);
                let ones = vec![1.0; g.n()];
                let given = renumber(&(0..n).map(|_| next(n / 3)).collect::<Vec<_>>());
                for (mass, scale) in [
                    (&g.k, 1.0 / g.m2),
                    (&g.k, 0.0),
                    (&g.k, 6.0 / g.m2),
                    (&ones, 0.05),
                    (&ones, 0.5),
                ] {
                    for start in [(0..n).collect::<Vec<_>>(), given.clone()] {
                        by_weights!(&g.weights, ws => {
                            let one = one_by_one(&g, ws, mass, scale, seed, start.clone());
                            moved += usize::from(one.0 != start);
                            for (slots, nodes) in [(1, 1), (40, 1000), (1 << 20, 7), (1 << 20, 1 << 20)] {
                                for from in [0, 60] {
                                    let share = Share { slots, nodes, from };
                                    let ahead =
                                        move_nodes_by(&g, ws, mass, scale, seed, start.clone(), share);
                                    assert_eq!(ahead.comm, one.0);
                                    assert_eq!(
                                        (ahead.communities, ahead.gain.to_bits()),
                                        (one.1, one.2.to_bits())
                                    );
                                }
                            }
                        });
                    }
                }
            }
        }
        assert!(moved > 400, "{moved}");
    }

    /// Without a community of its own to go to, a node can be best off where
    /// its edges weigh nothing: one that was far from the best when looked at,
    /// until its other member left in the same batch.
    #[test]
    fn an_edge_of_no_weight_still_leads_somewhere() {
        // Node 0 is with 1 and 2; 3 with 4, but it belongs with 5; and there
        // are twelve pairs from 7 on. Node 0 has edges of no weight to 4 and to
        // one of each pair.
        let mut edges = vec![(0, 1, 1.0), (1, 2, 200.0), (3, 5, 40.0), (4, 6, 1.0)];
        edges.push((0, 4, 0.0));
        let mut start = vec![0u32, 0, 0, 1, 1, 2, 3];
        for i in 0..12u32 {
            edges.push((7 + 2 * i, 8 + 2 * i, 5.0));
            edges.push((0, 7 + 2 * i, 0.0));
            start.extend([4 + i, 4 + i]);
        }
        let n = start.len();
        let (src, dst) = edges.iter().map(|&(u, v, _)| (u, v)).unzip();
        let weights: Vec<f64> = edges.iter().map(|e| e.2).collect();
        let t = Topology::build(n, src, dst);
        let g = Graph::from_topology(&t, Some(&weights), None, None);
        let rule = Neighboring {
            resolution: 2.0,
            m2: g.m2,
        };
        let ran = |from| {
            let share = Share {
                slots: 1 << 20,
                nodes: 2,
                from,
            };
            let pace = Pace::new(g.m2, 1000, 1e-7, 1);
            by_weights!(&g.weights, ws => {
                move_in_order(&g, ws, &g.k, rule, vec![3, 0], start.clone(), pace, share)
            })
        };
        let one = ran(usize::MAX);
        assert_eq!(one.moves, 2);
        assert_eq!(one.comm[0], one.comm[4]);
        assert_eq!(ran(0), one);
    }

    #[test]
    fn the_same_on_any_thread_count() {
        let t = graph(3000, 60_000, 60, 3, 4);
        let g = Graph::from_topology(&t, None, None, None);
        let start: Vec<u32> = (0..3000).collect();
        by_weights!(&g.weights, ws => {
            let one = one_by_one(&g, ws, &g.k, 1.0 / g.m2, 3, start.clone());
            assert_eq!(move_nodes(&g, ws, &g.k, 1.0 / g.m2, 3, start.clone()), one);
            #[cfg(feature = "rayon")]
            for threads in [1, 2, 3, 8] {
                let pool = rayon::ThreadPoolBuilder::new()
                    .num_threads(threads)
                    .build()
                    .unwrap();
                let ours = pool.install(|| move_nodes(&g, ws, &g.k, 1.0 / g.m2, 3, start.clone()));
                assert_eq!(ours, one, "{threads} threads");
            }
        });
    }
}
