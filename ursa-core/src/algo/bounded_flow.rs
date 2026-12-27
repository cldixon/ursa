//! The most flow over paths of at most `k` edges, for `k` of 4 or more: the
//! fractional length-bounded maximum flow.
//!
//! The quantity is the linear program over paths: a non-negative flow on
//! every simple path of at most `k` edges from a source to a target, the
//! flows through an edge summing to at most its capacity, their total the
//! largest. For `k` up to 3 an edge has one place on such a path, which makes
//! the program an ordinary maximum flow ([`super::max_flow_between`]). From 4
//! on an edge can be the second of one path and the third of another, and
//! then the best total can be a fraction when every capacity is whole, and
//! the least set of edges that breaks every such path can weigh more than the
//! flow. Whole flows and such cuts are NP-hard (Baier et al., "Length-bounded
//! cuts and flows"); this program is not.
//!
//! In the graph copied once per step (a copy of node `v` for each number of
//! steps taken), a path of at most `k` edges is a path from the first copy of
//! a source, and an edge is one arc per step it can be taken at, all sharing
//! one capacity. A walk that repeats a node is no better than the path left
//! when its loops are cut out, so the program over walks is the same one.
//!
//! It is solved in up to three stages, each on the edges some path of at most
//! `k` edges uses, parallel rows as one edge:
//!
//! 1. The maximum flow over paths of any length on those edges, a bound from
//!    above. The short paths of the flow found for it are a flow within the
//!    limit; where that is as large, it is the answer. Between two hubs it
//!    often is.
//! 2. From that flow, augmenting paths in the copied graph (Dinic's
//!    algorithm, with the capacity shared among an edge's arcs). What they
//!    reach may not be the most: with shared capacities, no augmenting path
//!    is no proof. The edges that leave the part still reached are a cut of
//!    every path, though: a second bound, and where the flow equals the lesser
//!    of the two it is the answer.
//! 3. The linear program itself, by column generation: a revised simplex
//!    method over the paths found so far, whose dual prices (a length per
//!    edge) give the next ones, the paths of at most `k` edges shorter than 1.
//!    When there is none, prices times capacities is a bound from above that
//!    equals the flow.
//!
//! So every answer is proved, to a relative 1e-9 of floating point. A program
//! too large for [`BOUNDED_FLOW_MAX_WORK`] is an error that says what is
//! known, never a bound given as the answer.
//!
//! Serial, and deterministic: rows, paths and pivots are taken in a fixed
//! order, and the limit counts operations, not time.

use std::collections::HashSet;

use super::flow::{cancel_cycles, endpoints, EdgeFlows, FlowError, Residual};
use crate::topology::{Direction, EdgeMask, Topology};

/// How much work [`bounded_flow`] does before it gives up: roughly the
/// numbers read, a few minutes' worth.
pub const BOUNDED_FLOW_MAX_WORK: u64 = 100_000_000_000;

/// How far apart, relative to the flow, a flow and a bound on it may be and
/// still be the same number.
const SAME: f64 = 1e-9;
/// A path is worth adding when it is shorter than 1 by more than this.
const SHORTER: f64 = 1e-10;
/// Phases of augmenting paths before the linear program takes over. With
/// shared capacities the phases have no bound of their own.
const MAX_PHASES: usize = 200;
/// The most copies of nodes and arcs, one per step, that are laid out: a few
/// GB of them.
const MAX_COPIES: u64 = 100_000_000;
const NONE: u32 = u32::MAX;
/// The nodes of [`Net`] that stand for every source and every target.
const S: u32 = 0;
const T: u32 = 1;

/// The edges that a path of at most `k` edges can use, between the nodes on
/// such paths: the sources are one node ([`S`]), the targets another ([`T`]).
struct Net {
    k: usize,
    /// Fewest edges from the sources to a node, and from it to the targets.
    from_s: Vec<u32>,
    to_t: Vec<u32>,
    /// Arcs sorted by tail, then head: one per pair of nodes and way.
    tail: Vec<u32>,
    head: Vec<u32>,
    /// The edge an arc is of: for `Both`, the arcs each way are of one edge.
    edge: Vec<u32>,
    out_offsets: Vec<usize>,
    /// Arcs by head.
    in_offsets: Vec<usize>,
    in_arcs: Vec<u32>,
    /// Per edge, its capacity (that of its rows together) and its rows'
    /// range in `rows`.
    cap: Vec<f64>,
    row_offsets: Vec<usize>,
    /// Edge rows, ascending within an edge, and whether the row runs from
    /// the smaller of the edge's two nodes to the larger.
    rows: Vec<(u32, bool)>,
}

impl Net {
    fn n(&self) -> usize {
        self.from_s.len()
    }

    fn out(&self, v: u32) -> std::ops::Range<usize> {
        self.out_offsets[v as usize]..self.out_offsets[v as usize + 1]
    }

    /// The steps (edges taken before it) arc `a` can be at, first and last.
    fn steps(&self, a: usize) -> (usize, usize) {
        let first = self.from_s[self.tail[a] as usize] as usize;
        match self.tail[a] {
            S => (0, 0),
            _ => (
                first,
                self.k - 1 - self.to_t[self.head[a] as usize] as usize,
            ),
        }
    }
}

/// What stands in the way of an answer.
enum Stop {
    /// The work limit: the most flow is at least and at most this.
    Work(f64, f64),
}

/// A maximum flow over paths of at most `max_hops` edges, row by row. The
/// flows are the totals of the paths': with `Both`, a row that paths use both
/// ways is listed once for each. `max_work` as [`BOUNDED_FLOW_MAX_WORK`].
#[allow(clippy::too_many_arguments)]
pub(super) fn bounded_flow(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    capacity: Option<&[f64]>,
    sources: &[u32],
    targets: &[u32],
    direction: Direction,
    max_hops: u32,
    max_work: u64,
) -> Result<EdgeFlows, FlowError> {
    if let Some(c) = capacity {
        assert_eq!(
            c.len(),
            topo.n_edges(),
            "capacities length must equal the edge count"
        );
    }
    let (sources, targets) = endpoints(sources, targets)?;
    let cap_of = |e: u32| capacity.map_or(1.0, |c| c[e as usize]);
    let n = topo.n_nodes();
    // Each node's number in the network: the sources one, the targets
    // another.
    let mut id: Vec<u32> = (2..n as u32 + 2).collect();
    for &s in &sources {
        id[s as usize] = S;
    }
    for &t in &targets {
        id[t as usize] = T;
    }
    let mut ends = vec![(NONE, NONE); topo.n_edges()];
    let mut nan = NONE;
    let out = topo.out();
    for u in 0..n as u32 {
        out.for_each_neighbor_row(u, |v, e| {
            if mask.is_none_or(|m| m.keep(e)) {
                ends[e as usize] = (u, v);
                if cap_of(e).is_nan() {
                    nan = nan.min(e);
                }
            }
        });
    }
    if nan != NONE {
        return Err(FlowError::NotANumber { edge: nan });
    }
    // Rows from a source to a target are paths of their own.
    let mut direct: Vec<(u32, u32, u32, f64)> = Vec::new();
    let mut direct_value = 0.0;
    // (from, to, row) by the row's own direction, for rows that carry.
    let mut arcs: Vec<(u32, u32, u32)> = Vec::new();
    for (e, &(u, v)) in ends.iter().enumerate() {
        let e = e as u32;
        if u == NONE || cap_of(e) <= 0.0 {
            continue;
        }
        let (u, v) = match direction {
            Direction::In => (v, u),
            _ => (u, v),
        };
        let (a, b) = (id[u as usize], id[v as usize]);
        if a == b {
            continue;
        }
        if (a, b) == (S, T) || (direction == Direction::Both && (a, b) == (T, S)) {
            let c = cap_of(e);
            if c == f64::INFINITY {
                return Err(FlowError::Unbounded);
            }
            direct_value += c;
            direct.push(if a == S { (e, u, v, c) } else { (e, v, u, c) });
            continue;
        }
        if direction != Direction::Both && (a == T || b == S) {
            continue;
        }
        arcs.push((a, b, e));
    }
    let both = direction == Direction::Both;
    let reached_infinitely = {
        let infinite: Vec<(u32, u32, u32)> = arcs
            .iter()
            .copied()
            .filter(|a| cap_of(a.2) == f64::INFINITY)
            .collect();
        steps_from(&infinite, n + 2, S, both, false, max_hops)[T as usize] != NONE
    };
    if reached_infinitely {
        return Err(FlowError::Unbounded);
    }
    let net = network(&arcs, n + 2, both, max_hops, &cap_of);
    drop(arcs);
    let (value, per_arc) = match &net {
        None => (0.0, Vec::new()),
        Some(net) => {
            solve(net, max_work).map_err(|Stop::Work(low, high)| FlowError::TooMuchWork {
                max_hops,
                at_least: direct_value + low,
                at_most: direct_value + high,
            })?
        }
    };
    // The edges' flows on their rows, filled in row order, one way and then
    // the other.
    let mut carried = direct;
    if let Some(net) = &net {
        let mut used: Vec<(usize, f64)> = net
            .row_offsets
            .iter()
            .take(net.cap.len())
            .map(|&r| (r, 0.0))
            .collect();
        for (a, &flow) in per_arc.iter().enumerate() {
            let forward = net.tail[a] < net.head[a];
            let g = net.edge[a] as usize;
            let mut left = flow;
            while left > 0.0 && used[g].0 < net.row_offsets[g + 1] {
                let (e, along) = net.rows[used[g].0];
                let room = cap_of(e) - used[g].1;
                let take = room.min(left);
                if take > 0.0 {
                    let (u, v) = match direction {
                        Direction::In => (ends[e as usize].1, ends[e as usize].0),
                        _ => ends[e as usize],
                    };
                    let (from, to) = if along == forward { (u, v) } else { (v, u) };
                    carried.push((e, from, to, take));
                }
                if left >= room {
                    used[g] = (used[g].0 + 1, 0.0);
                } else {
                    used[g].1 += take;
                }
                left -= take;
            }
        }
    }
    carried.sort_by_key(|r| r.0);
    let mut flows = EdgeFlows {
        value: direct_value + value,
        ..EdgeFlows::default()
    };
    for (e, from, to, f) in carried {
        flows.src.push(from);
        flows.dst.push(to);
        flows.edge.push(e);
        flows.capacity.push(cap_of(e));
        flows.flow.push(f);
    }
    Ok(flows)
}

