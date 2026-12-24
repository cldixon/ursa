//! Several shortest paths between two nodes (URSA-184): the `k` least-cost
//! simple paths ([`k_shortest_paths`], NetworkX's `shortest_simple_paths`)
//! and every path of the least cost ([`all_shortest_paths`]).
//!
//! **A path is a sequence of nodes**, none repeated: parallel edges are one
//! step, at the least of their weights. Its cost is the sum of its weights
//! in `f64` from the source on, or without weights its number of edges, so
//! two paths are of equal cost when those sums are equal.
//!
//! **Order.** Paths come by cost; of equal cost the one of fewest edges
//! first; then in the graph's node order (original ids, see
//! [`Topology::original_id`]), compared node by node from the source. The
//! searches are serial and break every tie by that rule, so the paths are
//! the same on any thread count and under a locality relabel (#172).
//!
//! **k paths** are found by Yen's algorithm with Lawler's refinement: once a
//! path is taken, the paths not yet returned that shared its class are split
//! by where they leave it, one class per node of the path, and one search
//! finds the best path of each. The classes share no path, so none is found
//! twice. A search leaves nodes out through its own scratch, not through an
//! [`EdgeMask`], which would cost a pass over every edge per search; `mask`
//! is the caller's view and is only read.
//!
//! **The searches are goal-directed.** The first path of `k` costs a search,
//! and each of the others one per node of the path before it, all to the same
//! target. So a search back from the target ([`ToTarget`]) gives a lower
//! bound on what is left of a path from each node, and the searches after the
//! first leave out every node their class's best path cannot pass: first an
//! A* search finds what some path of the class costs, then the search proper
//! runs as it would have, among the nodes from which a path of that cost is
//! still possible. The second, not the first, picks the path, so that ties
//! fall as they do without bounds. The search back waits until the searches
//! forward have read a good part of the graph ([`GUIDED_SHARE`]), as between
//! two nodes near a hub they may be done before that, and is then taken in
//! steps, never having read more edges than they have.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, VecDeque};

use super::bfs::TotalF64;
use super::delta_stepping::edges_of;
use crate::topology::{Adjacency, Direction, EdgeMask, Topology};

/// One path from the source to the target.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SimplePath {
    /// Its nodes in order, the source and the target included.
    pub node: Vec<u32>,
    /// The cost from the source to each: 0 first, the path's cost last.
    pub cost: Vec<f64>,
}

/// What [`all_shortest_paths`] found.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShortestPaths {
    /// The paths, at most the limit given, in the module's order.
    pub paths: Vec<SimplePath>,
    /// Whether there are more than `paths`.
    pub truncated: bool,
    /// How many there are in all. `None` when that is not known: past
    /// `u64::MAX`, or truncated where edges of weight 0 on the paths make
    /// counting as hard as listing.
    pub total: Option<u64>,
}

/// The view searched: the edges followed and what they cost.
struct View<'a> {
    topo: &'a Topology,
    mask: Option<&'a EdgeMask>,
    weights: Option<&'a [f64]>,
    dir: Direction,
}

impl View<'_> {
    fn new<'a>(
        topo: &'a Topology,
        mask: Option<&'a EdgeMask>,
        weights: Option<&'a [f64]>,
        dir: Direction,
    ) -> View<'a> {
        if let Some(w) = weights {
            assert_eq!(
                w.len(),
                topo.n_edges(),
                "weights length must equal the edge count"
            );
        }
        View {
            topo,
            mask,
            weights,
            dir,
        }
    }

    /// Every step from `u`, with its cost.
    fn steps(&self, u: u32, mut f: impl FnMut(u32, f64)) {
        match self.weights {
            Some(w) => self
                .topo
                .for_each_weighted_neighbor(u, w, self.dir, self.mask, f),
            None => self
                .topo
                .for_each_neighbor(u, self.dir, self.mask, |v| f(v, 1.0)),
        }
    }

    fn order(&self, nodes: &[u32]) -> Vec<u32> {
        nodes.iter().map(|&v| self.topo.original_id(v)).collect()
    }

    /// Whether both are nodes, and not the same one.
    fn joins(&self, source: u32, target: u32) -> bool {
        let n = self.topo.n_nodes();
        (source as usize) < n && (target as usize) < n && source != target
    }
}

/// The edges a search reads before it looks whether the target is cut off
/// (see [`ToTarget::cut_off`]), and as many that look reads. Small in the
/// tests, so that theirs look.
const CUT_OFF_EDGES: u64 = if cfg!(test) { 16 } else { 4096 };

/// The searches are goal-directed once they have read one in this many of the
/// graph's edges. (From the start, 20 paths of 3 nodes to a hub took 1.7 times
/// as long as without bounds; those that read more gain by far more than the
/// quarter of a pass.) At once in the tests.
const GUIDED_SHARE: u64 = if cfg!(test) { u64::MAX } else { 4 };

/// The search back from the target: for each node, a lower bound on the cost
/// of a path from it to the target, over every edge of the view.
struct ToTarget<'a> {
    view: &'a View<'a>,
    /// The adjacencies that lead back. `None` until they are at hand.
    sides: Option<Vec<Cow<'a, Adjacency>>>,
    target: u32,
    /// The least cost known from each node `reached` to the target.
    dist: Vec<f64>,
    reached: Vec<bool>,
    /// For a node settled, its cost to the target as its bits, inverted: no
    /// cost is negative, so 0 is free to mark the others.
    settled: Vec<u64>,
    /// The scratch of [`Self::cut_off`]: the round that last met each node.
    seen: Vec<u32>,
    round: u32,
    /// The nodes to settle next: a heap, or without weights a queue.
    heap: BinaryHeap<Reverse<(TotalF64, u32)>>,
    queue: VecDeque<u32>,
    /// No node not settled is nearer the target than this.
    radius: f64,
    /// Whether some cost was too large to hold, so that a node may reach the
    /// target and not be reached here.
    overflowed: bool,
    /// The edges read so far.
    edges: u64,
}

