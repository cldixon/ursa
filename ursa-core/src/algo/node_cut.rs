//! The minimum node cut between two sets of nodes: the fewest other nodes
//! whose removal leaves no path from any source to any target.
//!
//! By Menger's theorem their number is that of the paths from the sources to
//! the targets that share no node in between, a maximum flow in which each
//! node carries at most 1 (Even and Tarjan's reduction, which NetworkX's
//! `minimum_node_cut` and igraph's `vertex_connectivity` run). Each node is
//! split in two, an arc of capacity 1 from the half its edges enter to the
//! half they leave, and every edge is an arc of unlimited capacity, so a
//! minimum cut is made of split nodes only.
//!
//! That network is never built. As a node carries at most 1, the whole flow is
//! the node each one gets it from and the node it passes it to, and the
//! residual arcs follow from those and the graph's own adjacency (see
//! [`Flow`]). The flow is Dinic's algorithm, `O(sqrt(n))` phases of `O(m)`,
//! each phase's shortest paths searched from both ends, the side with fewer
//! edges to read first: a phase reads the part of the graph near the sources
//! and the targets, seldom all of it. The adjacency has to be read both ways,
//! so a transpose not built yet is, for the call.
//!
//! The cut is read off the residual graph as `min_cut`'s is: of the minimum
//! cuts, the one nearest the targets. It does not depend on which maximum flow
//! was found, so neither on the numbering of the nodes nor on threads.
//!
//! An edge from a source straight to a target leaves nothing to remove, and
//! is an error.

use std::borrow::Cow;

use super::flow::{endpoints, FlowError};
use crate::topology::{Adjacency, Direction, EdgeMask, NeighborCursor, Topology};

/// The fewest nodes, none of them among `sources` or `targets`, whose removal
/// leaves no path from a source to a target along the edges `mask` keeps, read
/// in `direction`; in node order (that of their original ids). Empty when
/// there is no path already, or no source or target. Parallel rows and
/// self-loops change nothing.
///
/// # Errors
///
/// [`FlowError::SameNode`] or [`FlowError::SharedNode`] if a node is both a
/// source and a target, [`FlowError::Adjacent`] if an edge joins a source to a
/// target.
pub fn min_node_cut(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    sources: &[u32],
    targets: &[u32],
    direction: Direction,
) -> Result<Vec<u32>, FlowError> {
    let (sources, targets) = endpoints(sources, targets)?;
    if sources.is_empty() || targets.is_empty() {
        return Ok(Vec::new());
    }
    let (out, inc) = (topo.out(), topo.incoming_for_call());
    let ways = |first, second| Ways {
        first,
        second,
        mask,
    };
    let (ahead, back) = match direction {
        Direction::Out => (ways(out, None), ways(&inc, None)),
        Direction::In => (ways(&inc, None), ways(out, None)),
        Direction::Both => {
            // A symmetric view is its own transpose.
            let symmetric = matches!(&inc, Cow::Borrowed(i) if std::ptr::eq(*i, out));
            let both = ways(out, (!symmetric).then_some(&*inc));
            (both, both)
        }
    };
    let mut flow = Flow::new(topo.n_nodes(), ahead, back, &sources, &targets)?;
    while flow.search() {
        flow.augment();
    }
    let mut cut = flow.cut();
    cut.sort_unstable_by_key(|&v| topo.original_id(v));
    Ok(cut)
}

/// The edges a path can take from a node, or those it can come by.
#[derive(Clone, Copy)]
struct Ways<'a> {
    first: &'a Adjacency,
    second: Option<&'a Adjacency>,
    mask: Option<&'a EdgeMask>,
}

