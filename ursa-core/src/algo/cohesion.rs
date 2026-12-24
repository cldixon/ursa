//! Cohesion of the edges (URSA-187): how many triangles each edge is in, its
//! support, and the densest k-truss it belongs to, its truss number.
//!
//! Both read the simple undirected graph, as `triangle_count` and
//! `core_number` do: one edge per pair of distinct nodes joined by a kept row
//! either way, self-loops dropped. They return one entry per such edge, named
//! as [`super::bridges`] and [`super::undirected_edge_rows`] name it: by the
//! first row (the smallest edge id) joining the pair, in that row's direction,
//! in edge order.
//!
//! **Support** is counted over the degree-ordered lists of the triangle count
//! (see [`super::per_node_triangles`]): each edge is one entry of one list, at
//! its end of lower degree, each triangle is found once, as an entry two of
//! the lists share, and credits its three edges. The oriented lists are at most
//! `O(√m)` long, so this is `O(m^1.5)` where intersecting the full adjacency of
//! every edge's ends would read a hub's list once per neighbour.
//!
//! **Truss numbers.** The k-truss is the largest subgraph in which every edge
//! is in at least `k - 2` triangles of the subgraph (Cohen 2008); an edge's
//! truss number is the largest `k` whose k-truss holds it, 2 for an edge in no
//! triangle. This is the peeling of Wang and Cheng ("Truss Decomposition in
//! Massive Networks", 2012): the edges of least support are removed first, and
//! each triangle that goes with one lowers the support of its two other edges
//! (never below the support being peeled). It is to edges and triangles what
//! [`super::core_number`] is to nodes and edges. As in Kabir and Madduri's
//! PKT ("Shared-memory Graph Truss Decomposition", 2017), every edge of the
//! support being peeled goes at once, in parallel, then those that brings down
//! to it, and so on, a round at a time ([`Round`]). The triangles of a removed
//! edge are found from its end with the shorter list, looked up in the marked
//! list of the other, and the lists are rewritten without the edges gone each
//! time half of them are ([`Live`]).
//!
//! Both are properties of the graph: neither depends on the thread count or on
//! the order edges of equal support are taken in.

use std::ops::Range;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;

use super::triangle::{common, Forward};
use crate::blocks::{for_each_task, Blocks};
use crate::parallel::*;
use crate::topology::{EdgeMask, Topology};

/// A count per undirected edge, as parallel vectors in edge order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EdgeCounts {
    /// The ends of the edge's first row, as that row stores them.
    pub src: Vec<u32>,
    pub dst: Vec<u32>,
    /// That row.
    pub edge: Vec<u32>,
    pub count: Vec<u32>,
}

/// The number of triangles each undirected edge of `topo` is in, over the
/// edges `mask` keeps: the common neighbours of its ends.
pub fn edge_support(topo: &Topology, mask: Option<&EdgeMask>) -> EdgeCounts {
    let fwd = lists(topo, mask);
    let support = support(&fwd);
    edge_counts(topo, mask, &fwd, &support)
}

/// The truss number of each undirected edge of `topo` over the edges `mask`
/// keeps: the largest `k` such that the edge is in the k-truss, at least 2.
pub fn truss_number(topo: &Topology, mask: Option<&EdgeMask>) -> EdgeCounts {
    let fwd = lists(topo, mask);
    let mut truss = peel(&fwd, support(&fwd));
    truss.iter_mut().for_each(|t| *t += 2);
    edge_counts(topo, mask, &fwd, &truss)
}

/// The oriented lists with every edge in one: a slot of `lists` is an edge.
fn lists(topo: &Topology, mask: Option<&EdgeMask>) -> Forward {
    Forward::gather(topo, mask, &topo.edge_ends(mask), 1)
}

/// How many nodes, consecutive in rank, one task counts.
const BLOCK: usize = 256;

/// A list at least this long is marked in the thread's table while its node
/// is the lowest corner, and the lists it meets are looked up there.
const MARK_MIN: usize = 16;

/// A list this many times longer than those it is to meet is searched for
/// their entries, not read through.
const MARK_RATIO: usize = 8;