impl<'a> ToTarget<'a> {
    fn new(view: &'a View<'a>, target: u32) -> ToTarget<'a> {
        let n = view.topo.n_nodes();
        let mut to = ToTarget {
            view,
            sides: None,
            target,
            dist: vec![0.0; n],
            reached: vec![false; n],
            settled: vec![0; n],
            seen: vec![0; n],
            round: 0,
            heap: BinaryHeap::new(),
            queue: VecDeque::new(),
            radius: 0.0,
            overflowed: false,
            edges: 0,
        };
        to.reached[target as usize] = true;
        match view.weights {
            Some(_) => to.heap.push(Reverse((TotalF64(0.0), target))),
            None => to.queue.push_back(target),
        }
        to
    }

    /// Whether the adjacencies that lead back can be read, once the searches
    /// forward have read `budget` edges. Against `Out` they are the
    /// in-adjacency: where it is not built, a transpose is made for this call
    /// alone (see [`Topology::incoming_for_call`]). That, or edge ids not
    /// built yet, waits until the searches have read as many edges as it
    /// will.
    fn ready(&mut self, budget: u64) -> bool {
        if self.sides.is_none() {
            let topo = self.view.topo;
            let by_row = self.view.mask.is_some() || self.view.weights.is_some();
            let at_hand = |adj: &Adjacency| !by_row || adj.edge_ids.is_built();
            let cheap = match self.view.dir {
                Direction::In => at_hand(topo.out()),
                // The searches forward read both.
                Direction::Both => true,
                Direction::Out if by_row => topo.incoming_if_built().is_some_and(at_hand),
                Direction::Out => topo.incoming_is_cheap(),
            };
            if cheap || budget >= topo.n_edges() as u64 {
                self.sides = Some(match self.view.dir {
                    Direction::Out => vec![topo.incoming_for_call()],
                    Direction::In => vec![Cow::Borrowed(topo.out())],
                    Direction::Both => {
                        vec![Cow::Borrowed(topo.out()), Cow::Borrowed(topo.incoming())]
                    }
                });
            }
        }
        self.sides.is_some()
    }

    /// The edges that lead to `u`, each to `f`: the node before and the cost.
    #[inline]
    fn steps_back(view: &View, sides: &[Cow<Adjacency>], u: u32, mut f: impl FnMut(u32, f64)) {
        for adj in sides {
            match (view.mask, view.weights) {
                (None, None) => adj.for_each_neighbor(u, |v| f(v, 1.0)),
                (mask, w) => adj.for_each_neighbor_row(u, |v, e| {
                    if mask.is_none_or(|m| m.keep(e)) {
                        f(v, w.map_or(1.0, |w| w[e as usize]));
                    }
                }),
            }
        }
    }

    /// How many edges [`Self::steps_back`] reads.
    fn degree(sides: &[Cow<Adjacency>], u: u32) -> u64 {
        sides.iter().map(|adj| u64::from(adj.degree(u))).sum()
    }

    /// Whether the search has settled `v`.
    fn has(&self, v: u32) -> bool {
        self.settled[v as usize] != 0
    }

    /// Go on while no more than `budget` edges are read in all, until `spur`
    /// is settled: from there on a wider search leaves out little more.
    fn grow(&mut self, budget: u64, spur: u32) {
        if self.has(spur) || !self.ready(budget) {
            return;
        }
        let sides = self.sides.as_ref().expect("ready");
        let (dist, reached) = (&mut self.dist, &mut self.reached);
        let (heap, queue) = (&mut self.heap, &mut self.queue);
        let weighted = self.view.weights.is_some();
        while self.settled[spur as usize] == 0 {
            let next = match weighted {
                true => heap.peek().map(|&Reverse((TotalF64(d), u))| (d, u)),
                false => queue.front().map(|&u| (dist[u as usize], u)),
            };
            let Some((du, u)) = next else {
                // Whatever is not settled does not reach the target.
                if !self.overflowed {
                    self.radius = f64::INFINITY;
                }
                return;
            };
            self.radius = du;
            let stale = self.settled[u as usize] != 0;
            let degree = Self::degree(sides, u);
            if !stale && self.edges + degree > budget {
                return;
            }
            match weighted {
                true => drop(heap.pop()),
                false => drop(queue.pop_front()),
            }
            if stale {
                continue;
            }
            self.settled[u as usize] = !du.to_bits();
            self.edges += degree;
            Self::steps_back(self.view, sides, u, |v, w| {
                let (i, nd) = (v as usize, du + w);
                if nd == f64::INFINITY {
                    self.overflowed |= w < f64::INFINITY;
                } else if !reached[i] || nd < dist[i] {
                    reached[i] = true;
                    dist[i] = nd;
                    match weighted {
                        true => heap.push(Reverse((TotalF64(nd), v))),
                        false => queue.push_back(v),
                    }
                }
            });
        }
    }

    /// Whether the nodes `closed` cut the target off from `spur`, but for
    /// steps from `spur` to `banned`: a search back that meets a dead end on
    /// every side. `false` too when `budget` edges do not give the answer.
    /// Where a target has few edges, all from nodes left out, this says so at
    /// once, and a search forward only after reading the graph.
    fn cut_off(&mut self, spur: u32, closed: &[bool], banned: &[u32], budget: u64) -> bool {
        let Some(sides) = &self.sides else {
            return false;
        };
        if self.round == u32::MAX {
            self.seen.fill(0);
            self.round = 0;
        }
        self.round += 1;
        let (seen, round) = (&mut self.seen, self.round);
        let mut stack = vec![self.target];
        seen[self.target as usize] = round;
        let (mut read, mut joined) = (0, false);
        while let Some(u) = stack.pop() {
            read += Self::degree(sides, u);
            if read > budget {
                return false;
            }
            Self::steps_back(self.view, sides, u, |v, w| {
                if v == spur {
                    joined |= w < f64::INFINITY && !banned.contains(&u);
                } else if seen[v as usize] != round && !closed[v as usize] {
                    seen[v as usize] = round;
                    stack.push(v);
                }
            });
            if joined {
                return false;
            }
        }
        true
    }

    /// At most the cost from `v` to the target, but for rounding.
    #[inline]
    fn least(&self, v: u32) -> f64 {
        match self.settled[v as usize] {
            0 => self.radius,
            bits => f64::from_bits(!bits),
        }
    }
}