impl Ways<'_> {
    /// Calls `f` with each neighbour of `v` until it returns true; whether it
    /// did.
    #[inline]
    fn any(&self, v: u32, mut f: impl FnMut(u32) -> bool) -> bool {
        let mut one = |adj: &Adjacency| match self.mask {
            None => adj.any_neighbor(v, &mut f),
            Some(m) => {
                let mut rows = adj.edge_ids(v).iter();
                adj.any_neighbor(v, |w| rows.next().is_some_and(|&e| m.keep(e)) && f(w))
            }
        };
        one(self.first) || self.second.is_some_and(one)
    }

    /// How many edges [`Self::any`] reads.
    fn degree(&self, v: u32) -> u64 {
        u64::from(self.first.degree(v)) + self.second.map_or(0, |a| u64::from(a.degree(v)))
    }

    /// The next neighbour `at` a walk that comes back to its nodes.
    #[inline]
    fn next(&self, at: &mut Walk) -> Option<u32> {
        loop {
            let adj = if at.second { self.second? } else { self.first };
            match adj.advance(&mut at.cursor) {
                Some((w, slot)) => {
                    if self.mask.is_none_or(|m| m.keep(adj.edge_ids[slot])) {
                        return Some(w);
                    }
                }
                None if at.second => return None,
                None => {
                    at.second = true;
                    at.cursor = self.second?.cursor(at.node);
                }
            }
        }
    }

    fn walk(&self, node: u32) -> Walk {
        Walk {
            node,
            second: false,
            cursor: self.first.cursor(node),
        }
    }
}

/// A place in the edges of one node.
struct Walk {
    node: u32,
    second: bool,
    cursor: NeighborCursor,
}

/// What a node's label says when it is not a distance: nothing yet (so that a
/// new array is one of zeros, whose pages are not touched until used)...
const NEW: u32 = 0;
/// ...that it is a target, or a source, which no path passes through...
const TARGET: u32 = u32::MAX;
const SOURCE: u32 = u32::MAX - 1;
/// ...or that this phase's paths are done with it.
const DONE: u32 = u32::MAX - 2;

/// The label of a state `hops` from the sources, from 1...
fn ahead_of_sources(hops: u32) -> u32 {
    hops
}

/// ...and of one `hops` before the targets, from 1.
fn before_targets(hops: u32) -> u32 {
    DONE - hops
}

/// No neighbour on the flow, and a source or a target as one.
const NONE: u32 = 0;
const END: u32 = u32::MAX;

/// A maximum flow of paths that share no node, and the search for more.
///
/// A path in the residual graph is a walk over *states*. State `2v + 1` is at
/// node `v` free to leave by any edge; state `2v`, only of a node on a path of
/// the flow, has come into it by an edge, and can go on only by taking the
/// place of the flow that comes in now. From
///
/// - `2v + 1`: to each neighbour `w` that way, as state `2w` if the flow
///   passes through it and `2w + 1` if not; and, if the flow passes through
///   `v`, to `2v`, taking the flow's unit off `v`;
/// - `2v`: to `2u + 1`, where `u` is the node `v` has the flow from.
///
/// At most one new path can pass each state, so a phase's blocking flow visits
/// each state once.
struct Flow<'a> {
    ahead: Ways<'a>,
    back: Ways<'a>,
    /// Per node `v`, the labels of `2v` and `2v + 1`, then one more than the
    /// node `v` has the flow from and the one it passes it to ([`NONE`],
    /// [`END`]).
    nodes: Vec<[u32; 4]>,
    /// The nodes with an edge from a source, and those with one to a target.
    starts: Vec<u32>,
    finishes: Vec<u32>,
    /// The states labelled in the last search from each end, in order.
    from_sources: Side,
    from_targets: Side,
    /// Whether the last hop taken was one from the sources.
    last_ahead: bool,
    /// How many paths there are.
    value: usize,
}

/// A breadth-first search from one end.
#[derive(Default)]
struct Side {
    reached: Vec<u32>,
    /// Where in `reached` the last level begins.
    level: usize,
    /// The hops to it.
    hops: u32,
    /// The edges to read to take one more.
    edges: u64,
}