/// Fewest arcs from `start` to every node, [`NONE`] past `limit`; against
/// the arcs with `back`, either way with `both`. The sources are not entered
/// nor the targets left.
fn steps_from(
    arcs: &[(u32, u32, u32)],
    n: usize,
    start: u32,
    both: bool,
    back: bool,
    limit: u32,
) -> Vec<u32> {
    let ways = || {
        arcs.iter().flat_map(|&(a, b, _)| {
            let along = (both || !back).then_some((a, b));
            along.into_iter().chain((both || back).then_some((b, a)))
        })
    };
    let mut offsets = vec![0usize; n + 1];
    ways().for_each(|(a, _)| offsets[a as usize + 1] += 1);
    for v in 0..n {
        offsets[v + 1] += offsets[v];
    }
    let mut fill = offsets.clone();
    let mut heads = vec![0u32; offsets[n]];
    for (a, b) in ways() {
        heads[fill[a as usize]] = b;
        fill[a as usize] += 1;
    }
    let mut steps = vec![NONE; n];
    steps[start as usize] = 0;
    // The other end is as far as a walk goes.
    let stop = if start == S { T } else { S };
    let mut queue = vec![start];
    let mut next = 0;
    while next < queue.len() {
        let u = queue[next];
        next += 1;
        let step = steps[u as usize];
        if u == stop || step == limit {
            continue;
        }
        for &v in &heads[offsets[u as usize]..offsets[u as usize + 1]] {
            if steps[v as usize] == NONE {
                steps[v as usize] = step + 1;
                queue.push(v);
            }
        }
    }
    steps
}

/// The [`Net`] of `arcs`; `None` if no path of at most `k` of them joins
/// [`S`] to [`T`].
fn network(
    arcs: &[(u32, u32, u32)],
    n: usize,
    both: bool,
    k: u32,
    cap_of: &impl Fn(u32) -> f64,
) -> Option<Net> {
    let from_s = steps_from(arcs, n, S, both, false, k);
    if from_s[T as usize] == NONE {
        return None;
    }
    let to_t = steps_from(arcs, n, T, both, true, k);
    let usable = |a: u32, b: u32| {
        let (x, y) = (from_s[a as usize], to_t[b as usize]);
        a != T && b != S && x != NONE && y != NONE && x + 1 + y <= k
    };
    let mut kept: Vec<(u32, u32, u32, bool)> = arcs
        .iter()
        .filter(|&&(a, b, _)| usable(a, b) || (both && usable(b, a)))
        .map(|&(a, b, e)| match both && a > b {
            true => (b, a, e, false),
            false => (a, b, e, a < b),
        })
        .collect();
    kept.sort_unstable();
    // Renumber the nodes in order.
    let mut number = vec![NONE; n];
    for &(a, b, _, _) in &kept {
        number[a as usize] = 0;
        number[b as usize] = 0;
    }
    let mut old = Vec::new();
    for (v, slot) in number.iter_mut().enumerate() {
        if *slot == 0 {
            *slot = old.len() as u32;
            old.push(v);
        }
    }
    let mut net = Net {
        k: k as usize,
        from_s: old.iter().map(|&v| from_s[v]).collect(),
        to_t: old.iter().map(|&v| to_t[v]).collect(),
        tail: Vec::new(),
        head: Vec::new(),
        edge: Vec::new(),
        out_offsets: Vec::new(),
        in_offsets: Vec::new(),
        in_arcs: Vec::new(),
        cap: Vec::new(),
        row_offsets: vec![0],
        rows: Vec::with_capacity(kept.len()),
    };
    let mut ways: Vec<(u32, u32, u32)> = Vec::new();
    let mut i = 0;
    while i < kept.len() {
        let (a, b, _, _) = kept[i];
        let mut c = 0.0;
        while i < kept.len() && (kept[i].0, kept[i].1) == (a, b) {
            c += cap_of(kept[i].2);
            net.rows.push((kept[i].2, kept[i].3));
            i += 1;
        }
        let edge = net.cap.len() as u32;
        net.cap.push(c);
        net.row_offsets.push(net.rows.len());
        let (x, y) = (number[a as usize], number[b as usize]);
        if usable(a, b) {
            ways.push((x, y, edge));
        }
        if both && usable(b, a) {
            ways.push((y, x, edge));
        }
    }
    drop(kept);
    ways.sort_unstable();
    let n = net.n();
    net.out_offsets = vec![0; n + 1];
    net.in_offsets = vec![0; n + 1];
    for &(a, b, edge) in &ways {
        net.tail.push(a);
        net.head.push(b);
        net.edge.push(edge);
        net.out_offsets[a as usize + 1] += 1;
        net.in_offsets[b as usize + 1] += 1;
    }
    for v in 0..n {
        net.out_offsets[v + 1] += net.out_offsets[v];
        net.in_offsets[v + 1] += net.in_offsets[v];
    }
    let mut fill = net.in_offsets.clone();
    net.in_arcs = vec![0; ways.len()];
    for (a, &(_, b, _)) in ways.iter().enumerate() {
        net.in_arcs[fill[b as usize]] = a as u32;
        fill[b as usize] += 1;
    }
    Some(net)
}

/// Whether a flow and a bound on it are the same number.
fn same(low: f64, high: f64) -> bool {
    high.is_finite() && high - low <= SAME * high
}

/// The most flow over `net`'s paths, and its total on each arc.
fn solve(net: &Net, max_work: u64) -> Result<(f64, Vec<f64>), Stop> {
    let on_arcs = |paths: &mut dyn Iterator<Item = (&[u32], f64)>| {
        let mut flow = vec![0.0; net.tail.len()];
        for (path, f) in paths {
            for &a in path {
                flow[a as usize] += f;
            }
        }
        flow
    };
    let sum = |paths: &[(Vec<u32>, f64)]| on_arcs(&mut paths.iter().map(|(p, f)| (&p[..], *f)));
    let (any, start) = any_length(net);
    let low = start.iter().map(|(_, f)| f).sum();
    if same(low, any) {
        return Ok((any, sum(&start)));
    }
    // A long limit that still matters, on a large graph.
    if Layers::size(net) > MAX_COPIES {
        return Err(Stop::Work(low, any));
    }
    let mut layers = Layers::new(net);
    layers.start(&start);
    let high = layers.augment(any, max_work).min(any);
    let low = layers.value();
    let paths = layers.paths();
    if same(low, high) {
        return Ok((high, sum(&paths)));
    }
    let work = layers.work;
    drop(layers);
    let mut lp = Program::new(net, work, max_work);
    lp.solve(&paths, low, high).map(|(value, flows)| {
        let flow = on_arcs(&mut lp.paths.iter().zip(&flows).map(|(p, &f)| (&p[..], f)));
        (value, flow)
    })
}