/// How far a search goes: to paths of cost `bound`.
#[derive(Clone, Copy)]
struct Reach<'a> {
    bound: f64,
    /// `bound`, and room for the rounding of [`Self::to`]'s sums, which run
    /// from the other end: a sum of `n` weights is off by at most `n` times
    /// the unit roundoff of itself.
    loose: f64,
    to: Option<&'a ToTarget<'a>>,
}

impl<'a> Reach<'a> {
    fn new(view: &View, bound: f64, to: Option<&'a ToTarget<'a>>) -> Reach<'a> {
        let room = 4.0 * (view.topo.n_nodes() as f64 + 2.0) * f64::EPSILON;
        Reach {
            bound,
            loose: bound * (1.0 + room),
            to,
        }
    }

    /// Whether no path that comes to `v` at cost `d` is within the bound.
    #[inline]
    fn past(&self, v: u32, d: f64) -> bool {
        d > self.bound
            || self.to.is_some_and(|to| {
                let rest = to.least(v);
                rest == f64::INFINITY || d + rest > self.loose
            })
    }
}

/// The scratch of the searches, one entry per node, cleared after each by
/// the nodes it touched. Zero is the clean state, so the pages no search
/// reaches are never written.
struct Search {
    /// Each node's predecessor plus one, 0 while not reached. A node left
    /// out, and the node a search starts at, is its own.
    parent: Vec<u32>,
    dist: Vec<f64>,
    hops: Vec<u32>,
    settled: Vec<bool>,
    touched: Vec<u32>,
    /// The edges read by every search so far.
    edges: u64,
}

impl Search {
    fn new(n: usize) -> Search {
        Search {
            parent: vec![0; n],
            dist: vec![0.0; n],
            hops: vec![0; n],
            settled: vec![false; n],
            touched: Vec::new(),
            edges: 0,
        }
    }

    fn clear(&mut self) {
        for v in self.touched.drain(..) {
            self.parent[v as usize] = 0;
            self.settled[v as usize] = false;
        }
    }

    /// Leave `v` out: it reads as settled already.
    fn close(&mut self, v: u32) {
        self.parent[v as usize] = v + 1;
        self.settled[v as usize] = true;
        self.touched.push(v);
    }

    /// The best path of one class: those that start with `prefix` (at the
    /// costs `cost`), and then go to a node not in `banned`. Appended to the
    /// prefix; `None` if there is none, or none of cost at most `bound`.
    /// `to` leaves out nodes and changes no result.
    #[allow(clippy::too_many_arguments)]
    fn best(
        &mut self,
        view: &View,
        prefix: &[u32],
        cost: &[f64],
        banned: &[u32],
        target: u32,
        mut bound: f64,
        mut to: Option<&mut ToTarget>,
    ) -> Option<SimplePath> {
        let (&spur, before) = prefix.split_last().expect("a prefix has the source");
        let start = *cost.last().expect("a cost per node");
        before.iter().for_each(|&v| self.close(v));
        let mut found = None;
        if let Some(to) = &mut to {
            to.grow(self.edges, spur);
            // Where the search back has come to the spur, it has settled
            // every node of a best path from there, and A* heads for the
            // target.
            if to.has(spur) {
                let cost = self.a_star(view, spur, start, banned, target, bound, to);
                self.clear();
                before.iter().for_each(|&v| self.close(v));
                let Some(cost) = cost else {
                    self.clear();
                    return None;
                };
                bound = bound.min(cost);
                if view.weights.is_none() {
                    found = self.first_of(view, spur, start, banned, target, cost, to);
                    if found.is_none() {
                        self.clear();
                        before.iter().for_each(|&v| self.close(v));
                    }
                }
            } else if to.cut_off(spur, &self.settled, banned, CUT_OFF_EDGES) {
                self.clear();
                return None;
            }
        }
        let reach = Reach::new(view, bound, to.as_deref());
        let found = found.unwrap_or_else(|| match view.weights {
            None => self.breadth_first(view, spur, start, banned, target, reach),
            Some(_) => self.dijkstra(view, spur, start, banned, target, reach),
        });
        let path = found.then(|| {
            let (mut node, mut costs) = (Vec::new(), Vec::new());
            let mut v = target;
            while v != spur {
                node.push(v);
                costs.push(self.dist[v as usize]);
                v = self.parent[v as usize] - 1;
            }
            let joined = |head: &[u32]| head.iter().chain(node.iter().rev()).copied().collect();
            SimplePath {
                node: joined(prefix),
                cost: cost.iter().chain(costs.iter().rev()).copied().collect(),
            }
        });
        self.clear();
        path
    }

