//! Maximum flow and minimum cut between two nodes: Dinic's algorithm.
//!
//! Each edge row is an arc with a capacity (`capacity[e]`, or 1 per row
//! without one, which makes the flow the number of edge-disjoint paths).
//! Parallel rows are separate arcs, so their capacities add up; a self-loop
//! carries nothing. `direction` says which way a row carries flow: `Out`
//! along the row, `In` against it (the reversed graph), `Both` either way
//! up to its capacity, as an undirected edge does in NetworkX.
//!
//! Dinic's algorithm alternates a breadth-first search, which levels the
//! residual graph by distance from the source, with a blocking flow along
//! level-increasing arcs (a depth-first search that keeps a current arc per
//! node). Each augmentation subtracts the path's bottleneck from every arc on
//! it, so the bottleneck arc goes to exactly zero even in floating point, and
//! the level of the target rises every phase: at most `n` phases. The search
//! is iterative, so a long path cannot overflow the stack.
//!
//! The minimum cut is read off the final residual graph, as NetworkX's
//! `minimum_cut` reads it: the target's side `T` is the set of nodes that
//! still reach the target through arcs with capacity left, `S` is every other
//! node, and the cut is every kept row that leaves `S` for `T` the way
//! `direction` reads it (for `Both`, every row with one end in each),
//! zero-capacity rows included, as NetworkX's cut set includes them. Of all
//! the minimum cuts, that is the one nearest the target, and it does not
//! depend on which maximum flow was found. The flow value is the sum of the cut
//! rows' capacities, in edge order: by max-flow min-cut the same number as the
//! flow pushed, and it is the sum a reader of the cut gets.
//!
//! [`max_flow_edges`] reads the flow on each row off the same residual graph:
//! for `Out` and `In` the reverse arc, which starts empty, holds what was
//! sent; for `Both` a net flow per row is kept as the flow is pushed. Cycles
//! of flow, which Dinic's algorithm can leave, are then cancelled.
//!
//! Serial and deterministic: arcs are visited in edge-row order within a node.

use std::collections::VecDeque;
use std::fmt;

use super::bounded_flow::{bounded_flow, BOUNDED_FLOW_MAX_WORK};
use crate::topology::{Direction, EdgeMask, Topology};

/// Why there is no maximum flow.
#[derive(Debug, Clone, PartialEq)]
pub enum FlowError {
    /// The source is the target.
    SameNode,
    /// A capacity is not a number (NaN).
    NotANumber { edge: u32 },
    /// The source reaches the target along rows of infinite capacity only.
    Unbounded,
    /// A node is among both the sources and the targets.
    SharedNode,
    /// An edge joins a source to a target, so no set of other nodes separates
    /// them ([`super::min_node_cut`]). The first such row's ends.
    Adjacent { source: u32, target: u32 },
    /// A minimum cut for a hop limit above [`MAX_CUT_HOPS`].
    NoCutWithin { max_hops: u32 },
    /// The flow within a hop limit above [`MAX_CUT_HOPS`] took more than
    /// [`super::BOUNDED_FLOW_MAX_WORK`]; what is known of it.
    TooMuchWork {
        max_hops: u32,
        at_least: f64,
        at_most: f64,
    },
}

/// The largest hop limit with a minimum cut. Paths of four edges or more can
/// use one edge at two different positions; the flow is then a linear program
/// ([`super::bounded_flow`]) and the least set of edges that breaks every
/// path can weigh more than it, and is NP-hard to find.
pub const MAX_CUT_HOPS: u32 = 3;

impl fmt::Display for FlowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FlowError::SameNode => write!(f, "the source and the target are the same node"),
            FlowError::NotANumber { .. } => write!(f, "a capacity is not a number (NaN)"),
            FlowError::Unbounded => write!(
                f,
                "the flow is unbounded: a path from the source to the target has infinite \
                 capacity on every edge"
            ),
            FlowError::SharedNode => write!(f, "a node is both a source and a target"),
            FlowError::Adjacent { source, target } => write!(
                f,
                "an edge joins source {source} and target {target}, so removing other nodes \
                 cannot separate them"
            ),
            FlowError::NoCutWithin { max_hops } => write!(
                f,
                "a cut within max_steps => {max_hops} is not supported: for 4 steps or more, the \
                 fewest edges that break every path of that length are a different, NP-hard \
                 problem, and can weigh more than the flow. max_steps => 1, 2 and 3 have a \
                 minimum cut, and so has NULL (paths of any length); max_flow and \
                 max_flow_edges take any max_steps"
            ),
            FlowError::TooMuchWork {
                max_hops,
                at_least,
                at_most,
            } => {
                write!(
                    f,
                    "the flow within max_steps => {max_hops} is too large a problem to solve \
                     exactly here: it is at least {at_least}"
                )?;
                if at_most.is_finite() {
                    write!(f, " and at most {at_most}")?;
                }
                write!(
                    f,
                    ". Leave part of the graph out with exclude or exclude_edges, or use \
                     max_steps => 3 or NULL (paths of any length)"
                )
            }
        }
    }
}

impl std::error::Error for FlowError {}

/// A maximum flow and the minimum cut that bounds it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MaxFlow {
    /// The flow value: the sum of `capacity` in edge order.
    pub value: f64,
    /// The cut's edge rows, ascending: removing them leaves no path from the
    /// source to the target. The dense node each row leaves...
    pub src: Vec<u32>,
    /// ...and the one it enters, as the row stores them.
    pub dst: Vec<u32>,
    /// The edge row ([`crate::topology::Adjacency::edge_ids`]).
    pub edge: Vec<u32>,
    /// Its capacity.
    pub capacity: Vec<f64>,
    /// Which nodes are on the source's side of the cut: those that no
    /// longer reach the target once the flow is sent.
    pub source_side: Vec<bool>,
}

/// The residual graph: arcs `2i` and `2i + 1` are a pair, each the other's
/// reverse, grouped by tail node in a CSR.
pub(super) struct Residual {
    /// Per node, its arcs' range in `order`.
    offsets: Vec<usize>,
    /// Arc ids grouped by tail, in the order they were added.
    order: Vec<u32>,
    head: Vec<u32>,
    cap: Vec<f64>,
    /// Per pair `i`, the net flow sent along arc `2i` (minus that along
    /// `2i + 1`), when it is kept (`max_flow_edges` with `Both`, whose arcs
    /// both start with the capacity, possibly infinite); empty otherwise.
    pub(super) net: Vec<f64>,
}

impl Residual {
    /// The residual graph of `rows` (tail, head, forward capacity, backward
    /// capacity), in order.
    pub(super) fn new(n: usize, rows: &[(u32, u32, f64, f64)], track_net: bool) -> Residual {
        let mut head = Vec::with_capacity(2 * rows.len());
        let mut cap = Vec::with_capacity(2 * rows.len());
        let mut degree = vec![0usize; n + 1];
        for &(u, v, fwd, back) in rows {
            head.push(v);
            cap.push(fwd);
            head.push(u);
            cap.push(back);
            degree[u as usize + 1] += 1;
            degree[v as usize + 1] += 1;
        }
        for i in 0..n {
            degree[i + 1] += degree[i];
        }
        let offsets = degree;
        let mut fill = offsets.clone();
        let mut order = vec![0u32; 2 * rows.len()];
        for (i, &(u, v, _, _)) in rows.iter().enumerate() {
            order[fill[u as usize]] = 2 * i as u32;
            fill[u as usize] += 1;
            order[fill[v as usize]] = 2 * i as u32 + 1;
            fill[v as usize] += 1;
        }
        Residual {
            offsets,
            order,
            head,
            cap,
            net: if track_net {
                vec![0.0; rows.len()]
            } else {
                Vec::new()
            },
        }
    }

    fn arcs(&self, u: u32) -> &[u32] {
        &self.order[self.offsets[u as usize]..self.offsets[u as usize + 1]]
    }

    /// The node arc `a` leaves: its pair's head.
    fn tail(&self, a: u32) -> u32 {
        self.head[(a ^ 1) as usize]
    }

    /// Breadth-first levels from `s` over arcs `keep` accepts; -1 where not
    /// reached.
    pub(super) fn levels(&self, s: u32, keep: impl Fn(f64) -> bool) -> Vec<i32> {
        let mut level = vec![-1i32; self.offsets.len() - 1];
        level[s as usize] = 0;
        let mut queue = VecDeque::from([s]);
        while let Some(u) = queue.pop_front() {
            for &a in self.arcs(u) {
                let v = self.head[a as usize];
                if level[v as usize] < 0 && keep(self.cap[a as usize]) {
                    level[v as usize] = level[u as usize] + 1;
                    queue.push_back(v);
                }
            }
        }
        level
    }

