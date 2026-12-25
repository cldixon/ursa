//! The global minimum cut: the lightest set of edges whose removal splits
//! the whole graph, read as undirected, in two.
//!
//! Stoer and Wagner's algorithm (1997), which NetworkX's `stoer_wagner` runs,
//! visits the nodes so that each next one has the most edge weight to those
//! already visited, after which the last two nodes can be contracted: one pass
//! of `O(m + n log n)` for every node. This is Nagamochi, Ono and Ibaraki's
//! refinement of it (1994), which contracts every edge the same pass certifies.
//! While `v` is visited, an edge to an unvisited `w` that brings the weight
//! between `w` and the visited nodes to `r` shows that no cut lighter than `r`
//! separates the two; if `r` is no less than the lightest cut known, `v` and `w`
//! are one node from then on. Each pass also:
//!
//! - knows some cuts: each single (contracted) node against the rest, and the
//!   visited nodes against the rest at every point of the pass;
//! - contracts an edge that carries at least half of all the weight at one of
//!   its ends (Padberg and Rinaldi 1990): moving that end across a cut to the
//!   other end makes the cut no heavier, so only the cut around that end alone,
//!   which is known, is lost. That shortens long chains.
//!
//! The last node of a pass is always contracted, so there are at most `n`
//! passes, as in Stoer and Wagner, and the result is exact. Real graphs have a
//! node of small degree, and take a few passes. A graph that does not (a large
//! regular lattice) can take many, so the work is capped
//! ([`GLOBAL_CUT_MAX_WORK`]), counted in edges read and so the same on every
//! run.
//!
//! Two things end the passes early, neither changing the cut returned, as a
//! later pass replaces it only by a lighter one:
//!
//! - no cut is lighter than the lightest edge left;
//! - where whole weights add up exactly and a pass has contracted next to
//!   nothing, the lightest cut known is checked against the least cut there is,
//!   found another way ([`least_cut`]): a cut separates the ends of some edge
//!   of a spanning tree, so it is the least of the maximum flows between those.
//!   In the graphs where the passes are slow, all alike everywhere, such a flow
//!   stays near the edge, and each is found on its own, in parallel.
//!
//! Nodes are taken in the order of their original ids and rows in edge order:
//! which of several minimum cuts is returned does not depend on a locality
//! relabel. The pass is serial, and what runs in parallel around it (making the
//! graphs, the flows) has one result, so it does not depend on threads either.

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::Mutex;

use crate::blocks::Blocks;
use crate::parallel::*;
use crate::topology::{Adjacency, EdgeMask, Topology};

/// The most edge ends and nodes [`global_min_cut`] reads over all its passes
/// before it gives up, as the engine calls it: about a minute. It leaves room
/// for a pass for every node of a graph of tens of thousands, and for hundreds
/// over one of millions.
pub const GLOBAL_CUT_MAX_WORK: u64 = 10_000_000_000;

/// A minimum cut of a graph.
#[derive(Debug, Clone, PartialEq)]
pub struct GlobalMinCut {
    /// The total weight of the rows between the two sides, in edge order;
    /// `None` when there is no cut, with fewer than two nodes.
    pub weight: Option<f64>,
    /// The side, 0 or 1, of each node: 0 for the first in the order of the
    /// original ids, and for a node left out.
    pub side: Vec<u8>,
}

/// [`global_min_cut`] gave up: the graph is too large and too evenly
/// connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooMuchWork {
    /// The nodes it started with...
    pub nodes: usize,
    /// ...and how many were left to contract.
    pub left: usize,
}

/// The edge ends from which a graph is read and made in parallel.
const PARALLEL_MIN_ENDS: u64 = 1 << 16;

/// What each worker of a parallel loop writes over, made once and used again.
struct Scratch<T>(Mutex<Vec<T>>);

impl<T> Scratch<T> {
    fn new() -> Scratch<T> {
        Scratch(Mutex::new(Vec::new()))
    }

    fn with<R>(&self, make: impl FnOnce() -> T, f: impl FnOnce(&mut T) -> R) -> R {
        let spare = self.0.lock().expect("no panic while held").pop();
        let mut scratch = spare.unwrap_or_else(make);
        let result = f(&mut scratch);
        self.0.lock().expect("no panic while held").push(scratch);
        result
    }
}

/// `f` of consecutive ranges that cover the nodes of the CSR `offsets`, in
/// parallel if it is large, the results in order.
fn by_blocks<R: Send>(offsets: &[u64], f: impl Fn(Range<usize>) -> R + Sync + Send) -> Vec<R> {
    let ends = offsets[offsets.len() - 1];
    let serial = current_num_threads() <= 1 || in_worker();
    // (A `Part` counts its edges in a `u32`.)
    if ends < PARALLEL_MIN_ENDS || serial && ends < 1 << 31 {
        vec![f(0..offsets.len() - 1)]
    } else {
        Blocks::of_offsets(offsets).map(f)
    }
}

/// A weighted graph without self-loops or parallel edges, each edge at both
/// its ends.
struct Contracted {
    offsets: Vec<u64>,
    to: Vec<u32>,
    weight: Vec<f64>,
}

/// The edges of some consecutive nodes of a [`Contracted`].
struct Part {
    /// Where each node's end.
    upto: Vec<u64>,
    to: Vec<u32>,
    weight: Vec<f64>,
}

impl Part {
    /// Adds `weight` to the edge to `w` of the node whose first edge is
    /// `first`. `at[w]` is where the edge to `w` is, if one is there.
    #[inline]
    fn add(&mut self, at: &mut [u32], first: usize, w: u32, weight: f64) {
        let i = at[w as usize] as usize;
        if i >= first && self.to.get(i) == Some(&w) {
            self.weight[i] += weight;
        } else {
            at[w as usize] = self.to.len() as u32;
            self.to.push(w);
            self.weight.push(weight);
        }
    }
}

impl Contracted {
    fn n(&self) -> usize {
        self.offsets.len() - 1
    }

    /// The edge ends.
    fn ends(&self) -> usize {
        self.to.len()
    }

    #[inline]
    fn slots(&self, v: u32) -> Range<usize> {
        self.offsets[v as usize] as usize..self.offsets[v as usize + 1] as usize
    }