/// `hit(i, mark[list[i]])` for every entry of `list` whose mark is not 0, in
/// order, until it returns false.
///
/// Which entries are marked cannot be foreseen, so a branch on each would be
/// mispredicted about as often as one is. They are gathered first, without a
/// branch, a stretch of the list at a time.
#[inline]
fn marked(list: &[u32], mark: &[u32], mut hit: impl FnMut(usize, u32) -> bool) {
    const STRETCH: usize = 256;
    let mut found = [0u8; STRETCH];
    for (at, stretch) in list.chunks(STRETCH).enumerate() {
        let mut n = 0;
        for (i, &w) in stretch.iter().enumerate() {
            // `n <= i`, which is under `STRETCH`.
            found[n % STRETCH] = i as u8;
            n += usize::from(mark[w as usize] != 0);
        }
        for &i in &found[..n] {
            let i = usize::from(i);
            if !hit(at * STRETCH + i, mark[stretch[i] as usize]) {
                return;
            }
        }
    }
}

/// The triangles each edge (slot of `fwd.lists`) is in. An edge is in at most
/// one per other node, so a `u32` holds the count.
fn support(fwd: &Forward) -> Vec<u32> {
    let n = fwd.order.len();
    let support: Vec<AtomicU32> = (0..fwd.lists.len()).map(|_| AtomicU32::new(0)).collect();
    // The working memory of one task: what the triangles of one lowest corner
    // add to its own edges, so that only the edge across from it is written
    // once per triangle; and per node, its place in the list marked, plus
    // one, or 0.
    let pool = Mutex::new(Vec::<(Vec<u32>, Vec<u32>)>::new());
    (0..n.div_ceil(BLOCK)).into_par_iter().for_each(|b| {
        let (mut own, mut place) = pool.lock().unwrap().pop().unwrap_or_default();
        for u in b * BLOCK..((b + 1) * BLOCK).min(n) {
            let nu = fwd.list(u as u32);
            if nu.len() < 2 {
                continue;
            }
            own.clear();
            own.resize(nu.len(), 0);
            let mark = nu.len() >= MARK_MIN;
            if mark {
                place.resize(n, 0);
                for (i, &w) in nu.iter().enumerate() {
                    place[w as usize] = i as u32 + 1;
                }
            }
            for (k, &v) in nu.iter().enumerate() {
                // A common entry w closes the triangle {u, v, w}: the edges
                // are u's slots of v and w, and v's slot of w.
                let of_v = fwd.offsets[v as usize] as usize..fwd.offsets[v as usize + 1] as usize;
                let (above, nv, across) = (&nu[k + 1..], &fwd.lists[of_v.clone()], &support[of_v]);
                let mut found = 0;
                if mark && nv.len() < MARK_RATIO * above.len() {
                    marked(nv, &place, |j, p| {
                        own[p as usize - 1] += 1;
                        found += 1;
                        across[j].fetch_add(1, Relaxed);
                        true
                    });
                } else {
                    common(above, nv, |i, j| {
                        own[k + 1 + i] += 1;
                        found += 1;
                        across[j].fetch_add(1, Relaxed);
                        true
                    });
                }
                own[k] += found;
            }
            if mark {
                for &w in nu {
                    place[w as usize] = 0;
                }
            }
            let start = fwd.offsets[u] as usize;
            for (s, &c) in support[start..].iter().zip(&own) {
                if c > 0 {
                    s.fetch_add(c, Relaxed);
                }
            }
        }
        pool.lock().unwrap().push((own, place));
    });
    support.into_iter().map(AtomicU32::into_inner).collect()
}

/// The edges being peeled, as every node's neighbours, by rank, each with the
/// number of its edge.
///
/// The edges are numbered by their higher end, then by their lower, so the
/// edges in number order are grouped by their higher end, and the lower end of
/// one is found in the list of the higher.
struct Live {
    offsets: Vec<u64>,
    /// Ascending within a node.
    neighbor: Vec<u32>,
    edge: Vec<u32>,
    /// The edges with the higher end `b` are `first[b]..first[b + 1]`, in the
    /// order of the neighbours below `b`, which come first in its list.
    first: Vec<u32>,
    /// The slot of each edge in the oriented lists.
    slot: Vec<u32>,
}

/// Not the number of an edge.
const NONE: u32 = u32::MAX;