/// The value of the maximum flow over `net`'s arcs along paths of any length
/// (infinite when a longer path is), and a flow within the limit: the part
/// that paths of at most `k` arcs carry of the flow found by the time
/// augmenting paths get longer than that.
fn any_length(net: &Net) -> (f64, Vec<(Vec<u32>, f64)>) {
    // An edge both ways is one pair of arcs, each with its capacity.
    let mut pair: Vec<(u32, u32, f64, f64)> = vec![(NONE, NONE, 0.0, 0.0); net.cap.len()];
    let mut arc_of = vec![(NONE, NONE); net.cap.len()];
    for a in 0..net.tail.len() {
        let g = net.edge[a] as usize;
        let c = net.cap[g];
        if pair[g].0 == NONE {
            pair[g] = (net.tail[a], net.head[a], c, 0.0);
            arc_of[g].0 = a as u32;
        } else {
            pair[g].3 = c;
            arc_of[g].1 = a as u32;
        }
    }
    let mut residual = Residual::new(net.n(), &pair, true);
    if residual.levels(S, |c| c == f64::INFINITY)[T as usize] >= 0 {
        return (f64::INFINITY, Vec::new());
    }
    let mut early = None;
    loop {
        let mut level = residual.levels(S, |c| c > 0.0);
        let length = level[T as usize];
        if early.is_none() && (length < 0 || length as usize > net.k) {
            early = Some(residual.net.clone());
        }
        if length < 0 {
            break;
        }
        residual.blocking_flow(S, T, &mut level);
    }
    let reaches = residual.reaching(T);
    let value = (0..net.cap.len())
        .filter(|&g| {
            let (u, v, forward, back) = pair[g];
            let (u, v) = (reaches[u as usize], reaches[v as usize]);
            (!u && v && forward > 0.0) || (u && !v && back > 0.0)
        })
        .map(|g| net.cap[g])
        .sum();
    drop(residual);
    let carried: Vec<(u32, f64)> = early
        .expect("set before the end")
        .iter()
        .enumerate()
        .filter(|(_, &f)| f != 0.0)
        .map(|(g, &f)| match f > 0.0 {
            true => (arc_of[g].0, f),
            false => (arc_of[g].1, -f),
        })
        .collect();
    (value, short_paths(net, &carried))
}

/// The flow `carried` (arcs and what each carries) as paths, those of more
/// than `k` arcs left out. At each node a path takes the way on with the
/// fewest arcs left, so that many are short.
fn short_paths(net: &Net, carried: &[(u32, f64)]) -> Vec<(Vec<u32>, f64)> {
    let tail: Vec<u32> = carried.iter().map(|c| net.tail[c.0 as usize]).collect();
    let head: Vec<u32> = carried.iter().map(|c| net.head[c.0 as usize]).collect();
    let mut flow: Vec<f64> = carried.iter().map(|c| c.1).collect();
    cancel_cycles(net.n(), &tail, &head, &mut flow);
    let mut arcs: Vec<(u32, u32, usize)> = (0..carried.len())
        .filter(|&i| flow[i] > 0.0)
        .map(|i| (tail[i], head[i], i))
        .collect();
    let plain: Vec<(u32, u32, u32)> = arcs.iter().map(|&(u, v, _)| (u, v, 0)).collect();
    let far = steps_from(&plain, net.n(), T, false, true, net.k as u32);
    arcs.sort_by_key(|&(u, v, i)| (u, far[v as usize], i));
    // Where each node's arcs start; `next` skips those used up.
    let mut next: Vec<usize> = vec![arcs.len(); net.n()];
    for (at, &(u, _, _)) in arcs.iter().enumerate().rev() {
        next[u as usize] = at;
    }
    let mut found = Vec::new();
    loop {
        let (mut path, mut v) = (Vec::new(), S);
        while v != T {
            let at = &mut next[v as usize];
            while *at < arcs.len() && arcs[*at].0 == v && flow[arcs[*at].2] <= 0.0 {
                *at += 1;
            }
            if *at == arcs.len() || arcs[*at].0 != v {
                break;
            }
            path.push(arcs[*at].2);
            v = arcs[*at].1;
        }
        if path.is_empty() {
            return found;
        }
        let f = path.iter().map(|&i| flow[i]).fold(f64::INFINITY, f64::min);
        for &i in &path {
            flow[i] -= f;
        }
        // A walk that stops short is a crumb of rounding.
        if v == T && path.len() <= net.k {
            found.push((path.iter().map(|&i| carried[i].0).collect(), f));
        }
    }
}

/// A flow in the copied graph. A state is a node and the steps taken to it;
/// a node can also be waited at, a step that uses no edge.
struct Layers<'a> {
    net: &'a Net,
    /// Per node, its first state: `from_s` steps, then one more each. `T`
    /// has one state, whenever it is reached.
    states: Vec<usize>,
    state_node: Vec<u32>,
    /// Per arc, where its flows start: one per step it can be at.
    slots: Vec<usize>,
    flow: Vec<f64>,
    /// Per state, the flow that waits there for a step.
    waits: Vec<f64>,
    /// Per edge, the capacity left.
    left: Vec<f64>,
    work: u64,
}

/// A step of an augmenting path.
#[derive(Clone, Copy, PartialEq)]
enum Move {
    /// Along an arc (its slot, its edge).
    Along(usize, u32),
    /// Back an arc, taking flow off it.
    Back(usize, u32),
    Wait(usize),
    Unwait(usize),
}

impl<'a> Layers<'a> {
    /// How many states and slots `net`'s copies have.
    fn size(net: &Net) -> u64 {
        let nodes = (2..net.n()).map(|v| net.k + 1 - (net.from_s[v] + net.to_t[v]) as usize);
        let arcs = (0..net.tail.len()).map(|a| net.steps(a).1 + 1 - net.steps(a).0);
        nodes.chain(arcs).map(|n| n as u64).sum()
    }

    fn new(net: &'a Net) -> Self {
        let mut states = Vec::with_capacity(net.n() + 1);
        let mut state_node = Vec::new();
        for v in 0..net.n() as u32 {
            states.push(state_node.len());
            let count = match v {
                S | T => 1,
                _ => net.k + 1 - (net.from_s[v as usize] + net.to_t[v as usize]) as usize,
            };
            state_node.resize(state_node.len() + count, v);
        }
        states.push(state_node.len());
        let mut slots = Vec::with_capacity(net.tail.len() + 1);
        let mut total = 0;
        for a in 0..net.tail.len() {
            slots.push(total);
            let (first, last) = net.steps(a);
            total += last + 1 - first;
        }
        slots.push(total);
        Layers {
            net,
            states,
            flow: vec![0.0; total],
            waits: vec![0.0; state_node.len()],
            left: net.cap.clone(),
            state_node,
            slots,
            work: 0,
        }
    }

    /// The steps taken at state `s` of node `v`.
    fn steps(&self, s: usize, v: u32) -> usize {
        s - self.states[v as usize] + self.net.from_s[v as usize] as usize
    }

    /// The state of node `v` after `steps`, if a path can still end in time.
    fn state(&self, v: u32, steps: usize) -> Option<usize> {
        if v == T {
            return Some(self.states[T as usize]);
        }
        let s =
            self.states[v as usize] + steps.checked_sub(self.net.from_s[v as usize] as usize)?;
        (s < self.states[v as usize + 1]).then_some(s)
    }

    /// The `i`th move from state `s`: `None` past the last one, `Some(None)`
    /// if there is nothing left on it.
    fn step(&self, s: usize, i: usize) -> Option<Option<(Move, usize)>> {
        let net = self.net;
        let v = self.state_node[s];
        let steps = self.steps(s, v);
        let out = net.out(v);
        if i < out.len() {
            let a = out.start + i;
            let g = net.edge[a];
            if self.left[g as usize] <= 0.0 {
                return Some(None);
            }
            let to = self.state(net.head[a], steps + 1);
            let slot = self.slots[a] + steps - net.steps(a).0;
            // To the target there is a slot per step, up to the last.
            return Some(
                to.filter(|_| slot < self.slots[a + 1])
                    .map(|to| (Move::Along(slot, g), to)),
            );
        }
        let i = i - out.len();
        let first = net.in_offsets[v as usize];
        if first + i < net.in_offsets[v as usize + 1] {
            let a = net.in_arcs[first + i] as usize;
            let u = net.tail[a];
            let first = net.steps(a).0;
            if steps < first + 1 {
                return Some(None);
            }
            let slot = self.slots[a] + steps - 1 - first;
            if slot >= self.slots[a + 1] || self.flow[slot] <= 0.0 {
                return Some(None);
            }
            return Some(
                self.state(u, steps - 1)
                    .map(|to| (Move::Back(slot, net.edge[a]), to)),
            );
        }
        match i - (net.in_offsets[v as usize + 1] - first) {
            0 => Some((s + 1 < self.states[v as usize + 1]).then_some((Move::Wait(s), s + 1))),
            1 => Some(
                (s > self.states[v as usize] && self.waits[s - 1] > 0.0)
                    .then(|| (Move::Unwait(s - 1), s - 1)),
            ),
            _ => None,
        }
    }

    fn room(&self, m: Move) -> f64 {
        match m {
            Move::Along(_, g) => self.left[g as usize],
            Move::Back(slot, _) => self.flow[slot],
            Move::Wait(_) => f64::INFINITY,
            Move::Unwait(s) => self.waits[s],
        }
    }