    /// Which nodes reach `t` through arcs with capacity left.
    pub(super) fn reaching(&self, t: u32) -> Vec<bool> {
        let mut reaches = vec![false; self.offsets.len() - 1];
        reaches[t as usize] = true;
        let mut queue = VecDeque::from([t]);
        while let Some(v) = queue.pop_front() {
            // Arc `a` leaves `v` for `w`; its pair `a ^ 1` runs from `w` to `v`.
            for &a in self.arcs(v) {
                let w = self.head[a as usize];
                if !reaches[w as usize] && self.cap[(a ^ 1) as usize] > 0.0 {
                    reaches[w as usize] = true;
                    queue.push_back(w);
                }
            }
        }
        reaches
    }

    /// Push a blocking flow from `s` to `t` along arcs that rise one level.
    pub(super) fn blocking_flow(&mut self, s: u32, t: u32, level: &mut [i32]) {
        let mut next: Vec<usize> = self.offsets[..self.offsets.len() - 1].to_vec();
        let mut path: Vec<u32> = Vec::new();
        let mut u = s;
        loop {
            if u == t {
                let f = path
                    .iter()
                    .map(|&a| self.cap[a as usize])
                    .fold(f64::INFINITY, f64::min);
                let mut cut_at = None;
                for (i, &a) in path.iter().enumerate() {
                    self.cap[a as usize] -= f;
                    self.cap[(a ^ 1) as usize] += f;
                    if !self.net.is_empty() {
                        self.net[(a >> 1) as usize] += if a & 1 == 0 { f } else { -f };
                    }
                    if cut_at.is_none() && self.cap[a as usize] <= 0.0 {
                        cut_at = Some(i);
                    }
                }
                // Back up to the tail of the first saturated arc.
                let i = cut_at.expect("the bottleneck arc is saturated");
                u = self.tail(path[i]);
                path.truncate(i);
                continue;
            }
            let end = self.offsets[u as usize + 1];
            let mut advanced = false;
            while next[u as usize] < end {
                let a = self.order[next[u as usize]];
                let v = self.head[a as usize];
                if self.cap[a as usize] > 0.0 && level[v as usize] == level[u as usize] + 1 {
                    path.push(a);
                    u = v;
                    advanced = true;
                    break;
                }
                next[u as usize] += 1;
            }
            if advanced {
                continue;
            }
            // A dead end: no flow gets through `u` this phase.
            level[u as usize] = -1;
            match path.pop() {
                None => return,
                Some(a) => {
                    u = self.tail(a);
                    next[u as usize] += 1;
                }
            }
        }
    }
}

/// The maximum flow from `source` to `target`, and its minimum cut. See the
/// module docs. `capacity[e]` is row `e`'s capacity (non-negative,
/// `len == n_edges`), `None` for 1 per row; rows `mask` leaves out carry
/// nothing and are never cut.
pub fn max_flow(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    capacity: Option<&[f64]>,
    source: u32,
    target: u32,
    direction: Direction,
) -> Result<MaxFlow, FlowError> {
    solve(topo, mask, capacity, &[source], &[target], direction, false).map(|s| s.cut)
}

/// The maximum flow from the nodes `sources` to the nodes `targets`, and its
/// minimum cut, as [`max_flow`] for one of each: flow may leave any source
/// and reach any target, as from a super source with an edge of unlimited
/// capacity to each source, to a super sink with one from each target. The
/// two sets must not share a node; repeats are ignored, and an empty set has
/// no flow.
///
/// With `max_steps`, only paths of at most that many edges carry flow
/// (`max_steps => 2` is nonstop plus one-stop capacity on a route network).
/// A path of the most flow never passes through another source or target (its
/// part from the last source to the first target is a shorter path), so for
/// at most 2 hops the paths are the direct edges from a source to a target,
/// each carrying its capacity, and the two-edge paths through each other
/// node `v`, which share no edge with any other path: their flow is the less
/// of the capacity into `v` from the sources and out of `v` to the targets.
/// The minimum cut is the direct edges and, for each such `v`, the edges on
/// its lighter side, the side nearer the targets on a tie; its capacities sum
/// to the flow.
///
/// For 3 hops the paths also include `s -> v -> w -> t`, whose middle edge
/// joins two nodes that are neither a source nor a target. Such an edge can
/// only be the middle of a path, an edge from a source only its first and one
/// into a target only its last, so every edge has one position. The flow is
/// then an ordinary maximum flow over a layered copy of the graph: the edges
/// from the sources lead into a first copy of each other node, the middle
/// edges from the first copy to the second, the edges into the targets leave
/// the second copy, and each node's first copy has an unlimited edge to its
/// second (a path of two edges). The minimum cut is that flow's, read as
/// [`max_flow`] reads it (nearest the targets), and a node is on the source
/// side when its first copy is.
///
/// Above [`MAX_CUT_HOPS`] there is no such cut, and this is an error
/// ([`max_flow_value_between`] has the flow), unless `max_hops` is at least
/// the number of nodes less 1: no simple path is longer, so that is no limit.
pub fn max_flow_between(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    capacity: Option<&[f64]>,
    sources: &[u32],
    targets: &[u32],
    direction: Direction,
    max_hops: Option<u32>,
) -> Result<MaxFlow, FlowError> {
    match limit(topo, max_hops) {
        None => solve(topo, mask, capacity, sources, targets, direction, false).map(|s| s.cut),
        Some(k) if k > MAX_CUT_HOPS => Err(FlowError::NoCutWithin { max_hops: k }),
        Some(k) => hop_limited(topo, mask, capacity, sources, targets, direction, k).map(|h| h.cut),
    }
}

/// The value of [`max_flow_between`]'s flow, for any `max_hops`: above
/// [`MAX_CUT_HOPS`], the fractional length-bounded maximum flow (see
/// [`super::bounded_flow`]).
pub fn max_flow_value_between(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    capacity: Option<&[f64]>,
    sources: &[u32],
    targets: &[u32],
    direction: Direction,
    max_hops: Option<u32>,
) -> Result<f64, FlowError> {
    match limit(topo, max_hops) {
        Some(k) if k > MAX_CUT_HOPS => bounded_flow(
            topo,
            mask,
            capacity,
            sources,
            targets,
            direction,
            k,
            BOUNDED_FLOW_MAX_WORK,
        )
        .map(|f| f.value),
        k => {
            max_flow_between(topo, mask, capacity, sources, targets, direction, k).map(|f| f.value)
        }
    }
}

/// [`max_flow_edges`] between the nodes `sources` and `targets`, with paths
/// of at most `max_hops` edges when given, as [`max_flow_between`] reads
/// them. What enters a node that is neither a source nor a target leaves it;
/// what leaves the sources, less what enters them, is `value`. Within a hop
/// limit, each path's edges carry its flow in edge order, filling one before
/// the next.
///
/// Above [`MAX_CUT_HOPS`] the flows can be fractions where every capacity is
/// whole. They are the totals of the paths', with nothing cancelled: a cycle
/// among them, or a row that is used both ways with `Both` (listed once each
/// way, the two within its capacity), can be what keeps each path short.
pub fn max_flow_edges_between(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    capacity: Option<&[f64]>,
    sources: &[u32],
    targets: &[u32],
    direction: Direction,
    max_hops: Option<u32>,
) -> Result<EdgeFlows, FlowError> {
    match limit(topo, max_hops) {
        None => edge_flows(topo, mask, capacity, sources, targets, direction),
        Some(k) if k > MAX_CUT_HOPS => bounded_flow(
            topo,
            mask,
            capacity,
            sources,
            targets,
            direction,
            k,
            BOUNDED_FLOW_MAX_WORK,
        ),
        Some(k) => {
            hop_limited(topo, mask, capacity, sources, targets, direction, k).map(|h| h.flows)
        }
    }
}

/// The hop limit, if it is one: above [`MAX_CUT_HOPS`], a limit that no
/// simple path of the graph goes past is none.
fn limit(topo: &Topology, max_hops: Option<u32>) -> Option<u32> {
    max_hops.filter(|&k| k <= MAX_CUT_HOPS || (k as usize) + 1 < topo.n_nodes())
}

/// A maximum flow edge by edge: the rows that carry some of it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EdgeFlows {
    /// The flow value, [`MaxFlow::value`].
    pub value: f64,
    /// Per row carrying flow, ascending by edge row: the dense node the flow
    /// leaves the row from...
    pub src: Vec<u32>,
    /// ...and the one it enters it at (the row's ends in the direction the
    /// flow runs, which for `In` is against the row and for `Both` either).
    pub dst: Vec<u32>,
    /// The edge row ([`crate::topology::Adjacency::edge_ids`]).
    pub edge: Vec<u32>,
    /// Its capacity.
    pub capacity: Vec<f64>,
    /// The flow it carries, more than 0 and at most `capacity`.
    pub flow: Vec<f64>,
}