    /// The nodes joined to `v` and the weights they are joined by.
    #[inline]
    fn edges(&self, v: u32) -> impl Iterator<Item = (u32, f64)> + '_ {
        let slots = self.slots(v);
        (self.to[slots.clone()].iter().copied()).zip(self.weight[slots].iter().copied())
    }

    /// The graph whose node `c` has the edges `fill(at, part, c)` adds to
    /// `part`, at most `bound[c + 1] - bound[c]` of them.
    fn make(
        bound: &[u64],
        fill: impl Fn(&mut [u32], &mut Part, usize) + Sync + Send,
    ) -> Contracted {
        let k = bound.len() - 1;
        let scratch = Scratch::new();
        let mut parts = by_blocks(bound, |nodes| {
            let most = (bound[nodes.end] - bound[nodes.start]) as usize;
            let mut part = Part {
                upto: Vec::with_capacity(nodes.len()),
                to: Vec::with_capacity(most),
                weight: Vec::with_capacity(most),
            };
            scratch.with(
                || vec![0u32; k],
                |at| {
                    for c in nodes {
                        fill(at, &mut part, c);
                        part.upto.push(part.to.len() as u64);
                    }
                },
            );
            part
        });
        drop(scratch);
        let mut offsets = Vec::with_capacity(k + 1);
        offsets.push(0);
        if parts.len() == 1 {
            let part = parts.remove(0);
            offsets.extend(part.upto);
            return Contracted {
                offsets,
                to: part.to,
                weight: part.weight,
            };
        }
        let ends = parts.iter().map(|p| p.to.len()).sum();
        let (mut to, mut weight) = (Vec::with_capacity(ends), Vec::with_capacity(ends));
        for part in parts {
            let before = to.len() as u64;
            offsets.extend(part.upto.iter().map(|e| before + e));
            to.extend_from_slice(&part.to);
            weight.extend_from_slice(&part.weight);
        }
        Contracted {
            offsets,
            to,
            weight,
        }
    }

    /// The graph of the rows of `topo` that `mask` keeps and that weigh above
    /// 0, over `nodes`; `place` says where in `nodes` a node is. Each node's
    /// edges are in the order of their first rows.
    fn new(
        topo: &Topology,
        mask: Option<&EdgeMask>,
        weights: Option<&[f64]>,
        nodes: &[u32],
        place: &[u32],
    ) -> Contracted {
        let out = topo.out();
        let mut inc = topo.incoming_for_call();
        if std::ptr::eq(&*inc, out) {
            // A symmetric view, whose in-rows are not the rows that come in.
            inc = std::borrow::Cow::Owned(Adjacency::transpose(out, topo.n_nodes()));
        }
        let mut bound = Vec::with_capacity(nodes.len() + 1);
        bound.push(0u64);
        for &v in nodes {
            let ends = u64::from(out.degree(v)) + u64::from(inc.degree(v));
            bound.push(bound[bound.len() - 1] + ends);
        }
        // Both read here, not first inside the parallel loop. Those of the
        // in-adjacency are not kept.
        let out_rows: &[u32] = out.edge_ids.get();
        inc.edge_ids.with(|in_rows| {
            let rows_of = Scratch::new();
            Contracted::make(&bound, |at, part, c| {
                rows_of.with(Vec::new, |rows: &mut Vec<u64>| {
                    rows.clear();
                    let v = nodes[c];
                    for (adj, ids) in [(out, out_rows), (&*inc, in_rows)] {
                        let mut slot = adj.offsets[v as usize] as usize;
                        adj.for_each_neighbor(v, |w| {
                            rows.push(u64::from(ids[slot]) << 32 | u64::from(w));
                            slot += 1;
                        });
                    }
                    // Mostly two runs in order, which this only merges.
                    rows.sort();
                    let first = part.to.len();
                    for &row in rows.iter() {
                        let (e, w) = ((row >> 32) as u32, row as u32);
                        if w == v || !mask.is_none_or(|m| m.keep(e)) {
                            continue;
                        }
                        let weight = weights.map_or(1.0, |x| x[e as usize]);
                        if weight > 0.0 {
                            part.add(at, first, place[w as usize], weight);
                        }
                    }
                })
            })
        })
    }

    /// This graph with each node `v` made part of `into[v]`, of `k` nodes.
    fn contract(&self, into: &[u32], k: usize) -> Contracted {
        // The nodes grouped by the one they become, and the ends these have.
        let mut start = vec![0usize; k + 1];
        let mut bound = vec![0u64; k + 1];
        for (v, &c) in into.iter().enumerate() {
            start[c as usize + 1] += 1;
            bound[c as usize + 1] += self.slots(v as u32).len() as u64;
        }
        for i in 0..k {
            start[i + 1] += start[i];
            bound[i + 1] += bound[i];
        }
        let mut fill = start.clone();
        let mut members = vec![0u32; into.len()];
        for (v, &c) in into.iter().enumerate() {
            members[fill[c as usize]] = v as u32;
            fill[c as usize] += 1;
        }
        Contracted::make(&bound, |at, part, c| {
            let first = part.to.len();
            for &v in &members[start[c]..start[c + 1]] {
                for (w, weight) in self.edges(v) {
                    let d = into[w as usize];
                    if d as usize != c {
                        part.add(at, first, d, weight);
                    }
                }
            }
        })
    }

    /// Which nodes node 0 does not reach; `None` if it reaches them all.
    fn beyond(&self) -> Option<Vec<bool>> {
        let mut beyond = vec![true; self.n()];
        beyond[0] = false;
        let mut queue = vec![0u32];
        let mut at = 0;
        while at < queue.len() {
            for &w in &self.to[self.slots(queue[at])] {
                if std::mem::replace(&mut beyond[w as usize], false) {
                    queue.push(w);
                }
            }
            at += 1;
        }
        (queue.len() < self.n()).then_some(beyond)
    }

    /// Per node, the total weight of its edges and the most one weighs; and
    /// the least any edge weighs.
    fn degrees(&self) -> (Vec<(f64, f64)>, f64) {
        let parts = by_blocks(&self.offsets, |nodes| {
            let mut least = f64::INFINITY;
            let degree = |v: usize| {
                self.weight[self.slots(v as u32)]
                    .iter()
                    .fold((0.0, 0.0f64), |(sum, most), &w| {
                        least = least.min(w);
                        (sum + w, most.max(w))
                    })
            };
            (nodes.map(degree).collect::<Vec<_>>(), least)
        });
        let least = parts.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
        (parts.into_iter().flat_map(|p| p.0).collect(), least)
    }
}

/// The representative of `v`'s set, halving the path to it.
fn find(parent: &mut [u32], mut v: u32) -> u32 {
    while parent[v as usize] != v {
        parent[v as usize] = parent[parent[v as usize] as usize];
        v = parent[v as usize];
    }
    v
}

/// Unites the sets of the representatives `a` and `b`; that of both.
fn union(parent: &mut [u32], a: u32, b: u32) -> u32 {
    // The smaller stays, so the sets are numbered by their first nodes.
    let root = a.min(b);
    parent[a.max(b) as usize] = root;
    root
}

/// The nodes not visited yet by their weight to those visited, the heaviest
/// first and of those the first in node order: a heap of four children a node,
/// with each node in it once.
struct Heap {
    /// A weight, finite and above 0, so that its bits compare as it does.
    heap: Vec<(u64, u32)>,
    /// One more than where each node is in the heap, or 0.
    place: Vec<u32>,
}