/// Where a depth-first search is at one state of its path.
struct Step {
    state: u32,
    /// The label a state after this one has; `None` at the far end.
    want: Option<u32>,
    /// The state that follows this one whatever the graph's edges, unless
    /// tried already...
    fixed: Option<u32>,
    /// ...and the edges to follow, if it may take any.
    walk: Option<Walk>,
}

/// The state a path comes into node `w` by an edge as.
#[inline]
fn entered(nodes: &[[u32; 4]], w: u32) -> u32 {
    2 * w + u32::from(nodes[w as usize][2] == NONE)
}

/// What state `x` leads to (`forward`), or what leads to it: a state or none,
/// and whether every neighbour's too ([`Flow`]'s rules, read either way).
#[inline]
fn steps(nodes: &[[u32; 4]], x: u32, forward: bool) -> (Option<u32>, bool) {
    let [_, _, from, to] = nodes[(x >> 1) as usize];
    match (forward, x & 1 == 1) {
        (true, true) => ((from != NONE).then(|| x - 1), true),
        (true, false) => ((from != END).then(|| 2 * (from - 1) + 1), false),
        (false, true) if from == NONE => (None, true),
        (false, true) => ((to != END).then(|| 2 * (to - 1)), false),
        (false, false) => (Some(x + 1), true),
    }
}