    /// What some path of the class costs, close to the least if not the least;
    /// `None` only if no path of it costs at most `bound`.
    ///
    /// A node is taken again whenever a cheaper way to it is found, so
    /// rounding in the order of the heap loses no path. Of nodes as
    /// promising as each other the farthest along goes first.
    #[allow(clippy::too_many_arguments)]
    fn a_star(
        &mut self,
        view: &View,
        spur: u32,
        start: f64,
        banned: &[u32],
        target: u32,
        bound: f64,
        to: &mut ToTarget,
    ) -> Option<f64> {
        let before = self.edges;
        let mut patience = CUT_OFF_EDGES;
        self.parent[spur as usize] = spur + 1;
        self.dist[spur as usize] = start;
        self.touched.push(spur);
        let mut bound = bound;
        let past = |to: &ToTarget, bound: f64, v: u32, d: f64| {
            Reach::new(view, bound, Some(to)).past(v, d)
        };
        let mut found = None;
        let mut heap = BinaryHeap::new();
        heap.push((
            Reverse(TotalF64(start + to.least(spur))),
            TotalF64(start),
            spur,
        ));
        while let Some((_, TotalF64(du), u)) = heap.pop() {
            if u == target {
                break;
            }
            // A stale entry, or no longer within reach.
            if du > self.dist[u as usize] || past(to, bound, u, du) {
                continue;
            }
            // Longer than a way through should take: is there one?
            if found.is_none() && self.edges - before >= patience {
                if to.cut_off(spur, &self.settled, banned, patience) {
                    return None;
                }
                patience *= 2;
            }
            self.edges += edges_of(view.topo, view.dir, u);
            view.steps(u, |v, w| {
                let (i, nd) = (v as usize, du + w);
                if self.settled[i]
                    || (self.parent[i] != 0 && nd >= self.dist[i])
                    || nd == f64::INFINITY
                    || past(to, bound, v, nd)
                    || (u == spur && banned.contains(&v))
                {
                    return;
                }
                if self.parent[i] == 0 {
                    self.parent[i] = u + 1;
                    self.touched.push(v);
                }
                self.dist[i] = nd;
                if v == target {
                    found = Some(nd);
                    bound = nd;
                }
                heap.push((Reverse(TotalF64(nd + to.least(v))), TotalF64(nd), v));
            });
        }
        found
    }

    /// Without weights, the path the rule chooses, given that the best of the
    /// class cost `cost`: the first in node order that keeps to it. Depth
    /// first, a node's steps in node order, and only to nodes from which the
    /// target may still be near enough; the first way through is it. `None`
    /// if that takes too long: a node may be tried again from nearer the
    /// source, so the time has no bound as [`Self::breadth_first`]'s has.
    #[allow(clippy::too_many_arguments)]
    fn first_of(
        &mut self,
        view: &View,
        spur: u32,
        start: f64,
        banned: &[u32],
        target: u32,
        cost: f64,
        to: &ToTarget,
    ) -> Option<bool> {
        let topo = view.topo;
        let limit = self.edges + topo.n_edges() as u64;
        self.close(spur);
        self.dist[spur as usize] = start;
        // The steps still to try from each node of the path, the first last.
        let mut open: Vec<(u32, Vec<u32>)> = Vec::new();
        let mut at = Some(spur);
        loop {
            if let Some(u) = at.take() {
                if self.edges > limit {
                    return None;
                }
                self.edges += edges_of(topo, view.dir, u);
                let level = self.dist[u as usize] + 1.0;
                let mut steps = Vec::new();
                view.steps(u, |v, _| {
                    let i = v as usize;
                    if !self.settled[i]
                        && level + to.least(v) <= cost
                        && (self.parent[i] == 0 || level < self.dist[i])
                        && !(u == spur && banned.contains(&v))
                    {
                        steps.push(v);
                    }
                });
                steps.sort_unstable_by_key(|&v| Reverse(topo.original_id(v)));
                open.push((u, steps));
            }
            let (u, steps) = open.last_mut()?;
            let Some(v) = steps.pop() else {
                open.pop();
                continue;
            };
            let (i, level) = (v as usize, self.dist[*u as usize] + 1.0);
            // Tried since from as near or nearer, to no end.
            if self.parent[i] != 0 && level >= self.dist[i] {
                continue;
            }
            if self.parent[i] == 0 {
                self.touched.push(v);
            }
            self.parent[i] = *u + 1;
            self.dist[i] = level;
            if v == target {
                return Some(true);
            }
            at = Some(v);
        }
    }

    /// The unweighted search. A node's new neighbours join the next level in
    /// node order, so each level is in the order of its nodes' paths, and
    /// the first node to reach another is the one the rule chooses.
    fn breadth_first(
        &mut self,
        view: &View,
        spur: u32,
        start: f64,
        banned: &[u32],
        target: u32,
        reach: Reach,
    ) -> bool {
        self.close(spur);
        let mut frontier = vec![spur];
        let mut next = Vec::new();
        let mut level = start;
        while !frontier.is_empty() && level < reach.bound {
            level += 1.0;
            next.clear();
            for &u in &frontier {
                let first = next.len();
                self.edges += edges_of(view.topo, view.dir, u);
                view.steps(u, |v, _| {
                    if self.parent[v as usize] == 0
                        && !reach.past(v, level)
                        && !(u == spur && banned.contains(&v))
                    {
                        self.parent[v as usize] = u + 1;
                        self.dist[v as usize] = level;
                        self.touched.push(v);
                        next.push(v);
                    }
                });
                if self.parent[target as usize] != 0 {
                    return true;
                }
                next[first..].sort_unstable_by_key(|&v| view.topo.original_id(v));
            }
            std::mem::swap(&mut frontier, &mut next);
        }
        false
    }