impl Heap {
    fn new(n: usize) -> Heap {
        Heap {
            heap: Vec::new(),
            place: vec![0; n],
        }
    }

    fn before(a: (u64, u32), b: (u64, u32)) -> bool {
        a.0 > b.0 || a.0 == b.0 && a.1 < b.1
    }

    fn put(&mut self, i: usize, x: (u64, u32)) {
        self.heap[i] = x;
        self.place[x.1 as usize] = i as u32 + 1;
    }

    /// Puts `x` at `i` or where it belongs above.
    fn up(&mut self, mut i: usize, x: (u64, u32)) {
        while i > 0 {
            let above = (i - 1) / 4;
            if !Heap::before(x, self.heap[above]) {
                break;
            }
            self.put(i, self.heap[above]);
            i = above;
        }
        self.put(i, x);
    }

    /// Takes out what is at `i`.
    fn take(&mut self, mut i: usize) -> u32 {
        let taken = self.heap[i].1;
        self.place[taken as usize] = 0;
        let x = self.heap.pop().expect("one at i");
        if i == self.heap.len() {
            return taken;
        }
        loop {
            let below = 4 * i + 1..(4 * i + 5).min(self.heap.len());
            let first = below.reduce(|a, b| match Heap::before(self.heap[b], self.heap[a]) {
                true => b,
                false => a,
            });
            match first {
                Some(c) if Heap::before(self.heap[c], x) => {
                    self.put(i, self.heap[c]);
                    i = c;
                }
                _ => break,
            }
        }
        self.up(i, x);
        taken
    }

    /// Node `w` has weight `r` now, no less than it had.
    #[inline]
    fn raise(&mut self, w: u32, r: f64) {
        let x = (r.to_bits(), w);
        let i = match self.place[w as usize] {
            0 => {
                self.heap.push(x);
                self.heap.len() - 1
            }
            place => place as usize - 1,
        };
        self.up(i, x);
    }

    /// Takes node `w` out if it is there.
    fn remove(&mut self, w: u32) {
        if let Some(i) = self.place[w as usize].checked_sub(1) {
            self.take(i as usize);
        }
    }

    fn pop(&mut self) -> Option<u32> {
        (!self.heap.is_empty()).then(|| self.take(0))
    }
}

/// One pass from node 0: the nodes in the order visited and each one's weight
/// to those visited before it, uniting in `parent` the ends of the edges no cut
/// lighter than `best` separates.
///
/// Weights to the visited nodes count up to `best` only: nodes that have that
/// much are taken in the order they got there, without a queue, and the edges
/// are certified just the same (Henzinger, Noe, Schulz and Strash 2018).
fn scan(g: &Contracted, best: f64, parent: &mut [u32]) -> (Vec<u32>, Vec<f64>) {
    let n = g.n();
    let mut order = Vec::with_capacity(n);
    let mut r = vec![0.0f64; n];
    let mut visited = vec![false; n];
    let mut ready: VecDeque<u32> = VecDeque::new();
    let mut queue = Heap::new(n);
    let mut v = 0u32;
    let mut last = (0, 0);
    loop {
        visited[v as usize] = true;
        order.push(v);
        let mut root = find(parent, v);
        for (w, weight) in g.edges(v) {
            if visited[w as usize] {
                continue;
            }
            let before = r[w as usize];
            let after = before + weight;
            r[w as usize] = after;
            if after >= best {
                let other = find(parent, w);
                root = union(parent, root, other);
                if before < best {
                    queue.remove(w);
                    ready.push_back(w);
                }
            } else {
                queue.raise(w, after);
            }
            last = (v, w);
        }
        // None of these is visited: a node is in one of the two, once.
        match ready.pop_front().or_else(|| queue.pop()) {
            Some(w) => v = w,
            None => {
                // All the last one's weight is to visited nodes, which is no
                // less than `best`: certified, but for rounding.
                let (a, b) = (find(parent, last.0), find(parent, last.1));
                union(parent, a, b);
                return (order, r);
            }
        }
    }
}

/// The search for the maximum flow between the two ends of an edge.
struct Between {
    /// Per edge end, the flow along it: minus that along the other end.
    flow: Vec<f64>,
    /// The edge ends with some.
    used: Vec<u32>,
    /// Per node, which end has reached it (1 or 2, 0 for neither) and by which
    /// edge end: into it from the first, out of it to the second.
    reached: Vec<(u32, u32)>,
    /// The nodes each end has reached.
    queues: [Vec<u32>; 2],
}

impl Between {
    fn new(g: &Contracted) -> Between {
        Between {
            flow: vec![0.0; g.ends()],
            used: Vec::new(),
            reached: vec![(0, 0); g.n()],
            queues: [Vec::new(), Vec::new()],
        }
    }

    /// The maximum flow between `u` and the node edge end `edge` joins it to,
    /// or `cap` if that is less; `None` if finding it takes more than `limit`
    /// edges read. And the edges read. `other[s]` is the other end of `s`.
    fn flow(
        &mut self,
        g: &Contracted,
        other: &[u32],
        (u, edge): (u32, u32),
        cap: f64,
        limit: u64,
    ) -> (Option<f64>, u64) {
        let v = g.to[edge as usize];
        let mut value = g.weight[edge as usize];
        self.send(other, edge, value);
        let mut work = 0;
        while value < cap && work <= limit {
            let Some(joint) = self.join(g, other, (u, v), &mut work, limit) else {
                break;
            };
            // Back from the joint to `u`, and on from it to `v`.
            let mut path = vec![joint];
            let mut at = g.to[other[joint as usize] as usize];
            while at != u {
                path.push(self.reached[at as usize].1);
                at = g.to[other[path[path.len() - 1] as usize] as usize];
            }
            at = g.to[joint as usize];
            while at != v {
                path.push(self.reached[at as usize].1);
                at = g.to[path[path.len() - 1] as usize];
            }
            let more = (path.iter())
                .map(|&s| g.weight[s as usize] - self.flow[s as usize])
                .fold(f64::INFINITY, f64::min);
            path.iter().for_each(|&s| self.send(other, s, more));
            value += more;
            self.forget();
        }
        self.forget();
        for s in self.used.drain(..) {
            self.flow[s as usize] = 0.0;
            self.flow[other[s as usize] as usize] = 0.0;
        }
        ((work <= limit).then_some(value.min(cap)), work)
    }

    fn send(&mut self, other: &[u32], s: u32, more: f64) {
        self.flow[s as usize] += more;
        self.flow[other[s as usize] as usize] -= more;
        self.used.push(s);
    }

    fn forget(&mut self) {
        for queue in &mut self.queues {
            for x in queue.drain(..) {
                self.reached[x as usize] = (0, 0);
            }
        }
    }

