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
}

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
struct Residual {
    /// Per node, its arcs' range in `order`.
    offsets: Vec<usize>,
    /// Arc ids grouped by tail, in the order they were added.
    order: Vec<u32>,
    head: Vec<u32>,
    cap: Vec<f64>,
    /// Per pair `i`, the net flow sent along arc `2i` (minus that along
    /// `2i + 1`), when it is kept (`max_flow_edges` with `Both`, whose arcs
    /// both start with the capacity, possibly infinite); empty otherwise.
    net: Vec<f64>,
}

impl Residual {
    /// The residual graph of `rows` (tail, head, forward capacity, backward
    /// capacity), in order.
    fn new(n: usize, rows: &[(u32, u32, f64, f64)], track_net: bool) -> Residual {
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
    fn levels(&self, s: u32, keep: impl Fn(f64) -> bool) -> Vec<i32> {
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
    fn reaching(&self, t: u32) -> Vec<bool> {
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
    fn blocking_flow(&mut self, s: u32, t: u32, level: &mut [i32]) {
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
    solve(topo, mask, capacity, source, target, direction, false).map(|s| s.cut)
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
    let solved = solve(topo, mask, capacity, source, target, direction, true)?;
    let Solved {
        arcs,
        arc_edge,
        residual,
        cut,
    } = solved;
    // Each pair's flow, as a row from the node it leaves to the one it enters.
    let (mut tail, mut head, mut flow) = (Vec::new(), Vec::new(), Vec::new());
    let mut pair = Vec::new();
    for (i, &(u, v, c, _)) in arcs.iter().enumerate() {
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

fn solve(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    capacity: Option<&[f64]>,
    source: u32,
    target: u32,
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
    if source == target {
        return Err(FlowError::SameNode);
    }
    let n = topo.n_nodes();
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
    let track_net = edge_flows && direction == Direction::Both;
    let mut residual = Residual::new(n, &arcs, track_net);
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

/// Cancel every cycle of a flow: rows `tail[k] -> head[k]` carrying
/// `flow[k]`. A depth-first search keeps the walk it is on; a row back to a
/// node on the walk closes a cycle, whose least flow is taken off every row
/// round it, which empties that row exactly, and the search backs up to the
/// emptied row's tail. A node whose rows are all done cannot be on a cycle
/// any more, as flows only shrink. At most one cancellation per row, so
/// O(n m) at worst and about linear in practice; iterative, in node and row
/// order, so the result is the same on every run. Conservation is kept:
/// a cycle takes as much into each of its nodes as out of it.
fn cancel_cycles(n: usize, tail: &[u32], head: &[u32], flow: &mut [f64]) {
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
}