/// A maximum flow from `source` to `target` on each edge row, as
/// [`max_flow`] takes its arguments: every row that carries flow, with the
/// flow on it, ascending by edge row.
///
/// The flow is a maximum flow, so `0 < flow <= capacity` on every row given,
/// what enters a node other than the source and the target leaves it, nothing
/// enters the source or leaves the target, and what leaves the source is
/// `value`. A row carries flow one way only: from `src` to `dst`, its ends
/// along the row for `Out`, against it for `In`, and for `Both` the way its
/// net flow runs. The flow has no cycle: no closed walk of rows carries flow
/// all the way round (Dinic's flow can hold some; they are cancelled, which
/// also cancels opposite flows on parallel rows), so every row given lies on
/// a route from the source to the target. Of the many maximum flows this is
/// one, the same on every run; with integer capacities every flow is an
/// integer, and with fractional ones conservation holds up to rounding.
pub fn max_flow_edges(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    capacity: Option<&[f64]>,
    source: u32,
    target: u32,
    direction: Direction,
) -> Result<EdgeFlows, FlowError> {
    edge_flows(topo, mask, capacity, &[source], &[target], direction)
}

fn edge_flows(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    capacity: Option<&[f64]>,
    sources: &[u32],
    targets: &[u32],
    direction: Direction,
) -> Result<EdgeFlows, FlowError> {
    let solved = solve(topo, mask, capacity, sources, targets, direction, true)?;
    let Solved {
        arcs,
        arc_edge,
        residual,
        cut,
    } = solved;
    // Each pair's flow, as a row from the node it leaves to the one it enters
    // (the edge rows' arcs only: a super source's or sink's come after).
    let (mut tail, mut head, mut flow) = (Vec::new(), Vec::new(), Vec::new());
    let mut pair = Vec::new();
    for (i, &(u, v, c, _)) in arcs.iter().enumerate().take(arc_edge.len()) {
        let (from, to, f) = match direction {
            // The reverse arc starts empty and holds exactly what was sent.
            Direction::Out | Direction::In => (u, v, residual.cap[2 * i + 1].min(c)),
            Direction::Both => {
                let g = residual.net[i].clamp(-c, c);
                if g >= 0.0 {
                    (u, v, g)
                } else {
                    (v, u, -g)
                }
            }
        };
        if f > 0.0 {
            tail.push(from);
            head.push(to);
            flow.push(f);
            pair.push(i);
        }
    }
    drop(residual);
    cancel_cycles(topo.n_nodes(), &tail, &head, &mut flow);
    let mut out = EdgeFlows {
        value: cut.value,
        ..EdgeFlows::default()
    };
    for (k, &i) in pair.iter().enumerate() {
        if flow[k] > 0.0 {
            out.src.push(tail[k]);
            out.dst.push(head[k]);
            out.edge.push(arc_edge[i]);
            out.capacity.push(arcs[i].2);
            out.flow.push(flow[k]);
        }
    }
    Ok(out)
}

/// A solved flow problem: the arcs given to the residual graph (tail, head,
/// forward and backward capacity) and the edge row of each, the final
/// residual graph, and the minimum cut read off it.
struct Solved {
    arcs: Vec<(u32, u32, f64, f64)>,
    arc_edge: Vec<u32>,
    residual: Residual,
    cut: MaxFlow,
}

/// The sources and targets, sorted, each once; an error if they share a
/// node.
pub(super) fn endpoints(
    sources: &[u32],
    targets: &[u32],
) -> Result<(Vec<u32>, Vec<u32>), FlowError> {
    let set = |nodes: &[u32]| {
        let mut nodes = nodes.to_vec();
        nodes.sort_unstable();
        nodes.dedup();
        nodes
    };
    let (sources, targets) = (set(sources), set(targets));
    if sources.iter().any(|s| targets.binary_search(s).is_ok()) {
        return Err(match (sources.len(), targets.len()) {
            (1, 1) => FlowError::SameNode,
            _ => FlowError::SharedNode,
        });
    }
    Ok((sources, targets))
}

/// The arcs and cut of no flow: a source or target set is empty.
fn no_flow(n: usize, targets: &[u32]) -> MaxFlow {
    let mut source_side = vec![true; n];
    for &t in targets {
        source_side[t as usize] = false;
    }
    MaxFlow {
        source_side,
        ..MaxFlow::default()
    }
}

fn solve(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    capacity: Option<&[f64]>,
    sources: &[u32],
    targets: &[u32],
    direction: Direction,
    edge_flows: bool,
) -> Result<Solved, FlowError> {
    if let Some(c) = capacity {
        assert_eq!(
            c.len(),
            topo.n_edges(),
            "capacities length must equal the edge count"
        );
    }
    let (sources, targets) = endpoints(sources, targets)?;
    let n = topo.n_nodes();
    if sources.is_empty() || targets.is_empty() {
        return Ok(Solved {
            arcs: Vec::new(),
            arc_edge: Vec::new(),
            residual: Residual::new(n, &[], false),
            cut: no_flow(n, &targets),
        });
    }
    let cap_of = |e: u32| capacity.map_or(1.0, |c| c[e as usize]);
    // The kept rows in edge order, with their ends.
    const NONE: u32 = u32::MAX;
    let mut ends = vec![(NONE, NONE); topo.n_edges()];
    let out = topo.out();
    for u in 0..n as u32 {
        out.for_each_neighbor_row(u, |v, e| {
            if mask.is_none_or(|m| m.keep(e)) {
                ends[e as usize] = (u, v);
            }
        });
    }
    let mut arcs = Vec::new();
    let mut arc_edge = Vec::new();
    for (e, &(u, v)) in ends.iter().enumerate() {
        if u == NONE {
            continue;
        }
        let c = cap_of(e as u32);
        if c.is_nan() {
            return Err(FlowError::NotANumber { edge: e as u32 });
        }
        if u == v || c <= 0.0 {
            continue;
        }
        arcs.push(match direction {
            Direction::Out => (u, v, c, 0.0),
            Direction::In => (v, u, c, 0.0),
            Direction::Both => (u, v, c, c),
        });
        if edge_flows {
            arc_edge.push(e as u32);
        }
    }
    // One source and one target are the ends themselves; several are joined
    // to a super source and a super sink, nodes `n` and `n + 1`, by arcs of
    // unlimited capacity after the edge rows'.
    let (source, target, nodes) = match (sources.as_slice(), targets.as_slice()) {
        ([s], [t]) => (*s, *t, n),
        _ => {
            let (s, t) = (n as u32, n as u32 + 1);
            arcs.extend(sources.iter().map(|&v| (s, v, f64::INFINITY, 0.0)));
            arcs.extend(targets.iter().map(|&v| (v, t, f64::INFINITY, 0.0)));
            (s, t, n + 2)
        }
    };
    let track_net = edge_flows && direction == Direction::Both;
    let mut residual = Residual::new(nodes, &arcs, track_net);
    if residual.levels(source, |c| c == f64::INFINITY)[target as usize] >= 0 {
        return Err(FlowError::Unbounded);
    }
    loop {
        let mut level = residual.levels(source, |c| c > 0.0);
        if level[target as usize] < 0 {
            break;
        }
        residual.blocking_flow(source, target, &mut level);
    }
    let source_side: Vec<bool> = residual
        .reaching(target)
        .into_iter()
        .take(n)
        .map(|reaches| !reaches)
        .collect();
    let mut cut = MaxFlow::default();
    for (e, &(u, v)) in ends.iter().enumerate() {
        if u == NONE || u == v {
            continue;
        }
        let (a, b) = (source_side[u as usize], source_side[v as usize]);
        let crosses = match direction {
            Direction::Out => a && !b,
            Direction::In => b && !a,
            Direction::Both => a != b,
        };
        if crosses {
            let c = cap_of(e as u32);
            cut.src.push(u);
            cut.dst.push(v);
            cut.edge.push(e as u32);
            cut.capacity.push(c);
            cut.value += c;
        }
    }
    cut.source_side = source_side;
    Ok(Solved {
        arcs,
        arc_edge,
        residual,
        cut,
    })
}

/// A flow within a hop limit, and its cut.
struct HopLimited {
    cut: MaxFlow,
    flows: EdgeFlows,
}