    fn send(&mut self, m: Move, f: f64) {
        match m {
            Move::Along(slot, g) => {
                self.flow[slot] += f;
                let left = self.left[g as usize] - f;
                // A crumb of rounding is not room.
                let crumb = left < 1e-12 * self.net.cap[g as usize];
                self.left[g as usize] = if crumb { 0.0 } else { left };
            }
            Move::Back(slot, g) => {
                self.flow[slot] -= f;
                self.left[g as usize] += f;
            }
            Move::Wait(s) => self.waits[s] += f,
            Move::Unwait(s) => self.waits[s] -= f,
        }
    }

    /// Begin with the flow `paths`, each of at most `k` arcs.
    fn start(&mut self, paths: &[(Vec<u32>, f64)]) {
        for (path, f) in paths {
            for (steps, &a) in path.iter().enumerate() {
                let a = a as usize;
                let slot = self.slots[a] + steps - self.net.steps(a).0;
                self.send(Move::Along(slot, self.net.edge[a]), *f);
            }
            // A path past the fewest steps to a node is there at a later
            // state of it: nothing waits.
        }
    }

    /// Send flow along augmenting paths until there is none, or the flow is
    /// `enough`, a bound on it. With none left, the capacity of the edges
    /// leaving the states still reached: another bound. Infinite otherwise.
    fn augment(&mut self, enough: f64, max_work: u64) -> f64 {
        let count = self.state_node.len();
        let target = self.states[T as usize];
        let mut level = vec![NONE; count];
        let mut queue: Vec<usize> = Vec::new();
        for _ in 0..MAX_PHASES {
            if same(self.value(), enough) {
                break;
            }
            level.fill(NONE);
            level[0] = 0;
            queue.clear();
            queue.push(0);
            let mut next = 0;
            // The whole of what is reached when the target is not.
            while next < queue.len() && level[target] == NONE {
                let s = queue[next];
                next += 1;
                let mut i = 0;
                while let Some(step) = self.step(s, i) {
                    i += 1;
                    if let Some((_, to)) = step {
                        if level[to] == NONE {
                            level[to] = level[s] + 1;
                            queue.push(to);
                        }
                    }
                }
                self.work += i as u64;
            }
            if level[target] == NONE {
                return self.leaving(&level);
            }
            if self.work > max_work {
                break;
            }
            self.block(&mut level, target);
        }
        f64::INFINITY
    }

    /// A blocking flow along moves that rise one level.
    fn block(&mut self, level: &mut [u32], target: usize) {
        let mut next = vec![0u32; level.len()];
        let mut path: Vec<(Move, usize)> = Vec::new();
        let mut s = 0usize;
        loop {
            if s == target {
                let mut f = path
                    .iter()
                    .map(|&(m, _)| self.room(m))
                    .fold(f64::INFINITY, f64::min);
                // An edge taken more than once has its capacity shared.
                for (i, &(m, _)) in path.iter().enumerate() {
                    if let Move::Along(_, g) = m {
                        let times = path[i..]
                            .iter()
                            .filter(|(m, _)| matches!(m, Move::Along(_, h) if *h == g))
                            .count();
                        if times > 1 {
                            f = f.min(self.left[g as usize] / times as f64);
                        }
                    }
                }
                for &(m, _) in &path {
                    self.send(m, f);
                }
                let spent = path.iter().position(|&(m, _)| self.room(m) <= 0.0);
                // Rounding can leave a crumb on an edge taken twice: back up
                // to the start then, past the first step's move.
                let i = spent.unwrap_or(0);
                s = path[i].1;
                if spent.is_none() {
                    next[s] += 1;
                }
                path.truncate(i);
                continue;
            }
            let mut advanced = false;
            while let Some(step) = self.step(s, next[s] as usize) {
                self.work += 1;
                if let Some((m, to)) = step {
                    if level[to] == level[s] + 1 && (to == target || level[to] < level[target]) {
                        path.push((m, s));
                        s = to;
                        advanced = true;
                        break;
                    }
                }
                next[s] += 1;
            }
            if advanced {
                continue;
            }
            level[s] = NONE;
            match path.pop() {
                None => return,
                Some((_, from)) => {
                    s = from;
                    next[s] += 1;
                }
            }
        }
    }

    /// The capacity of the edges with an arc out of the reached states.
    fn leaving(&self, level: &[u32]) -> f64 {
        let net = self.net;
        let mut leaves = vec![false; net.cap.len()];
        for a in 0..net.tail.len() {
            let (first, last) = net.steps(a);
            for steps in first..=last {
                let from = self.state(net.tail[a], steps);
                let to = self.state(net.head[a], steps + 1);
                if let (Some(from), Some(to)) = (from, to) {
                    if level[from] != NONE && level[to] == NONE {
                        leaves[net.edge[a] as usize] = true;
                    }
                }
            }
        }
        (0..net.cap.len())
            .filter(|&g| leaves[g])
            .map(|g| net.cap[g])
            .sum()
    }

    fn value(&self) -> f64 {
        self.net.out(S).map(|a| self.flow[self.slots[a]]).sum()
    }

    /// The flow as simple paths (their arcs) and how much each carries.
    fn paths(&self) -> Vec<(Vec<u32>, f64)> {
        let net = self.net;
        let (mut flow, mut waits) = (self.flow.clone(), self.waits.clone());
        let mut next = vec![0u32; self.state_node.len()];
        let mut found = Vec::new();
        loop {
            // The walk: arcs with their slots, and the states waited at.
            let (mut arcs, mut slots, mut waited) = (Vec::new(), Vec::new(), Vec::new());
            let mut s = 0usize;
            let target = self.states[T as usize];
            while s != target {
                let v = self.state_node[s];
                let steps = self.steps(s, v);
                let out = net.out(v);
                let mut moved = false;
                while (next[s] as usize) < out.len() {
                    let a = out.start + next[s] as usize;
                    let slot = self.slots[a] + steps - net.steps(a).0;
                    if slot < self.slots[a + 1] && flow[slot] > 0.0 {
                        arcs.push(a as u32);
                        slots.push(slot);
                        s = self
                            .state(net.head[a], steps + 1)
                            .expect("a slot with flow leads to a state");
                        moved = true;
                        break;
                    }
                    next[s] += 1;
                }
                if moved {
                    continue;
                }
                if waits[s] > 0.0 && s + 1 < self.states[v as usize + 1] {
                    waited.push(s);
                    s += 1;
                    continue;
                }
                break;
            }
            if slots.is_empty() {
                return found;
            }
            let f = slots
                .iter()
                .map(|&x| flow[x])
                .chain(waited.iter().map(|&x| waits[x]))
                .fold(f64::INFINITY, f64::min);
            for &x in &slots {
                flow[x] -= f;
            }
            for &x in &waited {
                waits[x] -= f;
            }
            // A walk that stops short is a crumb of rounding.
            if s == target {
                found.push((simple(net, &arcs), f));
            }
        }
    }
}

/// The walk `arcs` without its loops.
fn simple(net: &Net, arcs: &[u32]) -> Vec<u32> {
    let mut path: Vec<u32> = Vec::with_capacity(arcs.len());
    for &a in arcs {
        let v = net.head[a as usize];
        path.push(a);
        if let Some(i) = path.iter().position(|&b| net.tail[b as usize] == v) {
            path.truncate(i);
        }
    }
    path
}

/// The linear program over the paths found so far, and the paths that would
/// better it. A row is an edge of finite capacity on some path found.
struct Program<'a> {
    net: &'a Net,
    /// Each path's arcs, and its rows.
    paths: Vec<Vec<u32>>,
    cols: Vec<Vec<u32>>,
    known: HashSet<Vec<u32>>,
    /// Per edge, its row; per row, its edge.
    row_of: Vec<u32>,
    row_edge: Vec<u32>,
    /// Per row, the capacity as the simplex sees it, a little more than the
    /// edge's: no two sums of capacities tie, so no pivot stands still.
    rhs: Vec<f64>,
    nudge: f64,
    basis: Basis,
    /// Per row its slack's, per path its place in the basis.
    slack_at: Vec<u32>,
    path_at: Vec<u32>,
    /// The basic variables' values, by place.
    x: Vec<f64>,
    work: u64,
    max_work: u64,
}

/// A basic variable.
#[derive(Clone, Copy, Debug)]
enum Var {
    Slack(u32),
    Path(u32),
}

impl<'a> Program<'a> {
    fn new(net: &'a Net, work: u64, max_work: u64) -> Self {
        Program {
            net,
            paths: Vec::new(),
            cols: Vec::new(),
            known: HashSet::new(),
            row_of: vec![NONE; net.cap.len()],
            row_edge: Vec::new(),
            rhs: Vec::new(),
            nudge: 0.0,
            basis: Basis::default(),
            slack_at: Vec::new(),
            path_at: Vec::new(),
            x: Vec::new(),
            work,
            max_work,
        }
    }

    fn capacity(&self, row: usize) -> f64 {
        self.net.cap[self.row_edge[row] as usize]
    }