impl Live {
    /// The edges of `fwd` in a triangle at all.
    fn new(fwd: &Forward, support: &[u32]) -> Live {
        let n = fwd.order.len();
        let kept = |u: usize| {
            let at = fwd.offsets[u] as usize..fwd.offsets[u + 1] as usize;
            at.filter(|&s| support[s] > 0)
        };
        let mut offsets = vec![0u64; n + 1];
        let mut first = vec![0u32; n + 1];
        for u in 0..n {
            for s in kept(u) {
                let w = fwd.lists[s] as usize;
                offsets[u + 1] += 1;
                offsets[w + 1] += 1;
                first[w + 1] += 1;
            }
        }
        for u in 0..n {
            offsets[u + 1] += offsets[u];
            first[u + 1] += first[u];
        }
        let m = first[n] as usize;
        let mut next = offsets[..n].to_vec();
        let (mut neighbor, mut edge) = (vec![0u32; 2 * m], vec![0u32; 2 * m]);
        let mut slot = vec![0u32; m];
        // In rank order, a node has got every neighbour below it before its
        // own list, the neighbours above it, is added: ascending.
        for u in 0..n {
            for s in kept(u) {
                let w = fwd.lists[s] as usize;
                let e = first[w] + (next[w] - offsets[w]) as u32;
                slot[e as usize] = s as u32;
                for (at, near) in [(u, w), (w, u)] {
                    let i = next[at] as usize;
                    neighbor[i] = near as u32;
                    edge[i] = e;
                    next[at] += 1;
                }
            }
        }
        Live {
            offsets,
            neighbor,
            edge,
            first,
            slot,
        }
    }

    fn of(&self, u: u32) -> (&[u32], &[u32]) {
        let at = self.offsets[u as usize] as usize..self.offsets[u as usize + 1] as usize;
        (&self.neighbor[at.clone()], &self.edge[at])
    }

    /// Drops the edges `gone` holds for and numbers the others afresh, in the
    /// same order: the new number of each old one, or [`NONE`].
    fn drop_edges(&mut self, gone: impl Fn(usize) -> bool) -> Vec<u32> {
        let mut number = vec![NONE; self.slot.len()];
        let mut kept = 0u32;
        let mut e = 0usize;
        for end in &mut self.first {
            while e < *end as usize {
                if !gone(e) {
                    number[e] = kept;
                    self.slot[kept as usize] = self.slot[e];
                    kept += 1;
                }
                e += 1;
            }
            *end = kept;
        }
        self.slot.truncate(kept as usize);
        self.slot.shrink_to_fit();
        let (mut read, mut write) = (0usize, 0usize);
        for end in &mut self.offsets {
            while read < *end as usize {
                let e = number[self.edge[read] as usize];
                if e != NONE {
                    self.neighbor[write] = self.neighbor[read];
                    self.edge[write] = e;
                    write += 1;
                }
                read += 1;
            }
            *end = write as u64;
        }
        for column in [&mut self.neighbor, &mut self.edge] {
            column.truncate(write);
            column.shrink_to_fit();
        }
        number
    }
}

/// Where an edge is in the peeling. It changes between rounds only.
#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Left,
    /// Removed by the round being run.
    Going,
    Gone,
}

/// The fewest edges one task of a round removes.
const ROUND_BLOCK: usize = 64;

/// Each edge's support when it is peeled, its truss number less 2, from its
/// support in the whole graph.
fn peel(fwd: &Forward, support: Vec<u32>) -> Vec<u32> {
    let mut live = Live::new(fwd, &support);
    // The triangles each edge is in with no edge gone; `NONE` once it is gone
    // itself. An edge in no triangle at all is not in `live`, its number is 0.
    let mut left: Vec<AtomicU32> = (live.slot.iter())
        .map(|&s| AtomicU32::new(support[s as usize]))
        .collect();
    let mut state = vec![State::Left; left.len()];
    let mut n_left = left.len();
    let mut level = support;
    let marks = Mutex::new(Vec::<Vec<u32>>::new());
    while n_left > 0 {
        // The edges of least support, and that support.
        let (k, mut round) = least(&left);
        while !round.is_empty() {
            for &e in &round {
                state[e as usize] = State::Going;
            }
            let part = Round {
                live: &live,
                left: &left,
                state: &state,
                k,
            };
            let mut next = if round.len() < 2 * ROUND_BLOCK {
                part.remove(&round, &marks)
            } else {
                let block = ROUND_BLOCK.max(round.len() / (16 * current_num_threads()));
                let parts: Vec<Vec<u32>> = (round.par_chunks(block))
                    .map(|edges| part.remove(edges, &marks))
                    .collect();
                parts.concat()
            };
            for &e in &round {
                state[e as usize] = State::Gone;
                *left[e as usize].get_mut() = NONE;
                level[live.slot[e as usize] as usize] = k;
            }
            n_left -= round.len();
            // Half the edges gone: the lists without them, so that reading
            // them all is paid for by the edges that went.
            if n_left < left.len() / 2 {
                let number = live.drop_edges(|e| state[e] == State::Gone);
                let mut kept = 0;
                for (e, &to) in number.iter().enumerate() {
                    if to != NONE {
                        *left[to as usize].get_mut() = *left[e].get_mut();
                        kept += 1;
                    }
                }
                left.truncate(kept);
                left.shrink_to_fit();
                state.clear();
                state.resize(kept, State::Left);
                state.shrink_to_fit();
                next.iter_mut().for_each(|e| *e = number[*e as usize]);
            }
            // In number order the edges of one higher end are together.
            #[cfg(feature = "rayon")]
            next.par_sort_unstable();
            #[cfg(not(feature = "rayon"))]
            next.sort_unstable();
            round = next;
        }
    }
    level
}