    /// The weighted search: Dijkstra on (distance, edges), as
    /// [`super::distances`]' and for its reasons. Of two predecessors that
    /// give a node the same key, both settled, the one whose own path comes
    /// first.
    fn dijkstra(
        &mut self,
        view: &View,
        spur: u32,
        start: f64,
        banned: &[u32],
        target: u32,
        reach: Reach,
    ) -> bool {
        let topo = view.topo;
        self.parent[spur as usize] = spur + 1;
        self.dist[spur as usize] = start;
        self.hops[spur as usize] = 0;
        self.touched.push(spur);
        let mut heap = BinaryHeap::new();
        heap.push(Reverse((TotalF64(start), 0u32, topo.original_id(spur))));
        while let Some(Reverse((TotalF64(du), hu, o))) = heap.pop() {
            let u = topo.node_of_original(o);
            if self.settled[u as usize] {
                continue; // stale heap entry
            }
            if u == target {
                return true;
            }
            self.settled[u as usize] = true;
            self.edges += edges_of(topo, view.dir, u);
            view.steps(u, |v, w| {
                let i = v as usize;
                if self.settled[i] {
                    return;
                }
                let (nd, nh) = (du + w, hu + 1);
                // An infinite cost is no path, as for `shortest_path`.
                if nd == f64::INFINITY || reach.past(v, nd) || (u == spur && banned.contains(&v)) {
                    return;
                }
                if self.parent[i] == 0 {
                    self.touched.push(v);
                } else {
                    let known = (self.dist[i], self.hops[i]);
                    let better = nd < known.0 || (nd == known.0 && nh < known.1);
                    if !better {
                        let p = self.parent[i] - 1;
                        if (nd, nh) == known && self.comes_first(topo, u, p) {
                            // The same key, so the heap entry stands.
                            self.parent[i] = u + 1;
                        }
                        return;
                    }
                }
                self.dist[i] = nd;
                self.hops[i] = nh;
                self.parent[i] = u + 1;
                heap.push(Reverse((TotalF64(nd), nh, topo.original_id(v))));
            });
        }
        false
    }

    /// Whether the path found to `a` comes before the one to `b` in node
    /// order; both are settled, at the same number of edges. They are
    /// compared where they first part, the last place they differ walking
    /// back.
    fn comes_first(&self, topo: &Topology, mut a: u32, mut b: u32) -> bool {
        let mut first = false;
        while a != b {
            first = topo.original_id(a) < topo.original_id(b);
            a = self.parent[a as usize] - 1;
            b = self.parent[b as usize] - 1;
        }
        first
    }
}

/// A path's place in the module's order.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Rank {
    cost: TotalF64,
    edges: usize,
    nodes: Vec<u32>,
}

impl Rank {
    fn of(view: &View, path: &SimplePath) -> Rank {
        Rank {
            cost: TotalF64(*path.cost.last().expect("a path has a cost")),
            edges: path.node.len(),
            nodes: view.order(&path.node),
        }
    }
}

/// The best path of a class: the paths that agree with it up to position
/// `leaves`, and from there go to a node not in `banned`.
struct Candidate {
    path: SimplePath,
    leaves: usize,
    banned: Vec<u32>,
}

/// The `k` least-cost simple paths from `source` to `target` along `dir`,
/// over the edges `mask` keeps, in the module's order; fewer if there are
/// fewer. None from a node to itself, or from or to an index out of range.
///
/// `weights` is one non-negative weight per edge row (the caller validates
/// them), or `None` for the number of edges.
pub fn k_shortest_paths(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    weights: Option<&[f64]>,
    source: u32,
    target: u32,
    k: usize,
    dir: Direction,
) -> Vec<SimplePath> {
    k_paths(
        &View::new(topo, mask, weights, dir),
        source,
        target,
        k,
        true,
    )
}

/// [`k_shortest_paths`], its searches goal-directed if `guided`: the same
/// paths either way.
fn k_paths(view: &View, source: u32, target: u32, k: usize, guided: bool) -> Vec<SimplePath> {
    let topo = view.topo;
    let mut found: Vec<SimplePath> = Vec::new();
    if k == 0 || !view.joins(source, target) {
        return found;
    }
    let mut search = Search::new(topo.n_nodes());
    // The best path of every class not yet split, at most as many as are
    // still wanted: one that ranks after those can never be returned.
    let mut waiting: BTreeMap<Rank, Candidate> = BTreeMap::new();
    let first = search.best(view, &[source], &[0.0], &[], target, f64::INFINITY, None);
    let mut to = None;
    if let Some(path) = first {
        waiting.insert(
            Rank::of(view, &path),
            Candidate {
                path,
                leaves: 0,
                banned: Vec::new(),
            },
        );
    }
    while let Some((_, taken)) = waiting.pop_first() {
        let Candidate {
            path,
            leaves,
            mut banned,
        } = taken;
        let wanted = k - found.len() - 1;
        if wanted == 0 {
            found.push(path);
            break;
        }
        // The rest of its class, by the node at which they leave it.
        for i in leaves..path.node.len() - 1 {
            banned.push(path.node[i + 1]);
            let bound = match waiting.last_key_value() {
                Some((worst, _)) if waiting.len() >= wanted => worst.cost.0,
                _ => f64::INFINITY,
            };
            let (prefix, cost) = (&path.node[..=i], &path.cost[..=i]);
            if guided && to.is_none() && search.edges >= topo.n_edges() as u64 / GUIDED_SHARE {
                to = Some(ToTarget::new(view, target));
            }
            let next = search.best(view, prefix, cost, &banned, target, bound, to.as_mut());
            if let Some(next) = next {
                waiting.insert(
                    Rank::of(view, &next),
                    Candidate {
                        path: next,
                        leaves: i,
                        banned: std::mem::take(&mut banned),
                    },
                );
                if waiting.len() > wanted {
                    waiting.pop_last();
                }
            }
            banned.clear();
        }
        found.push(path);
    }
    found
}