    /// Row `row`'s capacity with its nudge, between one and two times
    /// `nudge` of it, spread by a multiplicative hash of its number.
    fn nudged(&self, row: usize) -> f64 {
        let spread = (row as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 11;
        self.capacity(row) * (1.0 + self.nudge * (1.0 + spread as f64 / (1u64 << 53) as f64))
    }

    /// Add a path; false if it is already there.
    fn add(&mut self, path: Vec<u32>) -> bool {
        if !self.known.insert(path.clone()) {
            return false;
        }
        let mut col = Vec::with_capacity(path.len());
        for &a in &path {
            let g = self.net.edge[a as usize] as usize;
            if self.net.cap[g] == f64::INFINITY {
                continue;
            }
            if self.row_of[g] == NONE {
                let row = self.row_edge.len() as u32;
                self.row_of[g] = row;
                self.row_edge.push(g as u32);
                self.rhs.push(self.nudged(row as usize));
                // No path in the basis uses it: its slack joins the basis.
                self.slack_at.push(self.basis.vars.len() as u32);
                self.basis.vars.push(Var::Slack(row));
            }
            col.push(self.row_of[g]);
        }
        self.paths.push(path);
        self.cols.push(col);
        self.path_at.push(NONE);
        true
    }

    /// A first basis: every path known, in order, takes all that is left on
    /// its edges, and the place of the slack of the edge it fills.
    fn fill(&mut self) {
        let mut left = self.rhs.clone();
        for (p, col) in self.cols.iter().enumerate() {
            let full = col
                .iter()
                .copied()
                .min_by(|&a, &b| left[a as usize].total_cmp(&left[b as usize]))
                .expect("every path has an edge of finite capacity");
            let f = left[full as usize];
            if f <= 0.0 {
                continue;
            }
            for &row in col {
                left[row as usize] -= f;
            }
            left[full as usize] = 0.0;
            let place = std::mem::replace(&mut self.slack_at[full as usize], NONE);
            self.path_at[p] = place;
            self.basis.vars[place as usize] = Var::Path(p as u32);
        }
    }

    fn refactor(&mut self) {
        self.work += self.basis.factor(&self.cols);
        self.x = self.basis.forward(self.rhs.clone());
    }

    /// The most flow and each path's, starting from the flow `start`, which
    /// is `low`, with `high` a bound on it.
    fn solve(
        &mut self,
        start: &[(Vec<u32>, f64)],
        mut low: f64,
        mut high: f64,
    ) -> Result<(f64, Vec<f64>), Stop> {
        // Nudged capacities can leave a basis that the true ones make
        // infeasible, when the nudge is too much for them: then a lesser one.
        for nudge in [1e-7, 1e-9, 0.0] {
            self.nudge = nudge;
            self.basis.vars.clear();
            for row in 0..self.row_edge.len() {
                self.rhs[row] = self.nudged(row);
                self.slack_at[row] = row as u32;
                self.basis.vars.push(Var::Slack(row as u32));
            }
            self.path_at.fill(NONE);
            for (path, _) in start {
                self.add(path.clone());
            }
            self.fill();
            loop {
                self.refactor();
                let Some(prices) = self.optimize() else {
                    return Err(Stop::Work(low, high));
                };
                // Prices as a length per edge: dividing by the shortest
                // path's makes them a bound.
                let mut length = vec![0.0; self.net.cap.len()];
                for (row, &p) in prices.iter().enumerate() {
                    length[self.row_edge[row] as usize] = p.max(0.0);
                }
                let (shortest, more) = self.shorter_paths(&length);
                let priced: f64 = length
                    .iter()
                    .zip(&self.net.cap)
                    .filter(|(&p, _)| p > 0.0)
                    .map(|(&p, &c)| p * c)
                    .sum();
                if shortest > 0.0 {
                    high = high.min(priced / shortest.min(1.0));
                }
                let now: f64 = self.basic_paths().map(|(_, x)| x).sum();
                let done = shortest >= 1.0 - SHORTER;
                if done || now >= high * (1.0 - 1e-8) {
                    if let Some((value, flows)) = self.at_true_capacities() {
                        low = low.max(value);
                        if same(value, high) {
                            // The bound is a sum of capacities where the
                            // flow is a sum of paths: the rounder number.
                            return Ok((high, flows));
                        }
                    }
                }
                let mut added = false;
                for path in more {
                    added |= self.add(path);
                }
                if !added {
                    break;
                }
            }
        }
        Err(Stop::Work(low, high))
    }

    fn basic_paths(&self) -> impl Iterator<Item = (usize, f64)> + '_ {
        self.basis
            .vars
            .iter()
            .zip(&self.x)
            .filter_map(|(v, &x)| match v {
                Var::Path(p) => Some((*p as usize, x)),
                Var::Slack(_) => None,
            })
    }

    /// The basis' flow at the edges' own capacities, from a fresh
    /// factorization: `None` if it is not a flow within them.
    fn at_true_capacities(&mut self) -> Option<(f64, Vec<f64>)> {
        self.work += self.basis.factor(&self.cols);
        let caps: Vec<f64> = (0..self.row_edge.len()).map(|r| self.capacity(r)).collect();
        self.x = self.basis.forward(self.rhs.clone());
        let x = self.basis.forward(caps);
        let mut flows = vec![0.0; self.paths.len()];
        let largest = x.iter().fold(0.0f64, |m, &x| m.max(x));
        for (v, &x) in self.basis.vars.iter().zip(&x) {
            let scale = match v {
                Var::Slack(row) => self.capacity(*row as usize),
                Var::Path(p) => self.cols[*p as usize]
                    .iter()
                    .map(|&r| self.capacity(r as usize))
                    .fold(largest, f64::min),
            };
            if x < -1e-9 * scale {
                return None;
            }
            if let Var::Path(p) = v {
                // Crumbs of rounding are not flow.
                if x > 1e-12 * scale {
                    flows[*p as usize] = x;
                }
            }
        }
        Some((flows.iter().sum(), flows))
    }

    /// The simplex method over the paths known: the prices of the rows at
    /// the end, or `None` out of work.
    fn optimize(&mut self) -> Option<Vec<f64>> {
        const TOL: f64 = 1e-9;
        loop {
            if self.work > self.max_work {
                return None;
            }
            let m = self.basis.vars.len();
            let cost = self
                .basis
                .vars
                .iter()
                .map(|v| match v {
                    Var::Path(_) => 1.0,
                    Var::Slack(_) => 0.0,
                })
                .collect();
            let price = self.basis.backward(cost);
            // The variable whose flow gains most.
            let (mut best, mut entering) = (TOL, None);
            for (row, &p) in price.iter().enumerate() {
                if -p > best && self.slack_at[row] == NONE {
                    (best, entering) = (-p, Some(Var::Slack(row as u32)));
                }
            }
            for (p, col) in self.cols.iter().enumerate() {
                let gain = 1.0 - col.iter().map(|&r| price[r as usize]).sum::<f64>();
                if gain > best && self.path_at[p] == NONE {
                    (best, entering) = (gain, Some(Var::Path(p as u32)));
                }
            }
            self.work += (4 * m + 4 * self.cols.len()) as u64 + 2 * self.basis.size() as u64;
            let Some(entering) = entering else {
                return Some(price);
            };
            let mut column = vec![0.0; m];
            match entering {
                Var::Slack(row) => column[row as usize] = 1.0,
                Var::Path(p) => {
                    for &row in &self.cols[p as usize] {
                        column[row as usize] = 1.0;
                    }
                }
            }
            let d = self.basis.forward(column);
            // The first basic variable to run out; of those within rounding
            // of it, the one with the largest pivot.
            let mut step = f64::INFINITY;
            for (i, &d) in d.iter().enumerate() {
                if d > TOL {
                    step = step.min((self.x[i].max(0.0) + 1e-12) / d);
                }
            }
            let mut leaving: Option<usize> = None;
            for (i, &di) in d.iter().enumerate() {
                if di > TOL && self.x[i].max(0.0) / di <= step && leaving.is_none_or(|l| di > d[l])
                {
                    leaving = Some(i);
                }
            }
            let l = leaving.expect("every path has an edge of finite capacity");
            let step = self.x[l].max(0.0) / d[l];
            for (i, &d) in d.iter().enumerate() {
                if d != 0.0 {
                    self.x[i] -= step * d;
                }
            }
            self.x[l] = step;
            match self.basis.vars[l] {
                Var::Slack(row) => self.slack_at[row as usize] = NONE,
                Var::Path(p) => self.path_at[p as usize] = NONE,
            }
            match entering {
                Var::Slack(row) => self.slack_at[row as usize] = l as u32,
                Var::Path(p) => self.path_at[p as usize] = l as u32,
            }
            self.basis.vars[l] = entering;
            self.basis.replace(l, &d);
            if self.basis.stale() {
                self.refactor();
            }
        }
    }