    /// Searches from `u` and from `v` by the edges with room left, whichever
    /// has read fewer, until an edge joins the two: that edge end, from `u`'s
    /// side to `v`'s. `None` if none does, or past `limit`.
    fn join(
        &mut self,
        g: &Contracted,
        other: &[u32],
        (u, v): (u32, u32),
        work: &mut u64,
        limit: u64,
    ) -> Option<u32> {
        self.reached[u as usize] = (1, 0);
        self.reached[v as usize] = (2, 0);
        self.queues[0].push(u);
        self.queues[1].push(v);
        let (mut read, mut next) = ([0, 0], [0, 0]);
        loop {
            let from = usize::from(read[1] < read[0]);
            let &x = self.queues[from].get(next[from])?;
            next[from] += 1;
            let slots = g.slots(x);
            read[from] += slots.len() as u64;
            *work += slots.len() as u64;
            if *work > limit {
                return None;
            }
            for s in slots {
                // The room from `x`, or to it.
                let flow = if from == 0 {
                    self.flow[s]
                } else {
                    -self.flow[s]
                };
                if g.weight[s] - flow <= 0.0 {
                    continue;
                }
                let y = g.to[s];
                let edge = if from == 0 { s as u32 } else { other[s] };
                let way = self.reached[y as usize].0;
                if way == 0 {
                    self.reached[y as usize] = (from as u32 + 1, edge);
                    self.queues[from].push(y);
                } else if way != from as u32 + 1 {
                    return Some(edge);
                }
            }
        }
    }
}

/// The least a cut of `g`, connected and of whole weights, weighs, or `best` if
/// that is less; `None` if finding it takes much more than `budget` edges read,
/// which does not depend on the threads.
fn least_cut(g: &Contracted, best: f64, budget: u64) -> Option<f64> {
    let ends = u32::try_from(g.ends()).ok()?;
    let mut work = u64::from(ends);
    // The other end of each edge end: the ends in the order of the nodes they
    // lead to, then matched to those nodes' own.
    let mut other = vec![0u32; g.ends()];
    {
        let mut fill: Vec<u64> = g.offsets.clone();
        let mut into = vec![0u32; g.ends()];
        for (s, &w) in g.to.iter().enumerate() {
            into[fill[w as usize] as usize] = s as u32;
            fill[w as usize] += 1;
        }
        let mut at = vec![0u32; g.n()];
        let mut tail = vec![0u32; g.ends()];
        for v in 0..g.n() as u32 {
            tail[g.slots(v)].fill(v);
        }
        for v in 0..g.n() as u32 {
            for s in g.slots(v) {
                at[g.to[s] as usize] = s as u32;
            }
            for &s in &into[g.slots(v)] {
                other[s as usize] = at[tail[s as usize] as usize];
            }
        }
    }
    // A spanning tree: each edge as a node and an edge end of it.
    let mut tree: Vec<(u32, u32)> = Vec::with_capacity(g.n());
    let mut seen = vec![false; g.n()];
    seen[0] = true;
    let mut queue = VecDeque::from([0u32]);
    while let Some(v) = queue.pop_front() {
        for s in g.slots(v) {
            let w = g.to[s];
            if !std::mem::replace(&mut seen[w as usize], true) {
                tree.push((v, s as u32));
                queue.push_back(w);
            }
        }
    }
    let mut least = best;
    let scratch = Scratch::new();
    // Every flow of a block has the same cap and limit, whichever ends first.
    let mut flows = |edges: &[(u32, u32)], work: &mut u64, long: &mut Vec<(u32, u32)>| {
        let limit = budget.saturating_sub(*work) / edges.len() as u64;
        let one = |&edge: &(u32, u32)| {
            scratch.with(
                || Between::new(g),
                |b: &mut Between| b.flow(g, &other, edge, least, limit),
            )
        };
        let found: Vec<(Option<f64>, u64)> = edges.par_iter().map(one).collect();
        for (&edge, (value, read)) in edges.iter().zip(found) {
            *work += read;
            match value {
                Some(value) => least = least.min(value),
                None => long.push(edge),
            }
        }
        *work < budget
    };
    // More at a time as they turn out short, then the longer ones again with
    // more room each.
    let (mut long, mut rest, mut size) = (Vec::new(), &tree[..], 64);
    while !rest.is_empty() {
        let (now, later) = rest.split_at(size.min(rest.len()));
        if !flows(now, &mut work, &mut long) {
            return None;
        }
        (rest, size) = (later, (2 * size).min(4096));
    }
    for now in long.chunks(16) {
        let mut longer = Vec::new();
        if !flows(now, &mut work, &mut longer) || !longer.is_empty() {
            return None;
        }
    }
    Some(least)
}

/// A cut of least total weight of the graph of the rows `mask` keeps, read as
/// undirected, over the nodes `keep` accepts (a node left out has no kept row).
/// `weights[e]` is row `e`'s weight, finite and at least 0; `None` is 1 per
/// row. Rows between the same two nodes, whichever way they run, add up, and a
/// self-loop is on neither side.
///
/// A graph in several components, rows of weight 0 aside, has a cut of weight
/// 0: the component of the first node against the rest.
///
/// # Errors
///
/// When the edges and nodes read would exceed `max_work` (see the module docs).
pub fn global_min_cut(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    weights: Option<&[f64]>,
    keep: impl Fn(u32) -> bool,
    max_work: u64,
) -> Result<GlobalMinCut, TooMuchWork> {
    let mut side = vec![0u8; topo.n_nodes()];
    // The kept nodes in node order, and each node's place among them.
    let nodes: Vec<u32> = (0..topo.n_nodes() as u32)
        .map(|o| topo.node_of_original(o))
        .filter(|&v| keep(v))
        .collect();
    let n = nodes.len();
    if n < 2 {
        return Ok(GlobalMinCut { weight: None, side });
    }
    let mut place = vec![u32::MAX; topo.n_nodes()];
    for (i, &v) in nodes.iter().enumerate() {
        place[v as usize] = i as u32;
    }
    let g = Contracted::new(topo, mask, weights, &nodes, &place);
    drop(place);
    // Whether all sums of weights are exact.
    let whole = weights.is_none_or(|w| {
        w.iter().all(|w| w.fract() == 0.0)
            && g.weight.iter().sum::<f64>() < (1u64 << f64::MANTISSA_DIGITS) as f64
    });
    let mut other = lightest(g, whole, max_work)?;
    if other[0] {
        other.iter_mut().for_each(|o| *o = !*o);
    }
    for (&v, &o) in nodes.iter().zip(&other) {
        side[v as usize] = u8::from(o);
    }
    // The rows between the sides, and their sum in edge order.
    let out = topo.out();
    let _ = out.edge_ids.get();
    let mut across: Vec<u32> = by_blocks(&out.offsets, |us| {
        let mut across = Vec::new();
        for u in us {
            out.for_each_neighbor_row(u as u32, |v, e| {
                if side[u] != side[v as usize] && mask.is_none_or(|m| m.keep(e)) {
                    across.push(e);
                }
            });
        }
        across
    })
    .concat();
    let weight = match weights {
        None => across.len() as f64,
        Some(w) => {
            across.sort_unstable();
            // From 0.0: the sum of no rows is -0.0.
            across.iter().fold(0.0, |sum, &e| sum + w[e as usize])
        }
    };
    Ok(GlobalMinCut {
        weight: Some(weight),
        side,
    })
}

