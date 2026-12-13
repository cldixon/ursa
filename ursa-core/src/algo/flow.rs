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
}

impl Residual {
    /// The residual graph of `rows` (tail, head, forward capacity, backward
    /// capacity), in order.
    fn new(n: usize, rows: &[(u32, u32, f64, f64)]) -> Residual {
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
    }
    let mut residual = Residual::new(n, &arcs);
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
    let mut flow = MaxFlow::default();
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
            flow.src.push(u);
            flow.dst.push(v);
            flow.edge.push(e as u32);
            flow.capacity.push(c);
            flow.value += c;
        }
    }
    flow.source_side = source_side;
    Ok(flow)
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
}