    /// The length of the shortest path of at most `k` edges, and paths
    /// shorter than 1: for each arc not on one yet, the shortest through it.
    fn shorter_paths(&mut self, length: &[f64]) -> (f64, Vec<Vec<u32>>) {
        let net = self.net;
        let (n, k, m) = (net.n(), net.k, net.tail.len());
        self.work += (3 * k * m + 2 * k * n) as u64;
        // By node, the shortest of at most `i` arcs from the sources and to
        // the targets, and the arc it ends or starts with (NONE: as with
        // fewer arcs).
        let mut from: Vec<Vec<(f64, u32)>> = vec![vec![(f64::INFINITY, NONE); n]; k];
        let mut to = from.clone();
        from[0][S as usize].0 = 0.0;
        to[0][T as usize].0 = 0.0;
        for i in 1..k {
            for forward in [true, false] {
                let side = if forward { &mut from } else { &mut to };
                let (before, after) = side.split_at_mut(i);
                let (before, after) = (&before[i - 1], &mut after[0]);
                for (now, was) in after.iter_mut().zip(before) {
                    now.0 = was.0;
                }
                for a in 0..m {
                    let (u, v) = match forward {
                        true => (net.tail[a], net.head[a]),
                        false => (net.head[a], net.tail[a]),
                    };
                    let through = before[u as usize].0 + length[net.edge[a] as usize];
                    if through < after[v as usize].0 {
                        after[v as usize] = (through, a as u32);
                    }
                }
            }
        }
        let mut shortest = f64::INFINITY;
        let mut short: Vec<(f64, u32, u32)> = Vec::new();
        for a in 0..m {
            let own = length[net.edge[a] as usize];
            let (u, v) = (net.tail[a] as usize, net.head[a] as usize);
            let (mut best, mut at) = (f64::INFINITY, 0);
            for i in 0..k {
                let through = from[i][u].0 + own + to[k - 1 - i][v].0;
                if through < best {
                    (best, at) = (through, i as u32);
                }
            }
            shortest = shortest.min(best);
            if best < 1.0 - SHORTER {
                short.push((best, a as u32, at));
            }
        }
        short.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let limit = 200 + self.row_edge.len() / 2;
        let mut covered = vec![false; m];
        let mut found = Vec::new();
        for (_, a, at) in short {
            if found.len() >= limit {
                break;
            }
            if covered[a as usize] {
                continue;
            }
            let mut walk = Vec::with_capacity(k);
            let (mut v, mut i) = (net.tail[a as usize], at as usize);
            while v != S {
                let arc = from[i][v as usize].1;
                i -= 1;
                if arc != NONE {
                    walk.push(arc);
                    v = net.tail[arc as usize];
                }
            }
            walk.reverse();
            walk.push(a);
            let (mut v, mut i) = (net.head[a as usize], k - 1 - at as usize);
            while v != T {
                let arc = to[i][v as usize].1;
                i -= 1;
                if arc != NONE {
                    walk.push(arc);
                    v = net.head[arc as usize];
                }
            }
            for &b in &walk {
                covered[b as usize] = true;
            }
            found.push(simple(net, &walk));
        }
        (shortest, found)
    }
}

/// The basis of the simplex method, factored: `L U` of its columns, most of
/// them slacks and nearly all the rest triangular, then a list of the
/// columns replaced since.
#[derive(Default)]
struct Basis {
    /// The variable at each place.
    vars: Vec<Var>,
    /// Per pivot, its row and the place of its column, in pivot order.
    pivot_row: Vec<u32>,
    pivot_place: Vec<u32>,
    diagonal: Vec<f64>,
    /// Per pivot, its column of `U` by pivot, and of `L` by row.
    upper: Lists,
    lower: Lists,
    /// The pivots with a column in `L`.
    lowers: Vec<u32>,
    /// Per column replaced: its place, its pivot, the rest by place.
    replaced: Vec<(u32, f64)>,
    updates: Lists,
}

/// Lists of (index, value), end to end.
#[derive(Default)]
struct Lists {
    offsets: Vec<usize>,
    items: Vec<(u32, f64)>,
}

impl Lists {
    fn clear(&mut self) {
        self.offsets.clear();
        self.offsets.push(0);
        self.items.clear();
    }

    /// End the list being pushed to.
    fn end(&mut self) {
        self.offsets.push(self.items.len());
    }

    fn get(&self, i: usize) -> &[(u32, f64)] {
        &self.items[self.offsets[i]..self.offsets[i + 1]]
    }
}

impl Basis {
    /// The numbers held.
    fn size(&self) -> usize {
        self.upper.items.len() + self.lower.items.len() + self.updates.items.len()
    }

    /// Whether the replaced columns cost more than factoring afresh.
    fn stale(&self) -> bool {
        self.replaced.len() >= 100
            || self.updates.items.len() > 3 * (self.vars.len() + self.upper.items.len())
    }

    /// Factor the columns of `vars` (a path's rows are in `cols`); how much
    /// was read.
    fn factor(&mut self, cols: &[Vec<u32>]) -> u64 {
        let m = self.vars.len();
        for lists in [&mut self.upper, &mut self.lower, &mut self.updates] {
            lists.clear();
        }
        self.pivot_row.clear();
        self.pivot_place.clear();
        self.diagonal.clear();
        self.lowers.clear();
        self.replaced.clear();
        // The order: slacks; then, as long as there are any, columns with
        // one row left and rows with one column left; then the rest, by
        // rows left. (place, its row if settled).
        let mut order: Vec<(u32, u32)> = Vec::with_capacity(m);
        let mut taken = vec![false; m];
        let mut places: Vec<u32> = Vec::new();
        for (i, v) in self.vars.iter().enumerate() {
            match *v {
                Var::Slack(row) => {
                    taken[row as usize] = true;
                    order.push((i as u32, row));
                }
                Var::Path(_) => places.push(i as u32),
            }
        }
        let col = |place: u32| match self.vars[place as usize] {
            Var::Path(p) => cols[p as usize].as_slice(),
            Var::Slack(_) => &[],
        };
        let mut by_row: Vec<Vec<u32>> = vec![Vec::new(); m];
        let mut rows_left = vec![0u32; m];
        for &i in &places {
            for &row in col(i) {
                if !taken[row as usize] {
                    by_row[row as usize].push(i);
                    rows_left[i as usize] += 1;
                }
            }
        }
        let mut cols_left: Vec<u32> = by_row.iter().map(|c| c.len() as u32).collect();
        let mut settled = vec![false; m];
        // Columns (place) and rows (m + row) that may have one left.
        let mut queue: Vec<usize> = places
            .iter()
            .filter(|&&i| rows_left[i as usize] == 1)
            .map(|&i| i as usize)
            .chain(
                (0..m)
                    .filter(|&r| !taken[r] && cols_left[r] == 1)
                    .map(|r| m + r),
            )
            .collect();
        while let Some(item) = queue.pop() {
            let (place, row) = if item < m {
                if settled[item] || rows_left[item] != 1 {
                    continue;
                }
                let row = col(item as u32).iter().find(|&&r| !taken[r as usize]);
                (item as u32, *row.expect("a row is left"))
            } else {
                let row = item - m;
                if taken[row] || cols_left[row] != 1 {
                    continue;
                }
                let place = by_row[row].iter().find(|&&i| !settled[i as usize]);
                (*place.expect("a column is left"), row as u32)
            };
            settled[place as usize] = true;
            taken[row as usize] = true;
            order.push((place, row));
            for &i in &by_row[row as usize] {
                if !settled[i as usize] {
                    rows_left[i as usize] -= 1;
                    if rows_left[i as usize] == 1 {
                        queue.push(i as usize);
                    }
                }
            }
            for &r in col(place) {
                if !taken[r as usize] {
                    cols_left[r as usize] -= 1;
                    if cols_left[r as usize] == 1 {
                        queue.push(m + r as usize);
                    }
                }
            }
        }
        let mut rest: Vec<u32> = places
            .iter()
            .copied()
            .filter(|&i| !settled[i as usize])
            .collect();
        rest.sort_by_key(|&i| rows_left[i as usize]);
        order.extend(rest.into_iter().map(|i| (i, NONE)));
        // Column by column: solve with the part of L so far, choose a pivot.
        let mut pivot_of = vec![NONE; m];
        let mut value = vec![0.0f64; m];
        let mut seen = vec![false; m];
        let mut work = 4 * m as u64;
        // Rows in reverse of the order their pivots apply in.
        let mut reach: Vec<u32> = Vec::new();
        let mut stack: Vec<(u32, u32)> = Vec::new();
        for (place, settled_row) in order {
            let slack;
            let entries: &[u32] = match self.vars[place as usize] {
                Var::Slack(row) => {
                    slack = [row];
                    &slack
                }
                Var::Path(p) => &cols[p as usize],
            };
            reach.clear();
            for &row in entries {
                if !seen[row as usize] {
                    seen[row as usize] = true;
                    stack.push((row, 0));
                }
                while let Some(&(r, i)) = stack.last() {
                    let below = match pivot_of[r as usize] {
                        NONE => &[][..],
                        p => self.lower.get(p as usize),
                    };
                    match below.get(i as usize) {
                        Some(&(to, _)) => {
                            stack.last_mut().expect("not empty").1 += 1;
                            if !seen[to as usize] {
                                seen[to as usize] = true;
                                stack.push((to, 0));
                            }
                        }
                        None => {
                            stack.pop();
                            reach.push(r);
                        }
                    }
                }
            }
            for &row in entries {
                value[row as usize] = 1.0;
            }
            for &r in reach.iter().rev() {
                let p = pivot_of[r as usize];
                let x = value[r as usize];
                if p != NONE && x != 0.0 {
                    let below = self.lower.get(p as usize);
                    work += below.len() as u64;
                    for &(to, l) in below {
                        value[to as usize] -= l * x;
                    }
                }
            }
            let row = match settled_row {
                NONE => {
                    let largest = reach
                        .iter()
                        .filter(|&&r| pivot_of[r as usize] == NONE)
                        .map(|&r| value[r as usize].abs())
                        .fold(0.0, f64::max);
                    *reach
                        .iter()
                        .filter(|&&r| {
                            pivot_of[r as usize] == NONE && value[r as usize].abs() >= 0.1 * largest
                        })
                        .min_by_key(|&&r| (cols_left[r as usize], r))
                        .expect("a basis is not singular")
                }
                row => row,
            };
            let pivot = self.pivot_row.len() as u32;
            let diagonal = value[row as usize];
            for &r in &reach {
                let x = std::mem::take(&mut value[r as usize]);
                seen[r as usize] = false;
                if r == row || x.abs() < 1e-14 {
                    continue;
                }
                match pivot_of[r as usize] {
                    NONE => self.lower.items.push((r, x / diagonal)),
                    p => self.upper.items.push((p, x)),
                }
            }
            work += reach.len() as u64;
            if self.lower.items.len() > *self.lower.offsets.last().expect("cleared") {
                self.lowers.push(pivot);
            }
            self.upper.end();
            self.lower.end();
            pivot_of[row as usize] = pivot;
            self.pivot_row.push(row);
            self.pivot_place.push(place);
            self.diagonal.push(diagonal);
        }
        work
    }