impl<'a> Flow<'a> {
    /// No flow, between two sets of nodes that share none.
    fn new(
        n: usize,
        ahead: Ways<'a>,
        back: Ways<'a>,
        sources: &[u32],
        targets: &[u32],
    ) -> Result<Flow<'a>, FlowError> {
        let mut nodes = vec![[0u32; 4]; n];
        for &s in sources {
            nodes[s as usize][1] = SOURCE;
        }
        for &t in targets {
            nodes[t as usize][1] = TARGET;
        }
        // The other nodes next to `ends`, each once; `None` if a target is.
        let mut beside = |ends: &[u32], ways: Ways, stop: u32| {
            let mut found = Vec::new();
            let stopped = ends.iter().any(|&v| {
                ways.any(v, |w| {
                    let label = &mut nodes[w as usize][1];
                    if *label == NEW {
                        *label = DONE;
                        found.push(w);
                    }
                    *label == stop
                })
            });
            for &v in &found {
                nodes[v as usize][1] = NEW;
            }
            (!stopped).then_some(found)
        };
        let Some(starts) = beside(sources, ahead, TARGET) else {
            return Err(first_joined(ahead, sources, targets));
        };
        let finishes = beside(targets, back, SOURCE).expect("no source is joined to a target");
        Ok(Flow {
            ahead,
            back,
            nodes,
            starts,
            finishes,
            from_sources: Side::default(),
            from_targets: Side::default(),
            last_ahead: true,
            value: 0,
        })
    }

    fn label(&mut self, x: u32) -> &mut u32 {
        &mut self.nodes[(x >> 1) as usize][(x & 1) as usize]
    }

    /// Labels the states by their distance from each end, as far as it takes
    /// to join the two; whether they are joined.
    ///
    /// They are by an edge from the last whole level of the one to the last of
    /// the other, so a shortest path takes the labels of the one up to its
    /// `hops`, then the other's from its `hops` down. (With no `hops` from the
    /// sources, by an edge from a source.)
    fn search(&mut self) -> bool {
        for x in std::mem::take(&mut self.from_sources.reached)
            .into_iter()
            .chain(std::mem::take(&mut self.from_targets.reached))
        {
            *self.label(x) = NEW;
        }
        self.from_sources = Side::default();
        self.from_targets = Side::default();
        self.last_ahead = true;
        for i in 0..self.finishes.len() {
            let x = 2 * self.finishes[i] + 1;
            self.reach(x, false);
        }
        self.from_targets.hops = 1;
        let mut joined = false;
        for i in 0..self.starts.len() {
            let x = entered(&self.nodes, self.starts[i]);
            joined |= *self.label(x) == before_targets(1);
            self.reach(x, true);
        }
        if joined {
            return true;
        }
        self.from_sources.hops = 1;
        loop {
            let (a, b) = (&self.from_sources, &self.from_targets);
            if a.level == a.reached.len() || b.level == b.reached.len() {
                return false;
            }
            self.last_ahead = a.edges <= b.edges;
            if self.widen(self.last_ahead) {
                return true;
            }
        }
    }

    /// Labels state `x`, if it is new, as one hop past the last level of the
    /// search from the sources (`forward`) or from the targets.
    #[inline]
    fn reach(&mut self, x: u32, forward: bool) {
        let [low, high, from, _] = &mut self.nodes[(x >> 1) as usize];
        let label = if x & 1 == 1 { high } else { low };
        if *label != NEW {
            return;
        }
        let (side, ways) = if forward {
            *label = ahead_of_sources(self.from_sources.hops + 1);
            (&mut self.from_sources, &self.ahead)
        } else {
            *label = before_targets(self.from_targets.hops + 1);
            (&mut self.from_targets, &self.back)
        };
        side.reached.push(x);
        // As `steps` says.
        let any = (x & 1 == 1) == forward || (!forward && *from == NONE);
        side.edges += if any { ways.degree(x >> 1) } else { 1 };
    }

    fn side(&mut self, forward: bool) -> &mut Side {
        if forward {
            &mut self.from_sources
        } else {
            &mut self.from_targets
        }
    }

    /// Whether the search from the other end than `forward`'s has labelled `x`.
    #[inline]
    fn met(&mut self, x: u32, forward: bool) -> bool {
        let label = *self.label(x);
        if forward {
            (before_targets(self.from_targets.hops + 1)..DONE).contains(&label)
        } else {
            (1..=ahead_of_sources(self.from_sources.hops + 1)).contains(&label)
        }
    }

    /// Takes the search from one end a hop further; true, and its last level
    /// is left what it was, if that joins the two.
    fn widen(&mut self, forward: bool) -> bool {
        let ways = if forward { self.ahead } else { self.back };
        let side = self.side(forward);
        let level = side.level..side.reached.len();
        let edges = std::mem::take(&mut side.edges);
        for i in level.clone() {
            let x = self.side(forward).reached[i];
            let (fixed, any) = steps(&self.nodes, x, forward);
            let mut step = |y: u32| {
                self.reach(y, forward);
                self.met(y, forward)
            };
            let mut joined = fixed.is_some_and(&mut step);
            joined = joined
                || any
                    && ways.any(x >> 1, |w| {
                        let y = if forward {
                            entered(&self.nodes, w)
                        } else {
                            2 * w + 1
                        };
                        self.reach(y, forward);
                        self.met(y, forward)
                    });
            if joined {
                self.side(forward).edges += edges;
                return true;
            }
        }
        let side = self.side(forward);
        side.level = level.end;
        side.hops += 1;
        false
    }

    /// Adds to the flow as many of the shortest paths [`Self::search`] found
    /// as do not share a state, until no more fit, from the end whose edges it
    /// read last.
    fn augment(&mut self) {
        let forward = self.last_ahead;
        let ways = if forward { self.ahead } else { self.back };
        let last_ahead = ahead_of_sources(self.from_sources.hops);
        let first_back = before_targets(self.from_targets.hops);
        // The label after `label` on a path, that way.
        let after = |label: u32| match forward {
            true if label == before_targets(1) => None,
            true if label == last_ahead => Some(first_back),
            true => Some(label + 1),
            false if label == ahead_of_sources(1) => None,
            false if label == first_back => Some(last_ahead),
            false => Some(label - 1),
        };
        let (roots, first) = match forward {
            true if last_ahead == NEW => (&self.starts, first_back),
            true => (&self.starts, ahead_of_sources(1)),
            false => (&self.finishes, before_targets(1)),
        };
        let nodes = &mut self.nodes;
        // Takes state `x` for the path if it has label `want`.
        let take = |nodes: &mut [[u32; 4]], x: u32, want: u32| {
            let label = &mut nodes[(x >> 1) as usize][(x & 1) as usize];
            if *label != want {
                return None;
            }
            *label = DONE;
            let (fixed, any) = steps(nodes, x, forward);
            Some(Step {
                state: x,
                want: after(want),
                fixed,
                walk: any.then(|| ways.walk(x >> 1)),
            })
        };
        let mut path: Vec<Step> = Vec::new();
        for &v in roots {
            let x = if forward {
                entered(nodes, v)
            } else {
                2 * v + 1
            };
            path.extend(take(nodes, x, first));
            while let Some(top) = path.last_mut() {
                let Some(want) = top.want else {
                    send(nodes, &path, forward);
                    self.value += 1;
                    path.clear();
                    break;
                };
                let mut next = top.fixed.take().and_then(|y| take(nodes, y, want));
                if let Some(walk) = &mut top.walk {
                    while next.is_none() {
                        let Some(w) = ways.next(walk) else { break };
                        let y = if forward {
                            entered(nodes, w)
                        } else {
                            2 * w + 1
                        };
                        next = take(nodes, y, want);
                    }
                }
                match next {
                    Some(step) => path.push(step),
                    None => {
                        path.pop();
                    }
                }
            }
        }
    }

    /// The minimum cut nearest the targets, once [`Self::search`] has found no
    /// path.
    ///
    /// It has one node on each path of the flow: the first that leads to the
    /// targets still, on being left. (Every one after it does, as each can take
    /// the place of the flow into the next.)
    fn cut(&mut self) -> Vec<u32> {
        let mut cut = Vec::with_capacity(self.value);
        let mut spent = [0, 0];
        for i in 0..self.starts.len() {
            let mut v = self.starts[i];
            if self.nodes[v as usize][2] != END {
                continue;
            }
            while !self.leads_to_targets(2 * v + 1, &mut spent) {
                v = self.nodes[v as usize][3] - 1;
            }
            cut.push(v);
        }
        cut
    }

    /// Whether a target can be reached from state `x`, once the flow is the
    /// largest.
    ///
    /// What the last search reached from the targets does, and what it reached
    /// from the sources does not. Another state is searched from, and the
    /// search from the targets taken on in turn, so that neither reads (`spent`)
    /// much more than the other: the cut is often found without reading the
    /// large part of the graph on one side of it. The states that turn out not
    /// to lead there keep their labels, as if reached from the sources.
    fn leads_to_targets(&mut self, x: u32, spent: &mut [u64; 2]) -> bool {
        if self.met(x, true) {
            return true;
        }
        if *self.label(x) != NEW {
            return false;
        }
        let (first, hops) = (self.from_sources.reached.len(), self.from_sources.hops);
        self.from_sources.level = first;
        self.from_sources.edges = 0;
        self.reach(x, true);
        loop {
            let (a, b) = (&self.from_sources, &self.from_targets);
            if b.level == b.reached.len() {
                // Everything that leads there is labelled.
                return false;
            }
            if a.level == a.reached.len() {
                return false;
            }
            let forward = spent[0] + a.edges <= spent[1] + b.edges;
            spent[usize::from(!forward)] += if forward { a.edges } else { b.edges };
            if self.widen(forward) {
                break;
            }
        }
        // Some of these may not lead there.
        for x in self.from_sources.reached.split_off(first) {
            *self.label(x) = NEW;
        }
        self.from_sources.hops = hops;
        true
    }
}