/// Every path of least cost from `source` to `target` along `dir`, over the
/// edges `mask` keeps, in the module's order, up to `max_paths` of them:
/// their number can be exponential in the graph's size. Past the limit,
/// those returned are the first in node order alone. None from a node to
/// itself, or from or to an index out of range.
///
/// `weights` is as for [`k_shortest_paths`]. One search finds the distances
/// and one pass back over the nodes it settled finds those on a shortest
/// path; listing then never leaves them.
pub fn all_shortest_paths(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    weights: Option<&[f64]>,
    source: u32,
    target: u32,
    max_paths: usize,
    dir: Direction,
) -> ShortestPaths {
    let view = View::new(topo, mask, weights, dir);
    let none = ShortestPaths {
        total: Some(0),
        ..ShortestPaths::default()
    };
    if !view.joins(source, target) {
        return none;
    }
    let n = topo.n_nodes();
    let Some((dist, settled)) = settle(&view, source, target) else {
        return none;
    };
    let tight = |u: u32, v: u32, w: f64| {
        let (from, to) = (dist[u as usize], dist[v as usize]);
        u != v && to < f64::INFINITY && from + w == to
    };

    // The nodes on a shortest path, numbered from 1 (0: not on one), and
    // the steps from each that stay on one. A step goes to a node settled
    // later, but for one of weight 0, which may go either way: with any,
    // the pass runs until it finds no more.
    let mut place = vec![0u32; n];
    let mut on_path: Vec<u32> = vec![target];
    place[target as usize] = 1;
    let mut level = false;
    loop {
        let before = on_path.len();
        for &u in settled.iter().rev() {
            if place[u as usize] != 0 {
                continue;
            }
            let mut reaches = false;
            view.steps(u, |v, w| {
                if tight(u, v, w) {
                    reaches |= place[v as usize] != 0;
                    level |= dist[u as usize] == dist[v as usize];
                }
            });
            if reaches {
                on_path.push(u);
                place[u as usize] = on_path.len() as u32;
            }
        }
        if !level || on_path.len() == before {
            break;
        }
    }
    let steps: Vec<Vec<u32>> = on_path
        .iter()
        .map(|&u| {
            let mut to = Vec::new();
            if u != target {
                view.steps(u, |v, w| {
                    if place[v as usize] != 0 && tight(u, v, w) {
                        to.push(v);
                    }
                });
                to.sort_unstable_by_key(|&v| topo.original_id(v));
                to.dedup();
            }
            to
        })
        .collect();
    let at = |v: u32| place[v as usize] as usize - 1;
    // Whether a step of no cost is on one of them: then the steps can go in
    // a circle, and a walk along them can close itself in.
    let level = on_path.iter().zip(&steps).any(|(&u, to)| {
        to.iter()
            .any(|&v| dist[u as usize].total_cmp(&dist[v as usize]).is_eq())
    });

    // `on_path` has every node after the ones it steps to.
    let total = (!level)
        .then(|| {
            let mut count = vec![Some(1u64); on_path.len()];
            for (i, to) in steps.iter().enumerate().skip(1) {
                count[i] = to
                    .iter()
                    .try_fold(0u64, |sum, &v| sum.checked_add(count[at(v)]?));
            }
            count[at(source)]
        })
        .flatten();

    let mut walk = Walk {
        steps: &steps,
        place: &place,
        target,
        on: vec![false; on_path.len()],
        seen: vec![0; on_path.len()],
        round: 0,
    };
    let mut paths = Vec::new();
    let mut truncated = false;
    // Depth first: the path so far, and each node's next step to try.
    let mut path = vec![source];
    let mut tried = vec![0usize];
    walk.on[at(source)] = true;
    while let Some(&u) = path.last() {
        let next = tried.last_mut().expect("a place per node of the path");
        let step = steps[at(u)].get(*next).copied();
        *next += 1;
        match step {
            Some(v) if v == target => {
                if paths.len() == max_paths {
                    truncated = true;
                    break;
                }
                let node: Vec<u32> = path.iter().copied().chain([v]).collect();
                let cost = node.iter().map(|&v| dist[v as usize]).collect();
                paths.push(SimplePath { node, cost });
            }
            Some(v) => {
                if !level || (!walk.on[at(v)] && walk.reaches(v)) {
                    walk.on[at(v)] = true;
                    path.push(v);
                    tried.push(0);
                }
            }
            None => {
                walk.on[at(u)] = false;
                path.pop();
                tried.pop();
            }
        }
    }
    // One cost, so fewest edges first; the sort keeps node order.
    paths.sort_by_key(|p| p.node.len());
    ShortestPaths {
        total: match truncated {
            false => Some(paths.len() as u64),
            true => total,
        },
        paths,
        truncated,
    }
}