    /// Note that the column at `place` is replaced by one that is `d` of the
    /// present ones.
    fn replace(&mut self, place: usize, d: &[f64]) {
        self.replaced.push((place as u32, d[place]));
        for (i, &x) in d.iter().enumerate() {
            if i != place && x.abs() > 1e-14 {
                self.updates.items.push((i as u32, x));
            }
        }
        self.updates.end();
    }

    /// `B^-1 a`: by place, from `a` by row.
    fn forward(&self, mut a: Vec<f64>) -> Vec<f64> {
        for &p in &self.lowers {
            let x = a[self.pivot_row[p as usize] as usize];
            if x != 0.0 {
                for &(r, l) in self.lower.get(p as usize) {
                    a[r as usize] -= l * x;
                }
            }
        }
        let mut out = vec![0.0; a.len()];
        for p in (0..a.len()).rev() {
            let x = a[self.pivot_row[p] as usize];
            if x != 0.0 {
                let x = x / self.diagonal[p];
                for &(q, u) in self.upper.get(p) {
                    a[self.pivot_row[q as usize] as usize] -= u * x;
                }
                out[self.pivot_place[p] as usize] = x;
            }
        }
        for (i, &(place, pivot)) in self.replaced.iter().enumerate() {
            let x = out[place as usize];
            if x != 0.0 {
                let x = x / pivot;
                for &(j, d) in self.updates.get(i) {
                    out[j as usize] -= d * x;
                }
                out[place as usize] = x;
            }
        }
        out
    }

    /// `c B^-1`: by row, from `c` by place.
    fn backward(&self, mut c: Vec<f64>) -> Vec<f64> {
        for (i, &(place, pivot)) in self.replaced.iter().enumerate().rev() {
            let mut x = c[place as usize];
            for &(j, d) in self.updates.get(i) {
                x -= d * c[j as usize];
            }
            c[place as usize] = x / pivot;
        }
        let mut z = vec![0.0; c.len()];
        for p in 0..c.len() {
            let mut x = c[self.pivot_place[p] as usize];
            for &(q, u) in self.upper.get(p) {
                x -= u * z[self.pivot_row[q as usize] as usize];
            }
            z[self.pivot_row[p] as usize] = x / self.diagonal[p];
        }
        for &p in self.lowers.iter().rev() {
            let mut x = z[self.pivot_row[p as usize] as usize];
            for &(r, l) in self.lower.get(p as usize) {
                x -= l * z[r as usize];
            }
            z[self.pivot_row[p as usize] as usize] = x;
        }
        z
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::algo::{max_flow_between, max_flow_edges_between, max_flow_value_between};

    const WAYS: [Direction; 3] = [Direction::Out, Direction::In, Direction::Both];

    fn xorshift(seed: u64) -> impl FnMut() -> u64 {
        let mut rng = seed;
        move || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        }
    }

    /// The flow is one: positive, within each row's capacity (a row's two
    /// ways together), balanced at every node in between, and worth `value`.
    fn check(t: &Topology, cap: &[f64], f: &EdgeFlows, s: &[u32], d: &[u32]) {
        let mut used = vec![0.0; cap.len()];
        let mut net = vec![0.0; t.n_nodes()];
        for i in 0..f.edge.len() {
            assert!(f.flow[i] > 0.0);
            used[f.edge[i] as usize] += f.flow[i];
            net[f.src[i] as usize] -= f.flow[i];
            net[f.dst[i] as usize] += f.flow[i];
        }
        for (u, c) in used.iter().zip(cap) {
            assert!(*u <= c + 1e-9, "{u} on {c}");
        }
        let into: f64 = d.iter().map(|&v| net[v as usize]).sum();
        assert!((into - f.value).abs() < 1e-9, "{into} vs {}", f.value);
        for (v, x) in net.iter().enumerate() {
            let end = s.contains(&(v as u32)) || d.contains(&(v as u32));
            assert!(end || x.abs() < 1e-9, "node {v}: {x}");
        }
    }

    /// Against the path linear program in exact rationals (a simplex method
    /// over Python's `Fraction`s for k = 4, scipy 1.18.1's HiGHS for 5 and 6)
    /// over every simple path of at most k edges, for k = 4, 5 and 6, each for
    /// 'out', 'in' and 'both'. Each graph is five copies of a graph whose
    /// best flow within four edges is 3/2, joined at random nodes.
    #[test]
    fn the_path_linear_program() {
        const LP: [[f64; 9]; 20] = [
            [15.0, 15.0, 15.0, 15.0, 15.0, 15.0, 15.0, 15.0, 15.0],
            [16.0, 16.0, 16.0, 16.0, 16.0, 16.0, 16.0, 16.0, 16.0],
            [16.0, 16.0, 17.0, 16.0, 16.0, 17.0, 16.0, 16.0, 17.0],
            [21.0, 21.0, 21.0, 21.0, 21.0, 21.0, 21.0, 21.0, 21.0],
            [16.0, 16.0, 16.0, 16.0, 16.0, 16.0, 16.0, 16.0, 16.0],
            [17.0, 17.0, 17.0, 17.0, 17.0, 17.0, 17.0, 17.0, 17.0],
            [17.0, 17.0, 17.0, 17.0, 17.0, 17.0, 17.0, 17.0, 17.0],
            [15.0, 15.0, 15.0, 15.0, 15.0, 15.0, 15.0, 15.0, 15.0],
            [15.5, 15.5, 16.0, 17.0, 17.0, 17.0, 17.0, 17.0, 17.0],
            [17.0, 17.0, 18.0, 17.0, 17.0, 18.0, 17.0, 17.0, 18.0],
            [14.0, 14.0, 14.0, 16.0, 16.0, 16.0, 16.0, 16.0, 16.0],
            [15.0, 15.0, 15.0, 15.0, 15.0, 15.0, 15.0, 15.0, 15.0],
            [16.5, 16.5, 16.5, 17.0, 17.0, 17.0, 17.0, 17.0, 17.0],
            [15.0, 15.0, 15.0, 15.0, 15.0, 15.0, 15.0, 15.0, 15.0],
            [15.0, 15.0, 15.0, 15.0, 15.0, 15.0, 15.0, 15.0, 15.0],
            [12.0, 12.0, 12.0, 12.0, 12.0, 12.0, 12.0, 12.0, 12.0],
            [17.5, 17.5, 17.5, 18.0, 18.0, 18.0, 18.0, 18.0, 18.0],
            [14.5, 14.5, 14.5, 15.0, 15.0, 15.0, 15.0, 15.0, 15.0],
            [18.0, 18.0, 19.0, 18.0, 18.0, 19.0, 18.0, 18.0, 19.0],
            [17.0, 17.0, 17.0, 17.0, 17.0, 17.0, 17.0, 17.0, 17.0],
        ];
        // Nodes 0 and 6 are the ends; 1 to 5 land anywhere.
        const PART: [(usize, usize); 9] = [
            (1, 6),
            (0, 2),
            (0, 3),
            (4, 6),
            (3, 1),
            (1, 4),
            (2, 3),
            (3, 5),
            (5, 1),
        ];
        let mut next = xorshift(244);
        for (round, want) in LP.iter().enumerate() {
            let (mut src, mut dst, mut cap) = (vec![], vec![], vec![]);
            for _ in 0..5 {
                let mut at: Vec<u32> = (1..25).collect();
                for i in 0..5 {
                    at.swap(i, i + (next() % (24 - i as u64)) as usize);
                }
                let node = |v: usize| match v {
                    0 => 0,
                    6 => 25,
                    v => at[v - 1],
                };
                for (a, b) in PART {
                    src.push(node(a));
                    dst.push(node(b));
                    cap.push((next() % 3 + 1) as f64);
                }
            }
            let t = Topology::build(26, src, dst);
            for (i, want) in want.iter().enumerate() {
                let (k, dir) = (4 + i as u32 / 3, WAYS[i % 3]);
                let (s, d) = match dir {
                    Direction::In => ([25], [0]),
                    _ => ([0], [25]),
                };
                let f = max_flow_edges_between(&t, None, Some(&cap), &s, &d, dir, Some(k)).unwrap();
                let shown = format!("round {round}, {k} {dir:?}: {} vs {want}", f.value);
                assert!((f.value - want).abs() < 1e-9, "{shown}");
                check(&t, &cap, &f, &s, &d);
                let value = max_flow_value_between(&t, None, Some(&cap), &s, &d, dir, Some(k));
                assert_eq!(value, Ok(f.value));
            }
        }
    }