/// Makes the flow of `path`, from a source to a target if `forward` and from a
/// target to a source if not, part of the flow. The states' changes are apart,
/// so their order does not matter.
fn send(nodes: &mut [[u32; 4]], path: &[Step], forward: bool) {
    let (first, last) = (path[0].state, path[path.len() - 1].state);
    let (first, last) = if forward {
        (first, last)
    } else {
        (last, first)
    };
    nodes[(first >> 1) as usize][2] = END;
    nodes[(last >> 1) as usize][3] = END;
    for pair in path.windows(2) {
        let (x, y) = (pair[0].state, pair[1].state);
        let (x, y) = if forward { (x, y) } else { (y, x) };
        let (v, w) = (x >> 1, y >> 1);
        if x & 1 == 0 {
            // On to the node this one had the flow from, which passes it on
            // elsewhere now.
        } else if v == w {
            nodes[v as usize][2] = NONE;
            nodes[v as usize][3] = NONE;
        } else {
            nodes[v as usize][3] = w + 1;
            nodes[w as usize][2] = v + 1;
        }
    }
}

/// The error for the first row that joins a source to a target.
fn first_joined(ahead: Ways, sources: &[u32], targets: &[u32]) -> FlowError {
    let mut first: Option<(u32, u32, u32)> = None;
    for adj in [Some(ahead.first), ahead.second].into_iter().flatten() {
        for &s in sources {
            adj.for_each_neighbor_row(s, |t, e| {
                if ahead.mask.is_none_or(|m| m.keep(e))
                    && first.is_none_or(|f| e < f.0)
                    && targets.binary_search(&t).is_ok()
                {
                    first = Some((e, s, t));
                }
            });
        }
    }
    let (_, source, target) = first.expect("a source joined to a target");
    FlowError::Adjacent { source, target }
}