/// [`max_flow_between`] and [`max_flow_edges_between`] with paths of at
/// most `max_hops` edges (see [`max_flow_between`]).
fn hop_limited(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    capacity: Option<&[f64]>,
    sources: &[u32],
    targets: &[u32],
    direction: Direction,
    max_hops: u32,
) -> Result<HopLimited, FlowError> {
    debug_assert!(max_hops <= MAX_CUT_HOPS);
    if max_hops == 3 {
        return three_hops(topo, mask, capacity, sources, targets, direction);
    }
    if let Some(c) = capacity {
        assert_eq!(
            c.len(),
            topo.n_edges(),
            "capacities length must equal the edge count"
        );
    }
    let (sources, targets) = endpoints(sources, targets)?;
    let n = topo.n_nodes();
    let cap_of = |e: u32| capacity.map_or(1.0, |c| c[e as usize]);
    // 0: neither, 1: a source, 2: a target.
    let mut role = vec![0u8; n];
    for &s in &sources {
        role[s as usize] = 1;
    }
    for &t in &targets {
        role[t as usize] = 2;
    }
    // The rows a path can use, in edge order, oriented the way the flow
    // would run: (edge, from, to). A row between a source (or target) and a
    // node that is neither goes into `into` (or `out_of`) of that node.
    let mut direct: Vec<(u32, u32, u32)> = Vec::new();
    let mut into: Vec<Vec<(u32, u32, u32)>> = vec![Vec::new(); n];
    let mut out_of: Vec<Vec<(u32, u32, u32)>> = vec![Vec::new(); n];
    const NONE: u32 = u32::MAX;
    let mut ends = vec![(NONE, NONE); topo.n_edges()];
    let out = topo.out();
    for u in 0..n as u32 {
        out.for_each_neighbor_row(u, |v, e| {
            if mask.is_none_or(|m| m.keep(e)) {
                ends[e as usize] = (u, v);
            }
        });
    }
    for (e, &(u, v)) in ends.iter().enumerate() {
        if u == NONE {
            continue;
        }
        let e = e as u32;
        if cap_of(e).is_nan() {
            return Err(FlowError::NotANumber { edge: e });
        }
        if u == v {
            continue;
        }
        let ways: &[(u32, u32)] = match direction {
            Direction::Out => &[(u, v)],
            Direction::In => &[(v, u)],
            Direction::Both => &[(u, v), (v, u)],
        };
        for &(a, b) in ways {
            match (role[a as usize], role[b as usize]) {
                (1, 2) if max_hops >= 1 => direct.push((e, a, b)),
                (1, 0) if max_hops >= 2 => into[b as usize].push((e, a, b)),
                (0, 2) if max_hops >= 2 => out_of[a as usize].push((e, a, b)),
                _ => {}
            }
        }
    }
    if sources.is_empty() || targets.is_empty() {
        return Ok(HopLimited {
            cut: no_flow(n, &targets),
            flows: EdgeFlows::default(),
        });
    }
    let total = |rows: &[(u32, u32, u32)]| rows.iter().map(|r| cap_of(r.0).max(0.0)).sum::<f64>();
    let mut cut_rows: Vec<u32> = Vec::new();
    // Per row carrying flow: (edge, from, to, flow).
    let mut carried: Vec<(u32, u32, u32, f64)> = Vec::new();
    let mut source_side: Vec<bool> = role.iter().map(|&r| r != 2).collect();
    for &(e, a, b) in &direct {
        let c = cap_of(e);
        if c == f64::INFINITY {
            return Err(FlowError::Unbounded);
        }
        cut_rows.push(e);
        if c > 0.0 {
            carried.push((e, a, b, c));
        }
    }
    for v in 0..n {
        let (a, b) = (&into[v], &out_of[v]);
        if a.is_empty() || b.is_empty() {
            // No path through v; it reaches the targets if it has an edge
            // to one.
            source_side[v] = role[v] != 2 && b.is_empty();
            continue;
        }
        let (ta, tb) = (total(a), total(b));
        if ta == f64::INFINITY && tb == f64::INFINITY {
            return Err(FlowError::Unbounded);
        }
        // The lighter side is cut, the side nearer the targets on a tie.
        let near_sources = ta < tb;
        cut_rows.extend(if near_sources { a } else { b }.iter().map(|r| r.0));
        source_side[v] = !near_sources;
        let f = ta.min(tb);
        if f > 0.0 {
            for side in [a, b] {
                // Fill the side's rows in edge order.
                let mut left = f;
                for &(e, from, to) in side {
                    if left <= 0.0 {
                        break;
                    }
                    let take = cap_of(e).max(0.0).min(left);
                    if take > 0.0 {
                        carried.push((e, from, to, take));
                        left -= take;
                    }
                }
            }
        }
    }
    cut_rows.sort_unstable();
    let mut cut = MaxFlow {
        source_side,
        ..MaxFlow::default()
    };
    for e in cut_rows {
        let (u, v) = ends[e as usize];
        let c = cap_of(e);
        cut.src.push(u);
        cut.dst.push(v);
        cut.edge.push(e);
        cut.capacity.push(c);
        cut.value += c;
    }
    carried.sort_unstable_by_key(|r| r.0);
    let mut flows = EdgeFlows {
        value: cut.value,
        ..EdgeFlows::default()
    };
    for (e, from, to, f) in carried {
        flows.src.push(from);
        flows.dst.push(to);
        flows.edge.push(e);
        flows.capacity.push(cap_of(e));
        flows.flow.push(f);
    }
    Ok(HopLimited { cut, flows })
}

/// [`hop_limited`] for paths of at most three edges: a maximum flow over a
/// layered copy of the graph (see [`max_flow_between`]).
fn three_hops(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    capacity: Option<&[f64]>,
    sources: &[u32],
    targets: &[u32],
    direction: Direction,
) -> Result<HopLimited, FlowError> {
    if let Some(c) = capacity {
        assert_eq!(
            c.len(),
            topo.n_edges(),
            "capacities length must equal the edge count"
        );
    }
    let (sources, targets) = endpoints(sources, targets)?;
    let n = topo.n_nodes();
    let cap_of = |e: u32| capacity.map_or(1.0, |c| c[e as usize]);
    // 0: neither, 1: a source, 2: a target.
    let mut role = vec![0u8; n];
    for &s in &sources {
        role[s as usize] = 1;
    }
    for &t in &targets {
        role[t as usize] = 2;
    }
    const NONE: u32 = u32::MAX;
    let mut ends = vec![(NONE, NONE); topo.n_edges()];
    let out = topo.out();
    for u in 0..n as u32 {
        out.for_each_neighbor_row(u, |v, e| {
            if mask.is_none_or(|m| m.keep(e)) {
                ends[e as usize] = (u, v);
            }
        });
    }
    if sources.is_empty() || targets.is_empty() {
        for (e, &(u, _)) in ends.iter().enumerate() {
            if u != NONE && cap_of(e as u32).is_nan() {
                return Err(FlowError::NotANumber { edge: e as u32 });
            }
        }
        return Ok(HopLimited {
            cut: no_flow(n, &targets),
            flows: EdgeFlows::default(),
        });
    }
    // The layered graph: node `v`'s first copy is `v`, its second `n + v`,
    // the super source `2n` and the super sink `2n + 1`. Each arc is (tail,
    // head, capacity, 0); `arc_row[i]` is arc `i`'s edge row and the nodes
    // it runs from and to in the graph, with the row NONE for a copy's
    // unlimited arc. Direct rows from a source to a target are not in
    // it: each is a path of its own.
    let (s_star, t_star) = (2 * n as u32, 2 * n as u32 + 1);
    let mut arcs: Vec<(u32, u32, f64, f64)> = Vec::new();
    let mut arc_row: Vec<(u32, u32, u32)> = Vec::new();
    let mut direct: Vec<(u32, u32, u32)> = Vec::new();
    for (e, &(u, v)) in ends.iter().enumerate() {
        if u == NONE {
            continue;
        }
        let e = e as u32;
        let c = cap_of(e);
        if c.is_nan() {
            return Err(FlowError::NotANumber { edge: e });
        }
        if u == v {
            continue;
        }
        let c = c.max(0.0);
        let ways: &[(u32, u32)] = match direction {
            Direction::Out => &[(u, v)],
            Direction::In => &[(v, u)],
            Direction::Both => &[(u, v), (v, u)],
        };
        for &(a, b) in ways {
            let arc = match (role[a as usize], role[b as usize]) {
                (1, 2) => {
                    direct.push((e, a, b));
                    continue;
                }
                (1, 0) => (s_star, b, c),
                (0, 0) => (a, n as u32 + b, c),
                (0, 2) => (n as u32 + a, t_star, c),
                _ => continue,
            };
            arcs.push((arc.0, arc.1, arc.2, 0.0));
            arc_row.push((e, a, b));
        }
    }
    for v in 0..n as u32 {
        if role[v as usize] == 0 {
            arcs.push((v, n as u32 + v, f64::INFINITY, 0.0));
            arc_row.push((NONE, v, v));
        }
    }
    let mut cut_rows: Vec<u32> = Vec::new();
    // Per row carrying flow: (edge, from, to, flow).
    let mut carried: Vec<(u32, u32, u32, f64)> = Vec::new();
    for &(e, a, b) in &direct {
        let c = cap_of(e);
        if c == f64::INFINITY {
            return Err(FlowError::Unbounded);
        }
        cut_rows.push(e);
        if c > 0.0 {
            carried.push((e, a, b, c));
        }
    }
    let mut residual = Residual::new(2 * n + 2, &arcs, false);
    // A path whose every arc is unlimited: its rows all have infinite
    // capacity (a copy's own arc is always unlimited).
    if residual.levels(s_star, |c| c == f64::INFINITY)[t_star as usize] >= 0 {
        return Err(FlowError::Unbounded);
    }
    loop {
        let mut level = residual.levels(s_star, |c| c > 0.0);
        if level[t_star as usize] < 0 {
            break;
        }
        residual.blocking_flow(s_star, t_star, &mut level);
    }
    let reaches = residual.reaching(t_star);
    for (i, &(a, b, _, _)) in arcs.iter().enumerate() {
        let e = arc_row[i].0;
        if e != NONE && !reaches[a as usize] && reaches[b as usize] {
            cut_rows.push(e);
        }
    }
    cut_rows.sort_unstable();
    cut_rows.dedup();
    let source_side: Vec<bool> = (0..n)
        .map(|v| match role[v] {
            1 => true,
            2 => false,
            _ => !reaches[v],
        })
        .collect();
    // Each row's flow, from the arcs back to the graph: the reverse arc
    // starts empty and holds what was sent. A row both ways ('both', a
    // middle row) keeps its net flow.
    let mut net: Vec<(u32, u32, u32, f64)> = Vec::new();
    for (i, &(_, _, c, _)) in arcs.iter().enumerate() {
        let (e, from, to) = arc_row[i];
        let f = residual.cap[2 * i + 1].min(c);
        if e != NONE && f > 0.0 {
            net.push((e, from, to, f));
        }
    }
    drop(residual);
    net.sort_by_key(|r| r.0);
    let (mut tail, mut head, mut flow, mut row) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut i = 0;
    while i < net.len() {
        let (e, from, to, mut f) = net[i];
        let mut j = i + 1;
        while j < net.len() && net[j].0 == e {
            // The same row the other way.
            f -= net[j].3;
            j += 1;
        }
        let (from, to, f) = if f >= 0.0 {
            (from, to, f)
        } else {
            (to, from, -f)
        };
        if f > 0.0 {
            tail.push(from);
            head.push(to);
            flow.push(f);
            row.push(e);
        }
        i = j;
    }
    cancel_cycles(n, &tail, &head, &mut flow);
    for k in 0..row.len() {
        if flow[k] > 0.0 {
            carried.push((row[k], tail[k], head[k], flow[k]));
        }
    }
    let mut cut = MaxFlow {
        source_side,
        ..MaxFlow::default()
    };
    for e in cut_rows {
        let (u, v) = ends[e as usize];
        let c = cap_of(e);
        cut.src.push(u);
        cut.dst.push(v);
        cut.edge.push(e);
        cut.capacity.push(c);
        cut.value += c;
    }
    carried.sort_unstable_by_key(|r| r.0);
    let mut flows = EdgeFlows {
        value: cut.value,
        ..EdgeFlows::default()
    };
    for (e, from, to, f) in carried {
        flows.src.push(from);
        flows.dst.push(to);
        flows.edge.push(e);
        flows.capacity.push(cap_of(e));
        flows.flow.push(f);
    }
    Ok(HopLimited { cut, flows })
}