/// The least of `left` and the edges that have it, ascending.
fn least(left: &[AtomicU32]) -> (u32, Vec<u32>) {
    let parts = Blocks::new(left.len(), |_| 0).map(|edges| {
        let (mut least, mut at) = (NONE, Vec::new());
        for e in edges {
            let s = left[e].load(Relaxed);
            if s < least {
                least = s;
                at.clear();
            }
            if s == least && s != NONE {
                at.push(e as u32);
            }
        }
        (least, at)
    });
    let least = parts.iter().map(|p| p.0).min().unwrap_or(NONE);
    let at = parts.into_iter().filter(|p| p.0 == least);
    (least, at.flat_map(|p| p.1).collect())
}

/// One round: the edges `Going` are removed at once, all of them of support
/// `k` or, lowered by the round before, less.
struct Round<'a> {
    live: &'a Live,
    left: &'a [AtomicU32],
    state: &'a [State],
    k: u32,
}

impl Round<'_> {
    /// Removes `edges`, a part of the round, ascending: the edges it brings
    /// down to support `k`, which go in the next round.
    fn remove(&self, edges: &[u32], marks: &Mutex<Vec<Vec<u32>>>) -> Vec<u32> {
        let live = self.live;
        let mut next = Vec::new();
        let table = marks.lock().unwrap().pop();
        // Per node, its edge to the one being read, plus one, or 0.
        let mut mark = table.unwrap_or_default();
        mark.resize(live.first.len(), 0);
        let mut rest = edges;
        while let Some(&e) = rest.first() {
            // Those with the same higher end.
            let b = live.first.partition_point(|&f| f <= e) - 1;
            let same = rest.partition_point(|&e| e < live.first[b + 1]);
            let (group, others) = rest.split_at(same);
            rest = others;
            let (near, near_edges) = live.of(b as u32);
            let low = |e: u32| near[(e - live.first[b]) as usize];
            let to_read: usize = group.iter().map(|&e| live.of(low(e)).0.len()).sum();
            let look_up = near.len() < MARK_RATIO * to_read;
            if look_up {
                for (&w, &f) in near.iter().zip(near_edges) {
                    if self.state[f as usize] != State::Gone {
                        mark[w as usize] = f + 1;
                    }
                }
            }
            for &e in group {
                let mut todo = self.left[e as usize].load(Relaxed);
                if todo == 0 {
                    continue;
                }
                let (of_low, low_edges) = live.of(low(e));
                if look_up && of_low.len() < MARK_RATIO * near.len() {
                    marked(of_low, &mark, |i, g| {
                        if self.triangle(e, low_edges[i], g - 1, &mut next) {
                            todo -= 1;
                        }
                        todo > 0
                    });
                } else {
                    common(of_low, near, |i, j| {
                        if self.triangle(e, low_edges[i], near_edges[j], &mut next) {
                            todo -= 1;
                        }
                        todo > 0
                    });
                }
            }
            if look_up {
                for &w in near {
                    mark[w as usize] = 0;
                }
            }
        }
        marks.lock().unwrap().push(mark);
        next
    }

    /// The triangle of `e`, going, and `f` and `g` goes too, if it is still
    /// there: its edges that stay are in one less. The lowest of its edges
    /// that go does this, so it is done once.
    #[inline]
    fn triangle(&self, e: u32, f: u32, g: u32, next: &mut Vec<u32>) -> bool {
        let (of_f, of_g) = (self.state[f as usize], self.state[g as usize]);
        if of_f == State::Gone || of_g == State::Gone {
            return false;
        }
        let first = (of_f == State::Left || e < f) && (of_g == State::Left || e < g);
        if first {
            for (f, state) in [(f, of_f), (g, of_g)] {
                // Each edge passes `k + 1` once, whichever thread takes it.
                if state == State::Left && self.left[f as usize].fetch_sub(1, Relaxed) == self.k + 1
                {
                    next.push(f);
                }
            }
        }
        true
    }
}