#[cfg(test)]
mod tests {
    use super::super::edge_betweenness::kept_ends;
    use super::super::flow::Residual;
    use super::*;
    use crate::topology::NodeOrder;

    /// Whether some source reaches some target without the nodes in `gone`.
    fn joined(rows: &[(u32, u32)], s: &[u32], t: &[u32], d: Direction, gone: u32) -> bool {
        let mut seen: u32 = s.iter().map(|&v| 1 << v).sum();
        loop {
            let mut next = seen;
            for &(u, v) in rows {
                let mut step = |a: u32, b: u32| {
                    if next >> a & 1 == 1 && gone >> b & 1 == 0 {
                        next |= 1 << b;
                    }
                };
                if d != Direction::In {
                    step(u, v);
                }
                if d != Direction::Out {
                    step(v, u);
                }
            }
            if next == seen {
                return t.iter().any(|&v| seen >> v & 1 == 1);
            }
            seen = next;
        }
    }

    /// Against every subset of the other nodes, on small random multigraphs.
    #[test]
    fn matches_brute_force() {
        let mut x = 88172645463325252u64;
        let mut next = move |k: u32| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x % u64::from(k)) as u32
        };
        let (mut cuts, mut adjacent) = (0, 0);
        for case in 0..600 {
            let n = 4 + next(5);
            let m = next(3 * n);
            let rows: Vec<(u32, u32)> = (0..m).map(|_| (next(n), next(n))).collect();
            let (s, t) = match case % 3 {
                0 => (vec![0, 1], vec![2, 2, 3]),
                _ => (vec![0], vec![1]),
            };
            let (src, dst): (Vec<u32>, Vec<u32>) = rows.iter().copied().unzip();
            let plain = Topology::build(n as usize, src.clone(), dst.clone());
            let moved = Topology::build_ordered(n as usize, src, dst, NodeOrder::InDegree);
            for d in [Direction::Out, Direction::In, Direction::Both] {
                let got = min_node_cut(&plain, None, &s, &t, d);
                let node = |v: &[u32]| -> Vec<u32> {
                    v.iter().map(|&v| moved.node_of_original(v)).collect()
                };
                let other = min_node_cut(&moved, None, &node(&s), &node(&t), d);
                let ends: u32 = s.iter().chain(&t).fold(0, |b, &v| b | 1 << v);
                let best = (0..1u32 << n)
                    .filter(|gone| gone & ends == 0 && !joined(&rows, &s, &t, d, *gone))
                    .map(u32::count_ones)
                    .min();
                match best {
                    None => {
                        assert!(matches!(got, Err(FlowError::Adjacent { .. })), "{rows:?}");
                        assert!(matches!(other, Err(FlowError::Adjacent { .. })));
                        adjacent += 1;
                    }
                    Some(best) => {
                        let got = got.unwrap();
                        assert_eq!(got.len() as u32, best, "{rows:?} {d:?}");
                        let gone = got.iter().fold(0, |b, &v| b | 1 << v);
                        assert!(gone & ends == 0 && !joined(&rows, &s, &t, d, gone));
                        assert_eq!(node(&got), other.unwrap());
                        cuts += usize::from(best > 0);
                    }
                }
            }
        }
        assert!(cuts > 200 && adjacent > 200, "{cuts} {adjacent}");
    }

    /// The same cut from `flow.rs`'s Dinic's algorithm on the network built
    /// arc by arc.
    fn on_the_whole_network(
        topo: &Topology,
        mask: Option<&EdgeMask>,
        sources: &[u32],
        targets: &[u32],
        direction: Direction,
    ) -> Result<Vec<u32>, FlowError> {
        let (sources, targets) = endpoints(sources, targets)?;
        if sources.is_empty() || targets.is_empty() {
            return Ok(Vec::new());
        }
        #[derive(Clone, Copy, PartialEq)]
        enum Role {
            Source,
            Target,
            Between,
        }
        let n = topo.n_nodes();
        let mut role = vec![Role::Between; n];
        for &s in &sources {
            role[s as usize] = Role::Source;
        }
        for &t in &targets {
            role[t as usize] = Role::Target;
        }
        // Node `v` is entered at `v` and left at `n + v`; the sources are one
        // node and the targets another.
        let half = n as u32;
        let (s, t) = (2 * half, 2 * half + 1);
        let mut arcs = Vec::new();
        for (u, v) in kept_ends(topo, mask) {
            if u == v {
                // A self-loop, or a row left out.
                continue;
            }
            let ways: &[(u32, u32)] = match direction {
                Direction::Out => &[(u, v)],
                Direction::In => &[(v, u)],
                Direction::Both => &[(u, v), (v, u)],
            };
            for &(a, b) in ways {
                let tail = match role[a as usize] {
                    Role::Source => s,
                    // A path need not go on from a target, or come back to a
                    // source: a shorter one starts or ends there.
                    Role::Target => continue,
                    Role::Between => half + a,
                };
                let head = match role[b as usize] {
                    Role::Source => continue,
                    Role::Target if tail == s => {
                        return Err(FlowError::Adjacent {
                            source: a,
                            target: b,
                        })
                    }
                    Role::Target => t,
                    Role::Between => b,
                };
                arcs.push((tail, head, f64::INFINITY, 0.0));
            }
        }
        let between = (0..half).filter(|&v| role[v as usize] == Role::Between);
        arcs.extend(between.map(|v| (v, half + v, 1.0, 0.0)));
        let mut residual = Residual::new(2 * n + 2, &arcs, false);
        drop(arcs);
        loop {
            let mut level = residual.levels(s, |c| c > 0.0);
            if level[t as usize] < 0 {
                break;
            }
            residual.blocking_flow(s, t, &mut level);
        }
        let reaches = residual.reaching(t);
        let mut cut: Vec<u32> = (0..half)
            .filter(|&v| {
                role[v as usize] == Role::Between
                    && !reaches[v as usize]
                    && reaches[(half + v) as usize]
            })
            .collect();
        cut.sort_unstable_by_key(|&v| topo.original_id(v));
        Ok(cut)
    }

    /// Random graphs of every shape a search can meet: sparse and dense, with
    /// hubs, long, masked, compressed, a symmetric view, sets of ends.
    #[test]
    fn matches_the_whole_network() {
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = move |k: u32| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            ((x >> 16) % u64::from(k)) as u32
        };
        let (mut cuts, mut errors, mut large) = (0, 0, 0);
        for case in 0..1500 {
            let n = 10 + next(150);
            let m = n / 2 + next(n * [2, 4, 12][case % 3]);
            // Near each other in the order, or with a few hubs, or neither.
            let reach = 2 + next(6);
            let (mut src, mut dst) = (Vec::new(), Vec::new());
            for _ in 0..m {
                let a = next(n);
                let b = match case % 4 {
                    0 => (a + next(reach)) % n,
                    1 => next(n) * next(n) / n,
                    _ => next(n),
                };
                let (a, b) = if next(3) == 0 { (b, a) } else { (a, b) };
                src.push(a);
                dst.push(b);
            }
            let some = if case % 5 == 0 { 1 + next(n / 4) } else { 1 };
            let s: Vec<u32> = (0..some).map(|_| next(n)).collect();
            let mut t: Vec<u32> = (0..some).map(|_| next(n)).collect();
            t.retain(|v| !s.contains(v));
            // Without most of the rows that join the two, there is a cut.
            let joins = |a: &u32, b: &u32| s.contains(a) && t.contains(b);
            let kept: Vec<bool> = (src.iter().zip(&dst))
                .map(|(a, b)| next(10) > 0 && (!(joins(a, b) || joins(b, a)) || next(20) == 0))
                .collect();
            let mask = EdgeMask::from_bools(&kept);
            let topo = Topology::build(n as usize, src, dst);
            let topo = if case % 2 == 0 {
                topo
            } else {
                topo.compressed(None)
            };
            let kept = topo.kept_edges(&mask).topology;
            for d in [Direction::Out, Direction::In, Direction::Both] {
                let want = on_the_whole_network(&topo, Some(&mask), &s, &t, d);
                assert_eq!(min_node_cut(&topo, Some(&mask), &s, &t, d), want);
                // Its rows are in another order, so another may join the two.
                assert_eq!(min_node_cut(&kept, None, &s, &t, d).ok(), want.clone().ok());
                if d == Direction::Both {
                    assert_eq!(
                        min_node_cut(kept.symmetric(), None, &s, &t, d).ok(),
                        want.clone().ok()
                    );
                }
                match want {
                    Ok(cut) => {
                        cuts += usize::from(!cut.is_empty());
                        large += usize::from(cut.len() > 5);
                    }
                    Err(_) => errors += 1,
                }
            }
        }
        assert!(
            cuts > 2000 && errors > 100 && large > 300,
            "{cuts} {errors} {large}"
        );
    }

    /// Of the minimum cuts the nearest the target, and the errors.
    #[test]
    fn nearest_the_target() {
        let t = Topology::build(5, vec![0, 1, 2, 3, 3], vec![1, 2, 3, 4, 4]);
        let cut = |s: &[u32], d: &[u32], dir| min_node_cut(&t, None, s, d, dir);
        assert_eq!(cut(&[0], &[4], Direction::Out), Ok(vec![3]));
        assert_eq!(cut(&[4], &[0], Direction::In), Ok(vec![1]));
        assert_eq!(cut(&[4], &[0], Direction::Out), Ok(vec![]));
        assert_eq!(cut(&[], &[0], Direction::Out), Ok(vec![]));
        assert_eq!(cut(&[1], &[1], Direction::Out), Err(FlowError::SameNode));
        assert_eq!(
            cut(&[1, 2], &[2], Direction::Out),
            Err(FlowError::SharedNode)
        );
        assert_eq!(
            cut(&[2], &[3], Direction::Out),
            Err(FlowError::Adjacent {
                source: 2,
                target: 3
            })
        );
    }
}