/// The distance from `source` of every node no farther than `target`
/// (infinite where not known), and the nodes settled, nearest first;
/// `None` if `target` is not reached.
fn settle(view: &View, source: u32, target: u32) -> Option<(Vec<f64>, Vec<u32>)> {
    let topo = view.topo;
    let mut dist = vec![f64::INFINITY; topo.n_nodes()];
    dist[source as usize] = 0.0;
    if view.weights.is_none() {
        // A level at a time, the target's level left whole or not: its
        // nodes are on no path to it.
        let mut settled = vec![source];
        let mut i = 0;
        while i < settled.len() && dist[target as usize] == f64::INFINITY {
            let u = settled[i];
            let level = dist[u as usize] + 1.0;
            view.steps(u, |v, _| {
                if dist[v as usize] == f64::INFINITY {
                    dist[v as usize] = level;
                    settled.push(v);
                }
            });
            i += 1;
        }
        let end = dist[target as usize];
        // Every node a step nearer is found: the level is complete before
        // any node of it is expanded.
        settled.retain(|&v| dist[v as usize] < end);
        return (end < f64::INFINITY).then_some((dist, settled));
    }
    let mut done = vec![false; topo.n_nodes()];
    let mut settled = Vec::new();
    let mut heap = BinaryHeap::new();
    heap.push(Reverse((TotalF64(0.0), topo.original_id(source))));
    while let Some(Reverse((TotalF64(du), o))) = heap.pop() {
        // Nodes as far as the target too: steps of weight 0 may lead from
        // them to it.
        if du > dist[target as usize] {
            break;
        }
        let u = topo.node_of_original(o);
        if done[u as usize] {
            continue; // stale heap entry
        }
        done[u as usize] = true;
        settled.push(u);
        view.steps(u, |v, w| {
            let nd = du + w;
            if nd < dist[v as usize] {
                dist[v as usize] = nd;
                heap.push(Reverse((TotalF64(nd), topo.original_id(v))));
            }
        });
    }
    (dist[target as usize] < f64::INFINITY).then_some((dist, settled))
}

/// The walk along the shortest paths' steps: the nodes on the path so far,
/// and the check that a step does not close it in, needed only with steps
/// of weight 0. With it every step taken leads to a path, so the time per
/// path is bounded.
struct Walk<'a> {
    steps: &'a [Vec<u32>],
    place: &'a [u32],
    target: u32,
    on: Vec<bool>,
    seen: Vec<u64>,
    round: u64,
}