    /// Within two and three edges, the closed forms and the layered flow of
    /// [`max_flow_between`]; within as many as there are nodes, any length;
    /// and never less with more edges allowed.
    #[test]
    fn joins_the_limits_on_either_side() {
        let mut next = xorshift(17);
        for round in 0..60 {
            let n = 10u32;
            let (mut src, mut dst, mut cap) = (vec![], vec![], vec![]);
            for _ in 0..30 {
                src.push((next() % u64::from(n)) as u32);
                dst.push((next() % u64::from(n)) as u32);
                cap.push((next() % 5) as f64);
            }
            let t = Topology::build(n as usize, src, dst);
            let (s, d) = ([0, 1], [8, 9]);
            for dir in WAYS {
                let within = |k| {
                    let work = BOUNDED_FLOW_MAX_WORK;
                    let f = bounded_flow(&t, None, Some(&cap), &s, &d, dir, k, work).unwrap();
                    check(&t, &cap, &f, &s, &d);
                    f.value
                };
                let now = |k| {
                    max_flow_between(&t, None, Some(&cap), &s, &d, dir, k)
                        .unwrap()
                        .value
                };
                let mut last = 0.0;
                for k in 1..12 {
                    let value = within(k);
                    assert!(value >= last - 1e-9, "round {round} {dir:?} {k}");
                    last = value;
                    if k <= 3 {
                        assert_eq!(value, now(Some(k)), "round {round} {dir:?} {k}");
                    }
                }
                assert_eq!(last, now(None), "round {round} {dir:?}");
            }
        }
    }

    /// 0 - 1 - 2 - 3 = 4 - 7 and 0 - 4 = 3 - 5 - 6 - 7, with `3 = 4` shared.
    fn crossing(shared: f64) -> (Topology, Vec<f64>) {
        let t = Topology::build(
            8,
            vec![0, 1, 2, 3, 4, 0, 3, 5, 6],
            vec![1, 2, 3, 4, 7, 4, 5, 6, 7],
        );
        (t, vec![1.0, 1.0, 1.0, shared, 1.0, 1.0, 1.0, 1.0, 1.0])
    }

    #[test]
    fn an_edge_used_both_ways() {
        let (t, cap) = crossing(2.0);
        let f = |k| max_flow_edges_between(&t, None, Some(&cap), &[0], &[7], Direction::Both, k);
        let five = f(Some(5)).unwrap();
        check(&t, &cap, &five, &[0], &[7]);
        // The two paths of five edges cross on row 3. Taking that off both
        // would leave one of two edges and one of six.
        assert_eq!(five.value, 2.0);
        assert_eq!(five.edge, [0, 1, 2, 3, 3, 4, 5, 6, 7, 8]);
        assert_eq!((five.src[3], five.dst[3]), (3, 4));
        assert_eq!((five.src[4], five.dst[4]), (4, 3));
        assert_eq!(five.flow, [1.0; 10]);
        assert_eq!(f(Some(4)).unwrap().value, 1.0);
        // With room for one, half on each of three paths.
        let (t, cap) = crossing(1.0);
        let f = max_flow_edges_between(&t, None, Some(&cap), &[0], &[7], Direction::Both, Some(5))
            .unwrap();
        check(&t, &cap, &f, &[0], &[7]);
        assert_eq!(f.value, 1.5);
    }

    /// A long limit that bites, on a graph too large to copy once per step:
    /// said at once.
    #[test]
    fn a_long_limit_on_a_long_graph() {
        // Two paths from 0 to `n - 1`, over the first `n - 1` nodes in turn
        // and over chords that skip one: 0 -> 1 -> ... and 0 -> 2 -> ...
        let n = 40_000u32;
        let mut rows: Vec<(u32, u32)> = (0..n - 1).map(|v| (v, v + 1)).collect();
        rows.extend((0..n - 2).step_by(2).map(|v| (v, v + 2)));
        let (src, dst) = rows.into_iter().unzip();
        let t = Topology::build(n as usize, src, dst);
        let within = |k| max_flow_value_between(&t, None, None, &[0], &[n - 2], Direction::Out, k);
        assert_eq!(within(None), Ok(2.0));
        assert_eq!(within(Some(n - 1)), Ok(2.0));
        assert_eq!(within(Some(n / 2 - 1)), Ok(1.0));
        assert_eq!(
            within(Some(n - 3)),
            Err(FlowError::TooMuchWork {
                max_hops: n - 3,
                at_least: 1.0,
                at_most: 2.0,
            })
        );
    }

    #[test]
    fn parallel_rows_masks_and_unlimited_capacities() {
        // 0 -> 1 -> 2 -> 3 -> 4 with the middle row twice, and a longer way
        // round 0 -> 5 -> 6 -> 7 -> 8 -> 4 without a limit.
        let inf = f64::INFINITY;
        let src = vec![0, 1, 1, 2, 3, 0, 5, 6, 7, 8, 2];
        let dst = vec![1, 2, 2, 3, 4, 5, 6, 7, 8, 4, 2];
        let mut cap = vec![inf, 2.0, 3.0, 4.0, inf, inf, inf, inf, inf, inf, 9.0];
        let t = Topology::build(9, src, dst);
        let out = Direction::Out;
        let f = |cap: &[f64], mask: Option<&EdgeMask>, k| {
            max_flow_edges_between(&t, mask, Some(cap), &[0], &[4], out, Some(k))
        };
        let four = f(&cap, None, 4).unwrap();
        assert_eq!(four.value, 4.0);
        assert_eq!(four.edge, [0, 1, 2, 3, 4]);
        assert_eq!(four.flow, [4.0, 2.0, 2.0, 4.0, 4.0]);
        assert_eq!(f(&cap, None, 5), Err(FlowError::Unbounded));
        let mask = EdgeMask::from_bools(&std::array::from_fn::<bool, 11, _>(|e| e != 1));
        assert_eq!(f(&cap, Some(&mask), 4).unwrap().value, 3.0);
        cap[10] = f64::NAN;
        assert_eq!(f(&cap, None, 4), Err(FlowError::NotANumber { edge: 10 }));
        // No path, and no source.
        let none = max_flow_edges_between(&t, None, None, &[4], &[0], out, Some(4)).unwrap();
        assert_eq!(none, EdgeFlows::default());
        let none = max_flow_edges_between(&t, None, None, &[], &[0], out, Some(4)).unwrap();
        assert_eq!(none, EdgeFlows::default());
        assert_eq!(
            max_flow_edges_between(&t, None, None, &[4], &[4], out, Some(4)),
            Err(FlowError::SameNode)
        );
    }

    #[test]
    fn a_cut_within_four_edges_is_refused_and_so_is_too_much_work() {
        let (t, cap) = crossing(1.0);
        let both = Direction::Both;
        let cut = |k| max_flow_between(&t, None, Some(&cap), &[0], &[7], both, Some(k));
        assert_eq!(cut(4), Err(FlowError::NoCutWithin { max_hops: 4 }));
        assert_eq!(cut(6), Err(FlowError::NoCutWithin { max_hops: 6 }));
        // Eight nodes: no path is longer than seven edges.
        assert_eq!(cut(7).unwrap().value, 2.0);
        assert_eq!(
            bounded_flow(&t, None, Some(&cap), &[0], &[7], both, 5, 0),
            Err(FlowError::TooMuchWork {
                max_hops: 5,
                at_least: 1.0,
                at_most: 2.0,
            })
        );
    }
}