/// Cancel every cycle of a flow: rows `tail[k] -> head[k]` carrying
/// `flow[k]`. A depth-first search keeps the walk it is on; a row back to a
/// node on the walk closes a cycle, whose least flow is taken off every row
/// round it, which empties that row exactly, and the search backs up to the
/// emptied row's tail. A node whose rows are all done cannot be on a cycle
/// any more, as flows only shrink. At most one cancellation per row, so
/// O(n m) at worst and about linear in practice; iterative, in node and row
/// order, so the result is the same on every run. Conservation is kept:
/// a cycle takes as much into each of its nodes as out of it.
pub(super) fn cancel_cycles(n: usize, tail: &[u32], head: &[u32], flow: &mut [f64]) {
    const OPEN: u8 = 0;
    const ON_WALK: u8 = 1;
    const DONE: u8 = 2;
    let mut offsets = vec![0usize; n + 1];
    for &u in tail {
        offsets[u as usize + 1] += 1;
    }
    for i in 0..n {
        offsets[i + 1] += offsets[i];
    }
    let mut next = offsets[..n].to_vec();
    let mut order = vec![0u32; tail.len()];
    for (k, &u) in tail.iter().enumerate() {
        order[next[u as usize]] = k as u32;
        next[u as usize] += 1;
    }
    next.copy_from_slice(&offsets[..n]);
    let mut state = vec![OPEN; n];
    // Per node on the walk, how many rows of the walk come before it.
    let mut depth = vec![0usize; n];
    let mut walk: Vec<u32> = Vec::new();
    // Roots to start a walk from: every node in order, and the nodes a
    // cancellation sends back off the walk unfinished.
    let mut roots: Vec<usize> = Vec::new();
    for start in 0..n {
        roots.push(start);
        while let Some(root) = roots.pop() {
            if state[root] != OPEN {
                continue;
            }
            state[root] = ON_WALK;
            depth[root] = 0;
            let mut u = root;
            'walk: loop {
                while next[u] < offsets[u + 1] {
                    let k = order[next[u]] as usize;
                    let v = head[k] as usize;
                    if flow[k] <= 0.0 || state[v] == DONE {
                        next[u] += 1;
                        continue;
                    }
                    walk.push(k as u32);
                    if state[v] == OPEN {
                        state[v] = ON_WALK;
                        depth[v] = walk.len();
                        u = v;
                        continue 'walk;
                    }
                    // A cycle: the walk from `v` on, closed by row `k`.
                    let cycle = &walk[depth[v]..];
                    let f = cycle
                        .iter()
                        .map(|&r| flow[r as usize])
                        .fold(f64::INFINITY, f64::min);
                    let mut emptied = None;
                    for (i, &r) in cycle.iter().enumerate() {
                        flow[r as usize] -= f;
                        if emptied.is_none() && flow[r as usize] <= 0.0 {
                            emptied = Some(depth[v] + i);
                        }
                    }
                    let i = emptied.expect("the least flow on a cycle empties its row");
                    // The nodes past the emptied row's tail leave the walk (the
                    // last row's head is `v`, which stays).
                    for &r in &walk[i..walk.len() - 1] {
                        let w = head[r as usize] as usize;
                        state[w] = OPEN;
                        roots.push(w);
                    }
                    u = tail[walk[i] as usize] as usize;
                    walk.truncate(i);
                    continue 'walk;
                }
                state[u] = DONE;
                match walk.pop() {
                    None => break,
                    Some(k) => {
                        u = tail[k as usize] as usize;
                        next[u] += 1;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flow(t: &Topology, cap: Option<&[f64]>, s: u32, d: u32, dir: Direction) -> MaxFlow {
        max_flow(t, None, cap, s, d, dir).unwrap()
    }

    #[test]
    fn the_textbook_network() {
        // CLRS figure 26.1: s=0, v1=1, v2=2, v3=3, v4=4, t=5; max flow 23.
        let src = vec![0, 0, 1, 2, 2, 3, 3, 4, 4];
        let dst = vec![1, 2, 3, 1, 4, 2, 5, 3, 5];
        let cap = [16.0, 13.0, 12.0, 4.0, 14.0, 9.0, 20.0, 7.0, 4.0];
        let t = Topology::build(6, src, dst);
        let f = flow(&t, Some(&cap), 0, 5, Direction::Out);
        assert_eq!(f.value, 23.0);
        // The cut {s, v1, v2, v4} | {v3, t}: rows v1->v3, v4->v3, v4->t.
        assert_eq!(f.edge, vec![2, 7, 8]);
        assert_eq!(f.capacity, vec![12.0, 7.0, 4.0]);
        assert_eq!(f.source_side, vec![true, true, true, false, true, false]);
    }

    #[test]
    fn unit_capacities_count_edge_disjoint_paths() {
        // Two disjoint routes 0->1->3 and 0->2->3, plus a parallel 0->1 that
        // adds nothing past 1->3.
        let t = Topology::build(4, vec![0, 0, 1, 2, 0], vec![1, 2, 3, 3, 1]);
        let f = flow(&t, None, 0, 3, Direction::Out);
        assert_eq!(f.value, 2.0);
        // Backwards there is no route; undirected, the same two.
        assert_eq!(flow(&t, None, 0, 3, Direction::In).value, 0.0);
        assert_eq!(flow(&t, None, 3, 0, Direction::In).value, 2.0);
        assert_eq!(flow(&t, None, 3, 0, Direction::Both).value, 2.0);
    }

    #[test]
    fn undirected_rows_carry_either_way() {
        // 0 - 1 - 2 stored as 1->0 and 2->1, capacities 3 and 5.
        let t = Topology::build(3, vec![1, 2], vec![0, 1]);
        let f = flow(&t, Some(&[3.0, 5.0]), 0, 2, Direction::Both);
        assert_eq!(f.value, 3.0);
        assert_eq!((f.src, f.dst, f.edge), (vec![1], vec![0], vec![0]));
        assert_eq!(flow(&t, Some(&[3.0, 5.0]), 0, 2, Direction::Out).value, 0.0);
    }

    #[test]
    fn unreachable_target_and_masked_rows() {
        let t = Topology::build(3, vec![0, 1], vec![1, 2]);
        let mask = EdgeMask::from_bools(&[true, false]);
        let f = max_flow(&t, Some(&mask), None, 0, 2, Direction::Out).unwrap();
        assert_eq!(f.value, 0.0);
        assert!(f.edge.is_empty());
    }

    #[test]
    fn errors() {
        let t = Topology::build(2, vec![0], vec![1]);
        assert_eq!(
            max_flow(&t, None, None, 1, 1, Direction::Out),
            Err(FlowError::SameNode)
        );
        assert_eq!(
            max_flow(&t, None, Some(&[f64::INFINITY]), 0, 1, Direction::Out),
            Err(FlowError::Unbounded)
        );
        assert_eq!(
            max_flow(&t, None, Some(&[f64::NAN]), 0, 1, Direction::Out),
            Err(FlowError::NotANumber { edge: 0 })
        );
        // An infinite row behind a finite one is fine.
        let t = Topology::build(3, vec![0, 1], vec![1, 2]);
        let f = max_flow(&t, None, Some(&[f64::INFINITY, 4.0]), 0, 2, Direction::Out).unwrap();
        assert_eq!(f.value, 4.0);
    }

    #[test]
    fn a_long_path_does_not_overflow_the_stack() {
        let n = 200_000u32;
        let t = Topology::build(n as usize, (0..n - 1).collect(), (1..n).collect());
        assert_eq!(flow(&t, None, 0, n - 1, Direction::Out).value, 1.0);
    }

    #[test]
    fn the_cut_value_is_the_flow_on_a_random_graph() {
        // Brute force: no cut of a small graph is lighter than the one found,
        // and removing the cut's rows disconnects the pair.
        let mut rng = 12345u64;
        let mut next = || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };
        for _ in 0..30 {
            let n = 7usize;
            let m = 14;
            let (mut src, mut dst, mut cap) = (vec![], vec![], vec![]);
            for _ in 0..m {
                src.push((next() % n as u64) as u32);
                dst.push((next() % n as u64) as u32);
                cap.push((next() % 5) as f64);
            }
            let t = Topology::build(n, src.clone(), dst.clone());
            let f = flow(&t, Some(&cap), 0, (n - 1) as u32, Direction::Out);
            let mut best = f64::INFINITY;
            for set in 0u32..(1 << n) {
                if set & 1 == 0 || set & (1 << (n - 1)) != 0 {
                    continue;
                }
                let w: f64 = (0..m)
                    .filter(|&i| set >> src[i] & 1 == 1 && set >> dst[i] & 1 == 0)
                    .map(|i| cap[i])
                    .sum();
                best = best.min(w);
            }
            assert_eq!(f.value, best);
        }
    }

    /// Check `f` against what a maximum flow from `s` to `d` must be: rows
    /// ascending, each within its capacity and oriented as `dir` reads it,
    /// conservation everywhere but at `s` and `d` (exact: the capacities are
    /// integers), nothing into `s` or out of `d`, `f.value` out of `s`, and no
    /// cycle of rows carrying flow.
    fn check_flows(
        t: &Topology,
        src: &[u32],
        dst: &[u32],
        cap: Option<&[f64]>,
        (s, d): (u32, u32),
        dir: Direction,
        f: &EdgeFlows,
    ) {
        let n = t.n_nodes();
        assert!(f.edge.windows(2).all(|w| w[0] < w[1]), "ascending rows");
        let mut balance = vec![0.0f64; n];
        for k in 0..f.edge.len() {
            let e = f.edge[k] as usize;
            let c = cap.map_or(1.0, |c| c[e]);
            assert_eq!(f.capacity[k], c);
            assert!(f.flow[k] > 0.0 && f.flow[k] <= c, "row {e}: {}", f.flow[k]);
            let stored = (src[e], dst[e]);
            let given = (f.src[k], f.dst[k]);
            match dir {
                Direction::Out => assert_eq!(given, stored),
                Direction::In => assert_eq!(given, (stored.1, stored.0)),
                Direction::Both => assert!(given == stored || given == (stored.1, stored.0)),
            }
            assert_ne!(given.0, given.1, "a self-loop carries nothing");
            assert_ne!(given.1, s, "nothing enters the source");
            assert_ne!(given.0, d, "nothing leaves the target");
            balance[given.0 as usize] -= f.flow[k];
            balance[given.1 as usize] += f.flow[k];
        }
        for (v, &b) in balance.iter().enumerate() {
            let want = if v as u32 == s {
                -f.value
            } else if v as u32 == d {
                f.value
            } else {
                0.0
            };
            assert_eq!(b, want, "balance at node {v}");
        }
        // Acyclic: repeatedly remove nodes with no flow coming in.
        let mut indegree = vec![0usize; n];
        for &v in &f.dst {
            indegree[v as usize] += 1;
        }
        let mut ready: Vec<usize> = (0..n).filter(|&v| indegree[v] == 0).collect();
        let mut removed = 0;
        while let Some(u) = ready.pop() {
            removed += 1;
            for k in 0..f.src.len() {
                if f.src[k] as usize == u {
                    let v = f.dst[k] as usize;
                    indegree[v] -= 1;
                    if indegree[v] == 0 {
                        ready.push(v);
                    }
                }
            }
        }
        assert_eq!(removed, n, "the flow has a cycle");
    }

    fn edge_flows(t: &Topology, cap: Option<&[f64]>, s: u32, d: u32, dir: Direction) -> EdgeFlows {
        max_flow_edges(t, None, cap, s, d, dir).unwrap()
    }

    #[test]
    fn edge_flows_on_the_textbook_network() {
        let src = vec![0, 0, 1, 2, 2, 3, 3, 4, 4];
        let dst = vec![1, 2, 3, 1, 4, 2, 5, 3, 5];
        let cap = [16.0, 13.0, 12.0, 4.0, 14.0, 9.0, 20.0, 7.0, 4.0];
        let t = Topology::build(6, src.clone(), dst.clone());
        let f = edge_flows(&t, Some(&cap), 0, 5, Direction::Out);
        assert_eq!(f.value, 23.0);
        check_flows(&t, &src, &dst, Some(&cap), (0, 5), Direction::Out, &f);
        // Every cut row is full, and the flow into t is forced: 19 and 4.
        for (e, want) in [(2, 12.0), (7, 7.0), (8, 4.0), (6, 19.0)] {
            let k = f.edge.iter().position(|&x| x == e).unwrap();
            assert_eq!(f.flow[k], want, "row {e}");
        }
        // Backwards with 'in', the same flow against the rows.
        let back = edge_flows(&t, Some(&cap), 5, 0, Direction::In);
        assert_eq!(back.value, 23.0);
        check_flows(&t, &src, &dst, Some(&cap), (5, 0), Direction::In, &back);
    }

    #[test]
    fn undirected_edge_flows_run_the_way_the_flow_goes() {
        // 0 - 1 - 2 stored as 1->0 and 2->1, capacities 3 and 5: the flow
        // from 0 to 2 runs against both rows.
        let t = Topology::build(3, vec![1, 2], vec![0, 1]);
        let f = edge_flows(&t, Some(&[3.0, 5.0]), 0, 2, Direction::Both);
        assert_eq!(
            f,
            EdgeFlows {
                value: 3.0,
                src: vec![0, 1],
                dst: vec![1, 2],
                edge: vec![0, 1],
                capacity: vec![3.0, 5.0],
                flow: vec![3.0, 3.0],
            }
        );
        // 'in' sends it from 2 to 0 against the rows... along them, here.
        let f = edge_flows(&t, Some(&[3.0, 5.0]), 2, 0, Direction::Out);
        assert_eq!(
            (f.src, f.dst, f.flow),
            (vec![1, 2], vec![0, 1], vec![3.0, 3.0])
        );
        let f = edge_flows(&t, Some(&[3.0, 5.0]), 0, 2, Direction::In);
        assert_eq!(
            (f.src, f.dst, f.flow),
            (vec![0, 1], vec![1, 2], vec![3.0, 3.0])
        );
        // An infinite undirected row carries what the finite one lets by.
        let f = edge_flows(&t, Some(&[f64::INFINITY, 5.0]), 0, 2, Direction::Both);
        assert_eq!((f.value, f.flow), (5.0, vec![5.0, 5.0]));
    }

    #[test]
    fn opposite_parallel_rows_and_masked_rows_carry_nothing() {
        // 0 -> 1 -> 2 with 1 <-> 2 stored both ways: undirected, the pair
        // 1-2 carries 1 one way, not 1 each way plus 1.
        let (src, dst) = (vec![0, 1, 2], vec![1, 2, 1]);
        let t = Topology::build(3, src.clone(), dst.clone());
        let f = edge_flows(&t, None, 0, 2, Direction::Both);
        check_flows(&t, &src, &dst, None, (0, 2), Direction::Both, &f);
        assert_eq!(f.value, 1.0);
        assert_eq!(f.flow.iter().sum::<f64>(), 2.0);
        let mask = EdgeMask::from_bools(&[true, false, true]);
        let f = max_flow_edges(&t, Some(&mask), None, 0, 2, Direction::Out).unwrap();
        assert_eq!(f, EdgeFlows::default());
        let f = max_flow_edges(&t, Some(&mask), None, 0, 2, Direction::Both).unwrap();
        assert_eq!((f.edge, f.src, f.dst), (vec![0, 2], vec![0, 1], vec![1, 2]));
    }

    #[test]
    fn cycles_are_cancelled() {
        // s=0 -> 1 -> 2 -> t=3 carrying 2, with a cycle 1 -> 2 -> 4 -> 1 of
        // 1 on top and a cycle 4 -> 5 -> 4 of 3 hanging off it.
        let tail = [0, 1, 2, 2, 4, 4, 5];
        let head = [1, 2, 3, 4, 1, 5, 4];
        let mut flow = [2.0, 3.0, 2.0, 1.0, 1.0, 3.0, 3.0];
        cancel_cycles(6, &tail, &head, &mut flow);
        assert_eq!(flow, [2.0, 2.0, 2.0, 0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn a_flow_dinic_leaves_a_cycle_in_comes_out_acyclic() {
        // Found by search: on this graph, with 'in' and unit capacities from
        // 0 to 6, Dinic's flow holds a cycle, which `check_flows` would catch.
        let src = vec![
            3, 1, 1, 5, 6, 6, 6, 3, 5, 6, 4, 3, 2, 3, 1, 4, 1, 5, 6, 1, 0,
        ];
        let dst = vec![
            2, 0, 3, 0, 3, 2, 1, 6, 3, 0, 6, 5, 5, 1, 6, 0, 2, 3, 4, 0, 4,
        ];
        let t = Topology::build(7, src.clone(), dst.clone());
        let f = edge_flows(&t, None, 0, 6, Direction::In);
        assert_eq!(f.value, 5.0);
        check_flows(&t, &src, &dst, None, (0, 6), Direction::In, &f);
    }

    #[test]
    fn edge_flows_on_a_long_path() {
        let n = 200_000u32;
        let t = Topology::build(n as usize, (0..n - 1).collect(), (1..n).collect());
        let f = edge_flows(&t, None, 0, n - 1, Direction::Both);
        assert_eq!(f.value, 1.0);
        assert_eq!(f.edge.len(), n as usize - 1);
        assert!(f.flow.iter().all(|&x| x == 1.0));
    }

    #[test]
    fn edge_flows_are_a_maximum_flow_on_random_graphs() {
        // Brute force: on small random multigraphs with self-loops, every
        // direction's flows pass `check_flows`, and their value is the least
        // cut found by trying every node set. Reruns give the same rows.
        let mut rng = 987654321u64;
        let mut next = || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };
        for round in 0..60 {
            let n = 7usize;
            let m = 10 + round % 9;
            let (mut src, mut dst, mut cap) = (vec![], vec![], vec![]);
            for _ in 0..m {
                src.push((next() % n as u64) as u32);
                dst.push((next() % n as u64) as u32);
                cap.push((next() % 5) as f64);
            }
            let t = Topology::build(n, src.clone(), dst.clone());
            let (s, d) = (0u32, (n - 1) as u32);
            let unit = round % 3 == 0;
            let c = if unit { None } else { Some(&cap[..]) };
            for dir in [Direction::Out, Direction::In, Direction::Both] {
                let f = edge_flows(&t, c, s, d, dir);
                check_flows(&t, &src, &dst, c, (s, d), dir, &f);
                assert_eq!(f, edge_flows(&t, c, s, d, dir));
                assert_eq!(f.value, flow(&t, c, s, d, dir).value);
                let mut best = f64::INFINITY;
                for set in 0u32..(1 << n) {
                    if set & 1 == 0 || set & (1 << (n - 1)) != 0 {
                        continue;
                    }
                    let inside = |v: u32| set >> v & 1 == 1;
                    let w: f64 = (0..m)
                        .filter(|&i| match dir {
                            Direction::Out => inside(src[i]) && !inside(dst[i]),
                            Direction::In => inside(dst[i]) && !inside(src[i]),
                            Direction::Both => inside(src[i]) != inside(dst[i]),
                        })
                        .map(|i| c.map_or(1.0, |c| c[i]))
                        .sum();
                    best = best.min(w);
                }
                assert_eq!(f.value, best, "round {round} {dir:?}");
            }
        }
    }

    fn xorshift(seed: u64) -> impl FnMut() -> u64 {
        let mut rng = seed;
        move || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        }
    }

    /// Several sources and targets: the flow from a super source to a super
    /// sink added to the graph, with unbounded edges to and from them.
    #[test]
    fn sets_of_sources_and_targets_are_a_super_source_and_sink() {
        let mut next = xorshift(99);
        for round in 0..40 {
            let n = 8usize;
            let m = 18;
            let (mut src, mut dst, mut cap) = (vec![], vec![], vec![]);
            for _ in 0..m {
                src.push((next() % n as u64) as u32);
                dst.push((next() % n as u64) as u32);
                cap.push((next() % 6) as f64);
            }
            let t = Topology::build(n, src.clone(), dst.clone());
            let (sources, targets) = (vec![0u32, 1, 1], vec![6u32, 7]);
            for dir in [Direction::Out, Direction::In, Direction::Both] {
                // The same graph with node 8 joined to 0 and 1, and 6 and 7
                // to 9, by rows that run the way `dir` reads them.
                let (mut s2, mut d2, mut c2) = (src.clone(), dst.clone(), cap.clone());
                for (a, b) in [(8, 0), (8, 1), (6, 9), (7, 9)] {
                    let (a, b) = match dir {
                        Direction::In => (b, a),
                        _ => (a, b),
                    };
                    s2.push(a);
                    d2.push(b);
                    c2.push(f64::INFINITY);
                }
                let big = Topology::build(n + 2, s2, d2);
                let got =
                    max_flow_between(&t, None, Some(&cap), &sources, &targets, dir, None).unwrap();
                let want = match max_flow(&big, None, Some(&c2), 8, 9, dir) {
                    Ok(f) => f.value,
                    // 'both' reads the unbounded edges both ways too, so a
                    // target reaches the super source; skip it there.
                    Err(FlowError::Unbounded) => continue,
                    Err(e) => panic!("{e}"),
                };
                assert_eq!(got.value, want, "round {round} {dir:?}");
                let cut: f64 = got.capacity.iter().sum();
                assert_eq!(cut, got.value, "round {round} {dir:?}");
                let flows =
                    max_flow_edges_between(&t, None, Some(&cap), &sources, &targets, dir, None)
                        .unwrap();
                assert_eq!(flows.value, got.value);
                // Conservation away from the sources and targets, and what
                // leaves the sources is the flow.
                let mut balance = vec![0.0f64; n];
                for k in 0..flows.edge.len() {
                    assert!(flows.flow[k] > 0.0 && flows.flow[k] <= flows.capacity[k]);
                    balance[flows.src[k] as usize] -= flows.flow[k];
                    balance[flows.dst[k] as usize] += flows.flow[k];
                }
                for (v, b) in balance.iter().enumerate().take(6).skip(2) {
                    assert_eq!(*b, 0.0, "round {round} {dir:?} node {v}");
                }
                assert_eq!(-(balance[0] + balance[1]), got.value);
            }
        }
        let t = Topology::build(3, vec![0, 1], vec![1, 2]);
        assert_eq!(
            max_flow_between(&t, None, None, &[0, 1], &[1, 2], Direction::Out, None),
            Err(FlowError::SharedNode)
        );
        assert_eq!(
            max_flow_between(&t, None, None, &[], &[2], Direction::Out, None)
                .unwrap()
                .value,
            0.0
        );
    }

    /// Within two hops, the flow is the maximum flow over only the rows a
    /// path of at most two edges can use (from a source to a target, or
    /// between a source or target and a node that is neither), where every
    /// path has at most two edges.
    #[test]
    fn two_hops_is_the_flow_over_the_rows_two_hop_paths_use() {
        let mut next = xorshift(4242);
        for round in 0..60 {
            let n = 9usize;
            let m = 30;
            let (mut src, mut dst, mut cap) = (vec![], vec![], vec![]);
            for _ in 0..m {
                src.push((next() % n as u64) as u32);
                dst.push((next() % n as u64) as u32);
                cap.push((next() % 5) as f64);
            }
            let t = Topology::build(n, src.clone(), dst.clone());
            let (sources, targets) = (vec![0u32, 1], vec![7u32, 8]);
            let role = |v: u32| match v {
                0 | 1 => 1,
                7 | 8 => 2,
                _ => 0,
            };
            for dir in [Direction::Out, Direction::In] {
                // Each row as the flow would run along it.
                let ends = |e: usize| match dir {
                    Direction::In => (dst[e], src[e]),
                    _ => (src[e], dst[e]),
                };
                for k in [1u32, 2] {
                    let keep: Vec<bool> = (0..m)
                        .map(|e| {
                            let (a, b) = ends(e);
                            matches!((role(a), role(b)), (1, 2))
                                || (k == 2 && matches!((role(a), role(b)), (1, 0) | (0, 2)))
                        })
                        .collect();
                    let mask = EdgeMask::from_bools(&keep);
                    let want = max_flow_between(
                        &t,
                        Some(&mask),
                        Some(&cap),
                        &sources,
                        &targets,
                        dir,
                        None,
                    )
                    .unwrap()
                    .value;
                    let got =
                        max_flow_between(&t, None, Some(&cap), &sources, &targets, dir, Some(k))
                            .unwrap();
                    assert_eq!(got.value, want, "round {round} {dir:?} k={k}");
                    // Removing the cut leaves no path of k edges or fewer.
                    let mut cut = vec![false; m];
                    for &e in &got.edge {
                        cut[e as usize] = true;
                    }
                    let alive = |e: usize| keep[e] && !cut[e] && cap[e] >= 0.0;
                    for e in 0..m {
                        let (a, b) = ends(e);
                        if alive(e) && role(a) == 1 && role(b) == 2 {
                            panic!("round {round}: direct row {e} survives the cut");
                        }
                        if k == 2 && alive(e) && role(a) == 1 && role(b) == 0 {
                            let through = (0..m).any(|f| {
                                let (c, d) = ends(f);
                                alive(f) && c == b && role(d) == 2
                            });
                            assert!(!through, "round {round}: a path through {b} survives");
                        }
                    }
                    let flows = max_flow_edges_between(
                        &t,
                        None,
                        Some(&cap),
                        &sources,
                        &targets,
                        dir,
                        Some(k),
                    )
                    .unwrap();
                    let mut balance = vec![0.0f64; n];
                    for i in 0..flows.edge.len() {
                        assert!(flows.flow[i] > 0.0 && flows.flow[i] <= flows.capacity[i]);
                        assert!(keep[flows.edge[i] as usize]);
                        balance[flows.src[i] as usize] -= flows.flow[i];
                        balance[flows.dst[i] as usize] += flows.flow[i];
                    }
                    for (v, b) in balance.iter().enumerate().take(7).skip(2) {
                        assert_eq!(*b, 0.0, "round {round} node {v}");
                    }
                    assert_eq!(balance[7] + balance[8], got.value);
                }
            }
        }
    }

    /// Within three hops, against a linear program over every path of at
    /// most three edges from a source to a target (scipy's HiGHS on the same
    /// rows; the values are literals), and the cut against every
    /// such path.
    #[test]
    fn three_hops_is_the_path_linear_program() {
        // scipy.optimize.linprog over the paths, for 'out', 'in' and 'both'.
        const LP: [[f64; 3]; 40] = [
            [0.0, 0.0, 11.0],
            [3.0, 2.0, 10.0],
            [7.0, 8.0, 21.0],
            [5.0, 5.0, 11.0],
            [4.0, 2.0, 10.0],
            [4.0, 9.0, 14.0],
            [9.0, 2.0, 12.0],
            [5.0, 3.0, 9.0],
            [6.0, 3.0, 13.0],
            [3.0, 3.0, 8.0],
            [8.0, 0.0, 9.0],
            [9.0, 3.0, 17.0],
            [6.0, 4.0, 18.0],
            [5.0, 0.0, 5.0],
            [7.0, 8.0, 15.0],
            [0.0, 2.0, 4.0],
            [6.0, 8.0, 17.0],
            [3.0, 11.0, 17.0],
            [4.0, 5.0, 9.0],
            [7.0, 4.0, 13.0],
            [4.0, 8.0, 15.0],
            [10.0, 4.0, 14.0],
            [9.0, 7.0, 17.0],
            [10.0, 5.0, 17.0],
            [10.0, 6.0, 19.0],
            [6.0, 4.0, 11.0],
            [8.0, 0.0, 11.0],
            [1.0, 12.0, 13.0],
            [9.0, 7.0, 19.0],
            [2.0, 2.0, 7.0],
            [2.0, 5.0, 7.0],
            [2.0, 2.0, 9.0],
            [4.0, 8.0, 15.0],
            [1.0, 4.0, 8.0],
            [4.0, 3.0, 11.0],
            [2.0, 9.0, 12.0],
            [5.0, 4.0, 11.0],
            [5.0, 3.0, 10.0],
            [1.0, 2.0, 11.0],
            [0.0, 2.0, 8.0],
        ];
        let mut next = xorshift(777);
        for (round, want) in LP.iter().enumerate() {
            let n = 9usize;
            let m = 24;
            let (mut src, mut dst, mut cap) = (vec![], vec![], vec![]);
            for _ in 0..m {
                src.push((next() % n as u64) as u32);
                dst.push((next() % n as u64) as u32);
                cap.push((next() % 5) as f64);
            }
            let t = Topology::build(n, src.clone(), dst.clone());
            let (sources, targets) = (vec![0u32, 1], vec![7u32, 8]);
            let is_end = |v: u32| matches!(v, 0 | 1 | 7 | 8);
            for (d, dir) in [Direction::Out, Direction::In, Direction::Both]
                .into_iter()
                .enumerate()
            {
                let got = max_flow_between(&t, None, Some(&cap), &sources, &targets, dir, Some(3))
                    .unwrap();
                assert_eq!(got.value, want[d], "round {round} {dir:?}");
                let two = max_flow_between(&t, None, Some(&cap), &sources, &targets, dir, Some(2))
                    .unwrap();
                let any =
                    max_flow_between(&t, None, Some(&cap), &sources, &targets, dir, None).unwrap();
                assert!(two.value <= got.value && got.value <= any.value);
                // No path of three edges or fewer survives the cut.
                let mut cut = vec![false; m];
                for &e in &got.edge {
                    cut[e as usize] = true;
                }
                let steps = |a: u32| -> Vec<u32> {
                    (0..m)
                        .filter(|&e| !cut[e] && cap[e] > 0.0 && src[e] != dst[e])
                        .filter_map(|e| match dir {
                            Direction::Out => (src[e] == a).then_some(dst[e]),
                            Direction::In => (dst[e] == a).then_some(src[e]),
                            Direction::Both => (src[e] == a)
                                .then_some(dst[e])
                                .or((dst[e] == a).then_some(src[e])),
                        })
                        .collect()
                };
                for &s in &sources {
                    for a in steps(s) {
                        assert!(!targets.contains(&a), "round {round}: one hop survives");
                        if is_end(a) {
                            continue;
                        }
                        for b in steps(a) {
                            assert!(!targets.contains(&b), "round {round}: two hops survive");
                            if is_end(b) {
                                continue;
                            }
                            for c in steps(b) {
                                assert!(!targets.contains(&c), "round {round}: three survive");
                            }
                        }
                    }
                }
                let flows =
                    max_flow_edges_between(&t, None, Some(&cap), &sources, &targets, dir, Some(3))
                        .unwrap();
                assert_eq!(flows.value, got.value);
                let mut balance = vec![0.0f64; n];
                let mut seen = std::collections::HashSet::new();
                for i in 0..flows.edge.len() {
                    assert!(flows.flow[i] > 0.0 && flows.flow[i] <= flows.capacity[i]);
                    assert!(seen.insert(flows.edge[i]), "a row listed twice");
                    balance[flows.src[i] as usize] -= flows.flow[i];
                    balance[flows.dst[i] as usize] += flows.flow[i];
                }
                for (v, b) in balance.iter().enumerate().take(7).skip(2) {
                    assert_eq!(*b, 0.0, "round {round} {dir:?} node {v}");
                }
                assert_eq!(balance[7] + balance[8], got.value, "round {round} {dir:?}");
            }
        }
    }

    #[test]
    fn hop_limits() {
        // 0 -> 1 -> 2 -> 3 and 0 -> 3 and 0 -> 4 -> 3, capacities 5, 5, 5, 2,
        // 3, 1.
        let t = Topology::build(5, vec![0, 1, 2, 0, 0, 4], vec![1, 2, 3, 3, 4, 3]);
        let cap = [5.0, 5.0, 5.0, 2.0, 3.0, 1.0];
        let f = |k| max_flow_between(&t, None, Some(&cap), &[0], &[3], Direction::Out, k);
        assert_eq!(f(None).unwrap().value, 8.0);
        assert_eq!(f(Some(1)).unwrap().value, 2.0);
        // Through 4, the lighter side is 4 -> 3.
        let two = f(Some(2)).unwrap();
        assert_eq!(two.value, 3.0);
        assert_eq!(two.edge, vec![3, 5]);
        // Two stops: 0 -> 1 -> 2 -> 3 too.
        let three = f(Some(3)).unwrap();
        assert_eq!(three.value, 8.0);
        // Five nodes: four edges is any length.
        assert_eq!(f(Some(4)), f(None));
        assert_eq!(f(Some(0)).unwrap().value, 0.0);
        let edges =
            max_flow_edges_between(&t, None, Some(&cap), &[0], &[3], Direction::Out, Some(2))
                .unwrap();
        assert_eq!(edges.edge, vec![3, 4, 5]);
        assert_eq!(edges.flow, vec![2.0, 1.0, 1.0]);
        // An unbounded direct edge, or an unbounded path through a node.
        let inf = [5.0, 5.0, 5.0, f64::INFINITY, 3.0, 1.0];
        assert_eq!(
            max_flow_between(&t, None, Some(&inf), &[0], &[3], Direction::Out, Some(1)),
            Err(FlowError::Unbounded)
        );
        let inf = [5.0, 5.0, 5.0, 2.0, f64::INFINITY, f64::INFINITY];
        assert_eq!(
            max_flow_between(&t, None, Some(&inf), &[0], &[3], Direction::Out, Some(2)),
            Err(FlowError::Unbounded)
        );
    }
}