impl Walk<'_> {
    /// Whether `v` reaches the target without a node of the path so far.
    fn reaches(&mut self, v: u32) -> bool {
        self.round += 1;
        let at = |v: u32| self.place[v as usize] as usize - 1;
        let mut stack = vec![v];
        self.seen[at(v)] = self.round;
        while let Some(u) = stack.pop() {
            for &v in &self.steps[at(u)] {
                if v == self.target {
                    return true;
                }
                if !self.on[at(v)] && self.seen[at(v)] != self.round {
                    self.seen[at(v)] = self.round;
                    stack.push(v);
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NodeOrder;

    type Rows = Vec<(f64, Vec<u32>)>;

    fn rows(paths: &[SimplePath]) -> Rows {
        paths
            .iter()
            .map(|p| (*p.cost.last().unwrap(), p.node.clone()))
            .collect()
    }

    /// Every simple path, by trying them all, in the module's order.
    fn brute(view: &View, source: u32, target: u32) -> Rows {
        fn go(view: &View, target: u32, node: &mut Vec<u32>, cost: f64, out: &mut Rows) {
            let u = *node.last().unwrap();
            if u == target {
                out.push((cost, node.clone()));
                return;
            }
            let mut best = std::collections::BTreeMap::new();
            view.steps(u, |v, w| {
                let known = best.entry(v).or_insert(w);
                *known = known.min(w);
            });
            for (v, w) in best {
                if !node.contains(&v) {
                    node.push(v);
                    go(view, target, node, cost + w, out);
                    node.pop();
                }
            }
        }
        let mut out = Vec::new();
        go(view, target, &mut vec![source], 0.0, &mut out);
        out.sort_by(|(a, p), (b, q)| {
            a.total_cmp(b)
                .then(p.len().cmp(&q.len()))
                .then(view.order(p).cmp(&view.order(q)))
        });
        out
    }

    /// Both functions against every simple path, on small random graphs with
    /// parallel edges, self-loops, a mask, zero and tied weights, and
    /// relabelled.
    #[test]
    fn matches_every_simple_path() {
        let mut state = 7u64;
        let mut random = |n: u64| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) % n
        };
        let mut several = 0;
        for case in 0..300 {
            let n = 4 + random(4) as u32;
            let m = 6 + random(12) as usize;
            let mut ends = || {
                (0..m)
                    .map(|_| random(u64::from(n)) as u32)
                    .collect::<Vec<_>>()
            };
            let (src, dst) = (ends(), ends());
            let weights: Vec<f64> = (0..m).map(|_| random(4) as f64 / 2.0).collect();
            let keep: Vec<bool> = (0..m).map(|_| random(8) != 0).collect();
            let order = match case % 2 {
                0 => NodeOrder::AsGiven,
                _ => NodeOrder::InDegree,
            };
            let topo = Topology::build_ordered(n as usize, src, dst, order);
            let mask = EdgeMask::from_bools(&keep);
            for dir in [Direction::Out, Direction::In, Direction::Both] {
                for w in [None, Some(weights.as_slice())] {
                    for mask in [None, Some(&mask)] {
                        let view = View::new(&topo, mask, w, dir);
                        let every = brute(&view, 0, 1);
                        for k in [1, 2, 5, 1000] {
                            let got = k_shortest_paths(&topo, mask, w, 0, 1, k, dir);
                            assert_eq!(rows(&got), every[..k.min(every.len())], "{case} {k}");
                        }
                        let least = every.first().map_or(0.0, |p| p.0);
                        let ties = every.iter().take_while(|p| p.0 == least).count();
                        let all = all_shortest_paths(&topo, mask, w, 0, 1, 1000, dir);
                        assert_eq!(rows(&all.paths), every[..ties], "{case}");
                        assert_eq!((all.truncated, all.total), (false, Some(ties as u64)));
                        if ties > 1 {
                            several += 1;
                            let one = all_shortest_paths(&topo, mask, w, 0, 1, 1, dir);
                            assert_eq!((one.paths.len(), one.truncated), (1, true));
                            assert!(one.total.is_none_or(|t| t == ties as u64));
                            assert!(one.total.is_some() || w.is_some());
                        }
                    }
                }
            }
        }
        assert!(several > 100, "{several}");
    }

    /// The goal-directed searches against the plain ones on graphs of some
    /// size, where the search back is taken in many steps: random ones, a
    /// grid of tied paths and one with a hub, with weights that do and do not
    /// add up exactly, with and without the in-adjacency at hand.
    #[test]
    fn bounds_change_no_path() {
        let mut state = 11u64;
        let mut random = |n: u32| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((state >> 33) % u64::from(n)) as u32
        };
        let n = 200u32;
        let mut less = 0;
        for case in 0..9 {
            let (src, dst): (Vec<u32>, Vec<u32>) = match case % 3 {
                0 => (0..800).map(|_| (random(n), random(n))).unzip(),
                1 => (0..n)
                    .flat_map(|v| [(v, v + 1), (v, v + 14), (v + 1, v)])
                    .filter(|&(a, b)| a < n && b < n)
                    .unzip(),
                _ => (0..800)
                    .map(|i| match i % 4 {
                        0 => (random(n), 7),
                        1 => (7, random(n)),
                        _ => (random(n), random(n)),
                    })
                    .unzip(),
            };
            let m = src.len();
            let tenths: Vec<f64> = (0..m).map(|_| f64::from(random(30)) / 10.0).collect();
            let wide: Vec<f64> = (0..m)
                .map(|_| 10f64.powi(random(12) as i32 - 6) * f64::from(1 + random(9)))
                .collect();
            // Nothing but ties, and steps that cost nothing.
            let ones = vec![1.0; m];
            let light: Vec<f64> = (0..m).map(|_| f64::from(random(3) / 2)).collect();
            let keep: Vec<bool> = (0..m).map(|_| random(8) != 0).collect();
            let mask = EdgeMask::from_bools(&keep);
            let order = match case % 2 {
                0 => NodeOrder::AsGiven,
                _ => NodeOrder::InDegree,
            };
            let cold = || Topology::build_ordered(n as usize, src.clone(), dst.clone(), order);
            let warm = cold();
            warm.incoming().edge_ids(0);
            for dir in [Direction::Out, Direction::In, Direction::Both] {
                let kinds = [&tenths, &wide, &ones, &light].map(|w| Some(&w[..]));
                for w in kinds.into_iter().chain([None]) {
                    for mask in [None, Some(&mask)] {
                        let (s, t) = (random(n), random(n));
                        let view = View::new(&warm, mask, w, dir);
                        let plain = k_paths(&view, s, t, 30, false);
                        assert_eq!(k_paths(&view, s, t, 30, true), plain, "{case} {dir:?}");
                        assert_eq!(k_shortest_paths(&cold(), mask, w, s, t, 30, dir), plain);
                        less += usize::from(plain.len() == 30);
                    }
                }
            }
        }
        assert!(less > 130, "{less}");
    }

    #[test]
    fn counts_more_paths_than_it_lists() {
        // 70 diamonds in a row: 2^70 paths, and 2^20 over the last 20.
        let (mut src, mut dst) = (Vec::new(), Vec::new());
        for i in 0..70u32 {
            let a = 3 * i;
            src.extend([a, a, a + 1, a + 2]);
            dst.extend([a + 1, a + 2, a + 3, a + 3]);
        }
        let topo = Topology::build(211, src, dst);
        let from = |s| all_shortest_paths(&topo, None, None, s, 210, 3, Direction::Out);
        let some = from(150);
        assert_eq!((some.paths.len(), some.total), (3, Some(1 << 20)));
        assert_eq!((from(0).truncated, from(0).total), (true, None));
        let k = k_shortest_paths(&topo, None, None, 150, 210, 3, Direction::Out);
        assert_eq!(k, some.paths);
    }

    #[test]
    fn no_path_no_rows() {
        let topo = Topology::build(4, vec![0, 1], vec![1, 2]);
        for (s, t) in [(0, 3), (2, 0), (1, 1), (0, 9), (9, 0)] {
            assert!(k_shortest_paths(&topo, None, None, s, t, 3, Direction::Out).is_empty());
            let all = all_shortest_paths(&topo, None, None, s, t, 3, Direction::Out);
            assert_eq!((all.paths.len(), all.total), (0, Some(0)));
        }
        // A step of infinite weight is none.
        let w = [1.0, f64::INFINITY];
        assert!(k_shortest_paths(&topo, None, Some(&w), 0, 2, 3, Direction::Out).is_empty());
        let all = all_shortest_paths(&topo, None, Some(&w), 0, 2, 3, Direction::Out);
        assert_eq!((all.paths.len(), all.total), (0, Some(0)));
    }
}
