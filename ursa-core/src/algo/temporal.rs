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

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::topology::{Direction, EdgeMask, Topology};

/// The window and the waits of a search.
#[derive(Clone, Copy)]
pub struct Timetable<T, R> {
    /// The departure and the arrival of an edge row.
    pub times: T,
    /// The first time an edge may depart from a node reached at a time.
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
    T: Fn(u32) -> (i64, i64),
    R: Fn(i64) -> i64,
{
    let mut out = Arrivals::default();
    search(topo, mask, sources, dir, table, |s, v| {
        let before = s.parent[v as usize] - 1;
        out.node.push(v);
        out.arrival.push(s.arrival[v as usize]);
        out.hops.push(s.hops[v as usize]);
        out.predecessor.push(Some(before).filter(|&p| p != v));
        true
    });
    out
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