/// The passes still to come, at the rate of the last one, from which
/// [`least_cut`] is tried.
const SLOW_PASSES: u64 = 64;

/// The nodes on one side of a cut of least weight of a graph of two nodes or
/// more: if it is in several components, those node 0 does not reach. `whole`
/// says that its weights are whole numbers whose sums are exact.
fn lightest(mut g: Contracted, whole: bool, max_work: u64) -> Result<Vec<bool>, TooMuchWork> {
    let n = g.n();
    // The node of `g` each node is part of.
    let mut label: Vec<u32> = (0..n as u32).collect();
    let mut best = f64::INFINITY;
    let mut side = vec![false; n];
    let mut work = 0u64;
    // No cut is lighter than this.
    let mut floor = 0.0f64;
    // The most nodes left for `least_cut` to be tried.
    let mut try_from = n;
    while g.n() > 1 {
        let k = g.n();
        work += (k + g.ends()) as u64;
        if work > max_work {
            if let Some(beyond) = (k == n).then(|| g.beyond()).flatten() {
                return Ok(beyond);
            }
            return Err(TooMuchWork { nodes: n, left: k });
        }
        // The cuts around one node.
        let (degree, least_edge) = g.degrees();
        let (v, &(least, _)) = (degree.iter().enumerate())
            .min_by(|a, b| a.1 .0.total_cmp(&b.1 .0))
            .expect("a node");
        if least < best {
            best = least;
            side = label.iter().map(|&l| l as usize == v).collect();
        }
        floor = floor.max(least_edge);
        if best <= floor {
            // In several components, only at first, it is another cut.
            let beyond = (k == n).then(|| g.beyond()).flatten();
            return Ok(beyond.unwrap_or(side));
        }
        let mut parent: Vec<u32> = (0..k as u32).collect();
        // The edges with half the weight at an end. An end that took part in
        // a contraction has another weight now, so it is not tested.
        let mut merged = vec![false; k];
        for v in 0..k as u32 {
            if merged[v as usize] {
                continue;
            }
            let (total, most) = degree[v as usize];
            if most < total / 2.0 {
                continue;
            }
            if let Some((w, _)) = g.edges(v).find(|e| e.1 >= total / 2.0) {
                let (a, b) = (find(&mut parent, v), find(&mut parent, w));
                union(&mut parent, a, b);
                merged[v as usize] = true;
                merged[w as usize] = true;
            }
        }
        let (order, r) = scan(&g, best, &mut parent);
        if order.len() < k {
            // Only a graph in several components, and so only at first.
            let mut beyond = vec![true; k];
            order.iter().for_each(|&v| beyond[v as usize] = false);
            return Ok(beyond);
        }
        // The lightest cut between the nodes visited so far and the rest. It
        // is a running sum, so its weight is taken again from its edges.
        let (mut crossing, mut lightest, mut upto) = (0.0, f64::INFINITY, 0);
        for (i, &v) in order[..k - 1].iter().enumerate() {
            crossing += degree[v as usize].0 - 2.0 * r[v as usize];
            if crossing < lightest {
                (lightest, upto) = (crossing, i + 1);
            }
        }
        if lightest < best {
            let mut inside = vec![false; k];
            order[..upto]
                .iter()
                .for_each(|&v| inside[v as usize] = true);
            let weight: f64 = (order[..upto].iter())
                .flat_map(|&v| g.edges(v))
                .filter(|e| !inside[e.0 as usize])
                .map(|e| e.1)
                .sum();
            if weight < best {
                best = weight;
                side = label.iter().map(|&l| inside[l as usize]).collect();
                if best <= floor {
                    break;
                }
            }
        }
        // Contract, the new nodes in the order of their first ones.
        let mut next = 0;
        let mut into = vec![0u32; k];
        for v in 0..k as u32 {
            let root = find(&mut parent, v);
            into[v as usize] = if root == v {
                next += 1;
                next - 1
            } else {
                into[root as usize]
            };
        }
        label.iter_mut().for_each(|l| *l = into[*l as usize]);
        g = g.contract(&into, next as usize);
        // At this rate, the passes still to come and what they would read.
        let k_left = g.n() as u64;
        let passes = k_left / (k as u64 - k_left);
        if whole && passes >= SLOW_PASSES && g.n() <= try_from {
            let to_read = passes.saturating_mul(k_left + g.ends() as u64) / 2;
            let budget = (to_read / 4).min(max_work.saturating_sub(work));
            // Not counted as work: it is a small part of the passes', and a
            // graph they are done with in time stays so.
            match least_cut(&g, best, budget) {
                Some(least) if best <= least => break,
                Some(least) => (floor, try_from) = (least, 0),
                None => try_from = g.n() / 2,
            }
        }
    }
    Ok(side)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::topology::NodeOrder;

    fn random(seed: u64) -> impl FnMut(u32) -> u32 {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        move |k| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            ((x >> 20) % u64::from(k)) as u32
        }
    }

    fn all(_: u32) -> bool {
        true
    }

    /// The weight against every split of small random multigraphs; the sides
    /// are such a split; relabelled, the same one.
    #[test]
    fn matches_brute_force() {
        let mut connected = 0;
        for case in 0..3000u64 {
            let mut next = random(case + 1);
            let n = 2 + next(8);
            let m = next(4 * n);
            let rows: Vec<(u32, u32)> = (0..m).map(|_| (next(n), next(n))).collect();
            let weights: Option<Vec<f64>> = match case % 3 {
                0 => None,
                1 => Some((0..m).map(|_| f64::from(next(6))).collect()),
                _ => Some((0..m).map(|_| f64::from(1 + next(1000)) / 7.0).collect()),
            };
            let w = |e: usize| weights.as_ref().map_or(1.0, |w| w[e]);
            let cut = |s: u32| -> f64 {
                (rows.iter().enumerate())
                    .filter(|(_, r)| (s >> r.0 ^ s >> r.1) & 1 == 1)
                    .map(|(e, _)| w(e))
                    .fold(0.0, |a, b| a + b)
            };
            // Node 0 on side 0.
            let best = (1..1u32 << (n - 1))
                .map(|s| cut(s << 1))
                .fold(f64::INFINITY, f64::min);
            let (src, dst): (Vec<u32>, Vec<u32>) = rows.iter().copied().unzip();
            let t = Topology::build(n as usize, src.clone(), dst.clone());
            let got = global_min_cut(&t, None, weights.as_deref(), all, u64::MAX).unwrap();
            let s = got.side.iter().rev().fold(0, |s, &b| s << 1 | u32::from(b));
            assert!(s & 1 == 0 && s != 0, "{:?}", got.side);
            assert_eq!(got.weight, Some(cut(s)));
            assert!(
                (cut(s) - best).abs() < 1e-9,
                "{rows:?} {weights:?} {got:?} {best}"
            );
            connected += usize::from(best > 0.0);
            let moved = Topology::build_ordered(n as usize, src, dst, NodeOrder::InDegree);
            let other = global_min_cut(&moved, None, weights.as_deref(), all, u64::MAX).unwrap();
            let side = (0..n).map(|v| other.side[moved.node_of_original(v) as usize]);
            assert_eq!(side.collect::<Vec<_>>(), got.side);
            assert_eq!(other.weight, got.weight);
        }
        assert!(connected > 1000, "{connected}");
    }

    /// The side and the weight, to the bit, of the reference, on graphs of
    /// every kind: sparse and dense, lattices with and without a weak seam,
    /// whole weights and others, masked, compressed, in pieces.
    #[test]
    fn matches_the_reference() {
        let (mut late, mut tried) = (0, 0);
        for case in 0..900u64 {
            let mut next = random(case + 9);
            let mut rows: Vec<(u32, u32)> = Vec::new();
            let n = match case % 6 {
                // A grid that wraps round, or two with a few edges between.
                kind @ 0..=2 => {
                    let (a, b) = (9 + next(5), 9 + next(5));
                    let grids = 1 + u32::from(kind == 1);
                    for g in 0..grids {
                        for r in 0..a {
                            for c in 0..b {
                                let at = |r: u32, c: u32| (r % a * b + c % b) * grids + g;
                                rows.push((at(r, c), at(r, c + 1)));
                                rows.push((at(r + 1, c), at(r, c)));
                                if kind == 2 && next(3) == 0 {
                                    rows.push((at(r, c), at(r + 1, c + 1)));
                                }
                            }
                        }
                    }
                    for _ in 1..grids {
                        for _ in 0..2 + next(4) {
                            rows.push((2 * next(a * b), 2 * next(a * b) + 1));
                        }
                    }
                    a * b * grids
                }
                _ => {
                    let n = 5 + next(120);
                    for _ in 0..n * (1 + next(8)) {
                        rows.push((next(n), next(n)));
                    }
                    n
                }
            };
            for i in (1..rows.len()).rev() {
                rows.swap(i, next(i as u32 + 1) as usize);
            }
            let weights: Option<Vec<f64>> = match case / 6 % 5 {
                0 | 1 => None,
                2 => Some(rows.iter().map(|_| f64::from(1 + next(3))).collect()),
                3 => Some(rows.iter().map(|_| f64::from(next(5000))).collect()),
                _ => Some(rows.iter().map(|_| f64::from(1 + next(9)) / 7.0).collect()),
            };
            let kept: Vec<bool> = rows.iter().map(|_| next(40) > 0).collect();
            let mask = (case % 4 == 0).then(|| EdgeMask::from_bools(&kept));
            let (src, dst) = rows.iter().copied().unzip();
            let t = Topology::build(n as usize, src, dst);
            let t = if case % 5 == 0 { t.compressed(None) } else { t };
            let w = weights.as_deref();
            let want = reference::global_min_cut(&t, mask.as_ref(), w, all, u64::MAX).unwrap();
            let got = global_min_cut(&t, mask.as_ref(), w, all, u64::MAX).unwrap();
            assert_eq!(got.side, want.side, "case {case}");
            assert_eq!(
                got.weight.map(f64::to_bits),
                want.weight.map(f64::to_bits),
                "case {case}"
            );
            let ones = got.side.iter().filter(|&&s| s == 1).count();
            late += usize::from(ones > 1 && ones < n as usize - 1);
            tried += usize::from(case % 6 < 3 && case / 6 % 5 < 2);
        }
        assert!(late > 100 && tried > 100, "{late} {tried}");
    }

    /// [`least_cut`] against the reference's weight.
    #[test]
    fn the_least_of_the_flows_along_a_tree() {
        for case in 0..200u64 {
            let mut next = random(case + 5);
            let n = 3 + next(60);
            let mut rows: Vec<(u32, u32)> = (1..n).map(|v| (next(v), v)).collect();
            for _ in 0..n * next(6) {
                rows.push((next(n), next(n)));
            }
            let weights: Vec<f64> = rows.iter().map(|_| f64::from(1 + next(20))).collect();
            let (src, dst) = rows.iter().copied().unzip();
            let t = Topology::build(n as usize, src, dst);
            let nodes: Vec<u32> = (0..n).collect();
            let g = Contracted::new(&t, None, Some(&weights), &nodes, &nodes);
            let want = reference::global_min_cut(&t, None, Some(&weights), all, u64::MAX);
            let want = want.unwrap().weight;
            assert_eq!(least_cut(&g, f64::INFINITY, u64::MAX), want);
            assert_eq!(least_cut(&g, 1.0, u64::MAX), Some(1.0));
            assert_eq!(least_cut(&g, f64::INFINITY, 1), None);
        }
    }

    /// A lattice, where a pass contracts one edge, takes a few passes' work.
    #[test]
    fn a_lattice_is_quick() {
        let side = 200u32;
        let at = |r: u32, c: u32| (r % side) * side + c % side;
        let (src, dst) = (0..side * side)
            .map(|v| (v / side, v % side))
            .flat_map(|(r, c)| [(at(r, c), at(r, c + 1)), (at(r, c), at(r + 1, c))])
            .unzip();
        let t = Topology::build((side * side) as usize, src, dst);
        let c = global_min_cut(&t, None, None, all, 100_000_000).unwrap();
        assert_eq!(c.weight, Some(4.0));
        assert_eq!(c.side.iter().filter(|&&s| s == 0).count(), 1);
    }

    /// Larger graphs, against the least of the maximum flows from node 0 to
    /// each other node.
    #[test]
    fn matches_maximum_flows() {
        for case in 0..60u64 {
            let mut next = random(case + 77);
            let n = 20 + next(40);
            // A ring, so that it is connected, two halves, and few edges
            // between them.
            let mut rows: Vec<(u32, u32)> = (0..n).map(|v| (v, (v + 1) % n)).collect();
            for _ in 0..n * (1 + next(6)) {
                let (a, b) = (next(n), next(n));
                if a % 2 == b % 2 || next(10) == 0 {
                    rows.push((a, b));
                }
            }
            let weights: Vec<f64> = rows.iter().map(|_| f64::from(1 + next(5))).collect();
            let (src, dst) = rows.iter().copied().unzip();
            let t = Topology::build(n as usize, src, dst);
            for w in [None, Some(weights.as_slice())] {
                let best = (1..n)
                    .map(|v| {
                        let both = crate::Direction::Both;
                        crate::algo::max_flow(&t, None, w, 0, v, both)
                            .unwrap()
                            .value
                    })
                    .fold(f64::INFINITY, f64::min);
                let got = global_min_cut(&t, None, w, all, u64::MAX).unwrap();
                assert_eq!(got.weight, Some(best), "case {case}");
            }
        }
    }

    #[test]
    fn small_and_disconnected() {
        let cut = |t: &Topology, w: Option<&[f64]>| {
            let c = global_min_cut(t, None, w, all, u64::MAX).unwrap();
            (c.weight, c.side)
        };
        assert_eq!(
            cut(&Topology::build(0, vec![], vec![]), None),
            (None, vec![])
        );
        assert_eq!(
            cut(&Topology::build(1, vec![0], vec![0]), None),
            (None, vec![0])
        );
        assert_eq!(
            cut(&Topology::build(3, vec![], vec![]), None),
            (Some(0.0), vec![0, 1, 1])
        );
        // A row of weight 0 joins nothing.
        let t = Topology::build(4, vec![2, 0, 3], vec![0, 1, 1]);
        assert_eq!(
            cut(&t, Some(&[1.0, 0.0, 1.0])),
            (Some(0.0), vec![0, 1, 0, 1])
        );
        // A node left out is on no side.
        let mask = EdgeMask::from_bools(&[true, false, false]);
        let c = global_min_cut(&t, Some(&mask), None, |v| v != 1 && v != 3, u64::MAX).unwrap();
        assert_eq!((c.weight, c.side), (Some(1.0), vec![0, 0, 1, 0]));
    }

    /// A long cycle takes few passes, and the limit stops a run.
    #[test]
    fn a_long_cycle_and_the_limit() {
        let n = 200_000u32;
        let t = Topology::build(
            n as usize,
            (0..n).collect(),
            (0..n).map(|v| (v + 1) % n).collect(),
        );
        let c = global_min_cut(&t, None, None, all, 20 * u64::from(n)).unwrap();
        assert_eq!(c.weight, Some(2.0));
        let e = global_min_cut(&t, None, None, all, 10).unwrap_err();
        assert_eq!(
            e,
            TooMuchWork {
                nodes: 200_000,
                left: 200_000
            }
        );
    }

    /// The kernel before URSA-207, whose cuts the present one returns: every
    /// pass to the end, serial, with a binary heap.
    mod reference {
        use std::cmp::Reverse;
        use std::collections::{BinaryHeap, VecDeque};

        use super::super::super::edge_betweenness::kept_ends;
        use super::super::{GlobalMinCut, TooMuchWork};
        use crate::topology::{EdgeMask, Topology};

        /// A weighted graph without self-loops or parallel edges, each edge at both
        /// its ends.
        struct Contracted {
            offsets: Vec<usize>,
            edges: Vec<(u32, f64)>,
        }

        impl Contracted {
            fn n(&self) -> usize {
                self.offsets.len() - 1
            }

            fn edges(&self, v: u32) -> &[(u32, f64)] {
                &self.edges[self.offsets[v as usize]..self.offsets[v as usize + 1]]
            }

            /// The graph of `rows` (two ends and a weight above 0) over `n` nodes.
            fn new(n: usize, rows: impl Iterator<Item = (u32, u32, f64)> + Clone) -> Contracted {
                let mut offsets = vec![0usize; n + 1];
                for (u, v, _) in rows.clone() {
                    offsets[u as usize + 1] += 1;
                    offsets[v as usize + 1] += 1;
                }
                for i in 0..n {
                    offsets[i + 1] += offsets[i];
                }
                let mut fill = offsets.clone();
                let mut edges = vec![(0u32, 0.0f64); offsets[n]];
                for (u, v, w) in rows {
                    for (a, b) in [(u, v), (v, u)] {
                        edges[fill[a as usize]] = (b, w);
                        fill[a as usize] += 1;
                    }
                }
                let apart = Contracted { offsets, edges };
                // Parallel edges as one.
                let same: Vec<u32> = (0..n as u32).collect();
                apart.contract(&same, n)
            }

            /// This graph with each node `v` made part of `into[v]`, of `k` nodes.
            fn contract(&self, into: &[u32], k: usize) -> Contracted {
                // The nodes grouped by the one they become.
                let mut start = vec![0usize; k + 1];
                for &c in into {
                    start[c as usize + 1] += 1;
                }
                for i in 0..k {
                    start[i + 1] += start[i];
                }
                let mut fill = start.clone();
                let mut members = vec![0u32; into.len()];
                for (v, &c) in into.iter().enumerate() {
                    members[fill[c as usize]] = v as u32;
                    fill[c as usize] += 1;
                }
                let mut offsets = Vec::with_capacity(k + 1);
                offsets.push(0);
                let mut edges: Vec<(u32, f64)> = Vec::new();
                // Where this node's edge to each other is, if at or past its first.
                let mut at = vec![usize::MAX; k];
                for c in 0..k {
                    let first = edges.len();
                    for &v in &members[start[c]..start[c + 1]] {
                        for &(w, weight) in self.edges(v) {
                            let d = into[w as usize] as usize;
                            if d == c {
                                continue;
                            }
                            if at[d] != usize::MAX && at[d] >= first {
                                edges[at[d]].1 += weight;
                            } else {
                                at[d] = edges.len();
                                edges.push((d as u32, weight));
                            }
                        }
                    }
                    offsets.push(edges.len());
                }
                Contracted { offsets, edges }
            }

            /// Which nodes node 0 reaches, and how many.
            fn reached(&self) -> (Vec<bool>, usize) {
                let mut seen = vec![false; self.n()];
                seen[0] = true;
                let mut queue = vec![0u32];
                let mut at = 0;
                while at < queue.len() {
                    for &(w, _) in self.edges(queue[at]) {
                        if !std::mem::replace(&mut seen[w as usize], true) {
                            queue.push(w);
                        }
                    }
                    at += 1;
                }
                (seen, queue.len())
            }
        }

        /// The representative of `v`'s set, halving the path to it.
        fn find(parent: &mut [u32], mut v: u32) -> u32 {
            while parent[v as usize] != v {
                parent[v as usize] = parent[parent[v as usize] as usize];
                v = parent[v as usize];
            }
            v
        }

        fn union(parent: &mut [u32], a: u32, b: u32) {
            let (a, b) = (find(parent, a), find(parent, b));
            // The smaller stays, so the sets are numbered by their first nodes.
            parent[a.max(b) as usize] = a.min(b);
        }

        /// One pass from node 0: the nodes in the order visited, uniting in `parent`
        /// the ends of the edges no cut lighter than `best` separates.
        ///
        /// Weights to the visited nodes count up to `best` only: nodes that have that
        /// much are taken in the order they got there, without a heap, and the edges
        /// are certified just the same (Henzinger, Noe, Schulz and Strash 2018).
        fn scan(g: &Contracted, best: f64, parent: &mut [u32]) -> (Vec<u32>, Vec<f64>) {
            let n = g.n();
            let mut order = Vec::with_capacity(n);
            // Each node's weight to the nodes visited before it.
            let mut r = vec![0.0f64; n];
            let mut visited = vec![false; n];
            let mut ready: VecDeque<u32> = VecDeque::new();
            // Weights are finite and above 0, so their bits compare as they do.
            let mut heap: BinaryHeap<(u64, Reverse<u32>)> = BinaryHeap::new();
            let mut v = 0u32;
            let mut last = (0, 0);
            loop {
                visited[v as usize] = true;
                order.push(v);
                for &(w, weight) in g.edges(v) {
                    if visited[w as usize] {
                        continue;
                    }
                    let before = r[w as usize];
                    let after = before + weight;
                    r[w as usize] = after;
                    if after >= best {
                        union(parent, v, w);
                        if before < best {
                            ready.push_back(w);
                        }
                    } else {
                        heap.push((after.to_bits(), Reverse(w)));
                    }
                    last = (v, w);
                }
                v = loop {
                    let next = ready.pop_front();
                    match next.or_else(|| heap.pop().map(|(_, Reverse(w))| w)) {
                        None => {
                            // All its weight is to visited nodes, which is no less
                            // than `best`: certified, but for rounding.
                            union(parent, last.0, last.1);
                            return (order, r);
                        }
                        Some(w) if !visited[w as usize] => break w,
                        Some(_) => {}
                    }
                };
            }
        }

        /// [`super::super::global_min_cut`].
        pub fn global_min_cut(
            topo: &Topology,
            mask: Option<&EdgeMask>,
            weights: Option<&[f64]>,
            keep: impl Fn(u32) -> bool,
            max_work: u64,
        ) -> Result<GlobalMinCut, TooMuchWork> {
            let mut side = vec![0u8; topo.n_nodes()];
            // The kept nodes in node order, and each node's place among them.
            let nodes: Vec<u32> = (0..topo.n_nodes() as u32)
                .map(|o| topo.node_of_original(o))
                .filter(|&v| keep(v))
                .collect();
            let n = nodes.len();
            if n < 2 {
                return Ok(GlobalMinCut { weight: None, side });
            }
            let mut place = vec![u32::MAX; topo.n_nodes()];
            for (i, &v) in nodes.iter().enumerate() {
                place[v as usize] = i as u32;
            }
            let ends = kept_ends(topo, mask);
            let weight_of = |e: usize| weights.map_or(1.0, |w| w[e]);
            let rows = ends.iter().enumerate().filter_map(|(e, &(u, v))| {
                let w = weight_of(e);
                (u != v && w > 0.0).then(|| (place[u as usize], place[v as usize], w))
            });
            let first = Contracted::new(n, rows);
            let (reached, count) = first.reached();
            let mut other: Vec<bool> = if count < n {
                reached.into_iter().map(|r| !r).collect()
            } else {
                lightest(first, max_work)?
            };
            if other[0] {
                other.iter_mut().for_each(|o| *o = !*o);
            }
            for (&v, &o) in nodes.iter().zip(&other) {
                side[v as usize] = u8::from(o);
            }
            let weight = (ends.iter().enumerate())
                .filter(|(_, (u, v))| u != v && side[*u as usize] != side[*v as usize])
                .map(|(e, _)| weight_of(e))
                // From 0.0: the sum of no rows is -0.0.
                .fold(0.0, |a, b| a + b);
            Ok(GlobalMinCut {
                weight: Some(weight),
                side,
            })
        }

        /// The nodes on one side of a cut of least weight of a connected graph of two
        /// nodes or more.
        fn lightest(mut g: Contracted, max_work: u64) -> Result<Vec<bool>, TooMuchWork> {
            let n = g.n();
            // The node of `g` each node is part of.
            let mut label: Vec<u32> = (0..n as u32).collect();
            let mut best = f64::INFINITY;
            let mut side = vec![false; n];
            let mut work = 0u64;
            while g.n() > 1 {
                let k = g.n();
                work += (k + g.edges.len()) as u64;
                if work > max_work {
                    return Err(TooMuchWork { nodes: n, left: k });
                }
                // The cuts around one node.
                let degree: Vec<f64> = (0..k as u32)
                    .map(|v| g.edges(v).iter().map(|e| e.1).sum())
                    .collect();
                let (v, &least) = (degree.iter().enumerate())
                    .min_by(|a, b| a.1.total_cmp(b.1))
                    .expect("a node");
                if least < best {
                    best = least;
                    side = label.iter().map(|&l| l as usize == v).collect();
                }
                let mut parent: Vec<u32> = (0..k as u32).collect();
                // The edges with half the weight at an end. An end that took part in
                // a contraction has another weight now, so it is not tested.
                let mut merged = vec![false; k];
                for v in 0..k as u32 {
                    if merged[v as usize] {
                        continue;
                    }
                    let half = degree[v as usize] / 2.0;
                    if let Some(&(w, _)) = g.edges(v).iter().find(|e| e.1 >= half) {
                        union(&mut parent, v, w);
                        merged[v as usize] = true;
                        merged[w as usize] = true;
                    }
                }
                let (order, r) = scan(&g, best, &mut parent);
                // The lightest cut between the nodes visited so far and the rest. It
                // is a running sum, so its weight is taken again from its edges.
                let (mut crossing, mut lightest, mut upto) = (0.0, f64::INFINITY, 0);
                for (i, &v) in order[..k - 1].iter().enumerate() {
                    crossing += degree[v as usize] - 2.0 * r[v as usize];
                    if crossing < lightest {
                        (lightest, upto) = (crossing, i + 1);
                    }
                }
                if lightest < best {
                    let mut inside = vec![false; k];
                    order[..upto]
                        .iter()
                        .for_each(|&v| inside[v as usize] = true);
                    let weight: f64 = (order[..upto].iter())
                        .flat_map(|&v| g.edges(v))
                        .filter(|e| !inside[e.0 as usize])
                        .map(|e| e.1)
                        .sum();
                    if weight < best {
                        best = weight;
                        side = label.iter().map(|&l| inside[l as usize]).collect();
                    }
                }
                // Contract, the new nodes in the order of their first ones.
                let mut next = 0;
                let mut into = vec![0u32; k];
                for v in 0..k as u32 {
                    let root = find(&mut parent, v);
                    into[v as usize] = if root == v {
                        next += 1;
                        next - 1
                    } else {
                        into[root as usize]
                    };
                }
                label.iter_mut().for_each(|l| *l = into[*l as usize]);
                g = g.contract(&into, next as usize);
            }
            Ok(side)
        }
    }
}