/// The rows of a count per slot of `fwd`, gathered from the same `topo` and
/// `mask`: each edge under its first row, in edge order.
fn edge_counts(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    fwd: &Forward,
    count: &[u32],
) -> EdgeCounts {
    let mut rank = vec![0u32; topo.n_nodes()];
    for (r, &v) in fwd.order.iter().enumerate() {
        rank[v as usize] = r as u32;
    }
    // Per slot, the first row joining its ends, doubled, plus one if that row
    // runs from the higher-ranked end.
    let first: Vec<AtomicU64> = (0..count.len()).map(|_| AtomicU64::new(u64::MAX)).collect();
    let out = topo.out();
    if topo.n_nodes() > 0 {
        // Built once here, not on first read inside the parallel pass.
        let _ = out.edge_ids(0);
    }
    Blocks::of_offsets(&out.offsets).for_each(|nodes| {
        for u in nodes {
            out.for_each_neighbor_row(u as u32, |v, e| {
                if u as u32 == v || !mask.is_none_or(|m| m.keep(e)) {
                    return;
                }
                let (a, b) = (rank[u], rank[v as usize]);
                let i = fwd
                    .list(a.min(b))
                    .binary_search(&a.max(b))
                    .expect("a kept row's pair is in the lists");
                let row = u64::from(e) << 1 | u64::from(a > b);
                first[fwd.offsets[a.min(b) as usize] as usize + i].fetch_min(row, Relaxed);
            });
        }
    });
    drop(rank);
    // The edges by first row, each as its lower end and its slot: rows are
    // distinct, so each has one place.
    let at: Vec<AtomicU64> = (0..topo.n_edges())
        .map(|_| AtomicU64::new(u64::MAX))
        .collect();
    Blocks::of_offsets(&fwd.offsets).for_each(|ranks| {
        for low in ranks {
            for s in fwd.offsets[low]..fwd.offsets[low + 1] {
                let row = first[s as usize].load(Relaxed) >> 1;
                at[row as usize].store((low as u64) << 32 | s, Relaxed);
            }
        }
    });
    let blocks = Blocks::new(at.len(), |_| 0);
    let edges = |rows: Range<usize>| {
        rows.map(|e| (e, at[e].load(Relaxed)))
            .filter(|&(_, x)| x != u64::MAX)
    };
    let sizes = blocks.map(|rows| edges(rows).count());
    let column = || vec![0u32; count.len()];
    let mut rows = EdgeCounts {
        src: column(),
        dst: column(),
        edge: column(),
        count: column(),
    };
    // Each block's part of the columns.
    let mut parts = Vec::with_capacity(sizes.len());
    let mut rest = [
        &mut rows.src[..],
        &mut rows.dst[..],
        &mut rows.edge[..],
        &mut rows.count[..],
    ];
    for (block, size) in blocks.ranges().zip(sizes) {
        let part = rest.map(|column| column.split_at_mut(size));
        let [a, b, c, d] = part;
        parts.push((block, [a.0, b.0, c.0, d.0]));
        rest = [a.1, b.1, c.1, d.1];
    }
    for_each_task(parts, |(block, [src, dst, edge, counts])| {
        for (i, (e, x)) in edges(block).enumerate() {
            let (low, s) = ((x >> 32) as usize, x as u32 as usize);
            let ends = (fwd.order[low], fwd.order[fwd.lists[s] as usize]);
            let reversed = first[s].load(Relaxed) & 1 == 1;
            (src[i], dst[i]) = if reversed { (ends.1, ends.0) } else { ends };
            (edge[i], counts[i]) = (e as u32, count[s]);
        }
    });
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    type Pairs = BTreeMap<(u32, u32), (u32, u32, u32)>;

    /// Each unordered pair of `rows` with its first row, by the definition.
    fn pairs(t: &Topology, mask: Option<&EdgeMask>) -> Pairs {
        let mut rows = Vec::new();
        for u in 0..t.n_nodes() as u32 {
            t.out().for_each_neighbor_row(u, |v, e| {
                if u != v && mask.is_none_or(|m| m.keep(e)) {
                    rows.push((e, u, v));
                }
            });
        }
        rows.sort_unstable();
        let mut found = Pairs::new();
        for (e, u, v) in rows {
            found.entry((u.min(v), u.max(v))).or_insert((e, u, v));
        }
        found
    }

    fn supports(edges: &BTreeSet<(u32, u32)>, n: usize) -> BTreeMap<(u32, u32), u32> {
        let mut near = vec![BTreeSet::new(); n];
        for &(a, b) in edges {
            near[a as usize].insert(b);
            near[b as usize].insert(a);
        }
        edges
            .iter()
            .map(|&(a, b)| {
                let shared = near[a as usize].intersection(&near[b as usize]).count();
                ((a, b), shared as u32)
            })
            .collect()
    }

    /// Truss numbers by the definition: for each k, strip the edges in fewer
    /// than k - 2 triangles until none is.
    fn trusses(edges: &BTreeSet<(u32, u32)>, n: usize) -> BTreeMap<(u32, u32), u32> {
        let mut left = edges.clone();
        let mut truss = BTreeMap::new();
        for k in 3.. {
            loop {
                let weak: Vec<_> = supports(&left, n)
                    .into_iter()
                    .filter(|&(_, s)| s < k - 2)
                    .collect();
                if weak.is_empty() {
                    break;
                }
                for (e, _) in weak {
                    left.remove(&e);
                    truss.insert(e, k - 1);
                }
            }
            if left.is_empty() {
                break;
            }
        }
        truss
    }

    fn rows(pairs: &Pairs, count: &BTreeMap<(u32, u32), u32>) -> EdgeCounts {
        let mut all: Vec<_> = pairs.iter().map(|(p, &row)| (row, count[p])).collect();
        all.sort_unstable();
        let mut out = EdgeCounts::default();
        for ((e, u, v), c) in all {
            out.edge.push(e);
            out.src.push(u);
            out.dst.push(v);
            out.count.push(c);
        }
        out
    }

    #[test]
    fn are_the_definitions_on_random_multigraphs() {
        for (t, mask) in crate::topology::tests::undirected_cases() {
            // The largest is slow to strip by the definition.
            let small = t.n_nodes() < 1000;
            for mask in [None, Some(&mask)] {
                let pairs = pairs(&t, mask);
                let edges: BTreeSet<_> = pairs.keys().copied().collect();
                let want = rows(&pairs, &supports(&edges, t.n_nodes()));
                assert_eq!(edge_support(&t, mask), want, "{} nodes", t.n_nodes());
                if small {
                    let want = rows(&pairs, &trusses(&edges, t.n_nodes()));
                    assert_eq!(truss_number(&t, mask), want, "{} nodes", t.n_nodes());
                }
            }
        }
    }

    /// Dense blocks of different sizes that overlap, so truss numbers spread
    /// and lists of very different lengths meet.
    #[test]
    fn trusses_of_overlapping_blocks() {
        let (mut src, mut dst) = (Vec::new(), Vec::new());
        for (from, size, skip) in [(0u32, 12u32, 13), (8, 20, 3), (25, 7, 50), (30, 40, 2)] {
            for a in 0..size {
                for b in a + 1..size {
                    if (a * 5 + b * 3) % skip != 1 {
                        src.push(from + b);
                        dst.push(from + a);
                    }
                }
            }
        }
        // A hub on every node.
        for v in 0..70 {
            src.push(70);
            dst.push(v);
        }
        let t = Topology::build(71, src, dst);
        let pairs = pairs(&t, None);
        let edges: BTreeSet<_> = pairs.keys().copied().collect();
        let want = trusses(&edges, 71);
        assert!(want.values().collect::<BTreeSet<_>>().len() > 4);
        assert_eq!(truss_number(&t, None), rows(&pairs, &want));
    }

    #[test]
    fn no_edges() {
        for t in [
            Topology::build(0, vec![], vec![]),
            Topology::build(3, vec![1, 1], vec![1, 1]),
        ] {
            assert_eq!(edge_support(&t, None), EdgeCounts::default());
            assert_eq!(truss_number(&t, None), EdgeCounts::default());
        }
    }

    #[cfg(feature = "rayon")]
    #[test]
    fn the_same_on_any_thread_count() {
        for (t, mask) in crate::topology::tests::undirected_cases() {
            let run = |threads| {
                rayon::ThreadPoolBuilder::new()
                    .num_threads(threads)
                    .build()
                    .unwrap()
                    .install(|| (edge_support(&t, Some(&mask)), truss_number(&t, None)))
            };
            assert_eq!(run(1), run(4));
        }
    }
}
