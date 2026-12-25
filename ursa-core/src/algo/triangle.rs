//! Triangle count — adjacency-intersection kernel.
//!
//! Treats edges as undirected: over the symmetric, deduplicated, *sorted*
//! adjacency (out ∪ in neighbours, self-loops removed), it counts for each node
//! the triangles via sorted-list intersection — a triangle through `u` is
//! exactly an edge between two of `u`'s neighbours. That adjacency is read when
//! it is cached on the topology; otherwise only the oriented lists the count
//! reads are built, straight from the out-adjacency (URSA-43, see
//! [`triangles_and_degrees`]).
//!
//! `result[u]` is the number of triangles containing node `u` (so each triangle
//! contributes to three entries; the whole-graph triangle total is `sum / 3`).
//! Parallelised over vertices with Rayon. Duplicate `(src, dst)` rows and
//! self-loops do not inflate counts (they are deduped / dropped when building the
//! undirected adjacency).
//!
//! The count uses the GAP-canonical degree ordering (`tc.cc`): edges are
//! oriented toward the higher-degree endpoint and only those "upward" lists are
//! intersected, so each triangle is found once (see [`per_node_triangles`]).
//! The lists are stored by rank in that ordering, a long list is intersected
//! through a per-thread position table, and each node's credits are added once
//! per list, not once per triangle (#420).
//!
//! The counts are `u64`: a hub of a large graph can be in more than `u32::MAX`
//! triangles (URSA-68). What stays `u32` inside the pass is argued where it is
//! declared (`Scratch::credit`).

use crate::blocks::Blocks;
use crate::parallel::*;

use crate::topology::{EdgeMask, Topology, UndirectedCsr};

/// The undirected adjacency a triangle-family kernel runs over: the topology's
/// cached full view, or a per-subgraph masked one built for this call.
///
/// Exposed (with [`undirected_view`]) so a caller running *both* triangle-family
/// kernels over the same graph can resolve the view once and hand it to each,
/// rather than each kernel resolving its own. Under a mask that matters twice
/// over: the masked view is rebuilt per call, never cached on the topology.
pub enum UndirectedView<'a> {
    /// The topology's cached full undirected adjacency (no mask).
    Cached(&'a UndirectedCsr),
    /// A per-subgraph view, built for one mask and owned by this value.
    Masked(UndirectedCsr),
}

impl UndirectedView<'_> {
    #[inline]
    pub fn get(&self) -> &UndirectedCsr {
        match self {
            UndirectedView::Cached(adj) => adj,
            UndirectedView::Masked(adj) => adj,
        }
    }
}

/// Resolve the undirected adjacency for `mask` — the topology's cached view when
/// unmasked, a freshly built subgraph view otherwise.
pub fn undirected_view<'a>(topo: &'a Topology, mask: Option<&EdgeMask>) -> UndirectedView<'a> {
    match mask {
        None => UndirectedView::Cached(topo.undirected()),
        Some(m) => UndirectedView::Masked(topo.undirected_masked(m)),
    }
}

/// Per-node triangle count over a resolved undirected adjacency.
///
/// Public so a caller that also wants the clustering coefficient can compute the
/// (expensive) intersection pass once and pass the counts to
/// [`super::clustering_from_triangles`]; `triangle_count` is the one-shot form.
///
/// Uses the degree-ordered *forward* algorithm: each undirected edge is oriented
/// from its lower-ranked to its higher-ranked endpoint, ranked by `(degree, id)`,
/// and each triangle is found exactly once, at its lowest-ranked corner `u`, as a
/// common entry of the oriented lists of `u` and of its middle corner `v`.
/// Orienting toward the higher degree keeps every oriented list short (at most
/// `O(√m)`), so a hub's long adjacency is never re-scanned per neighbour, which
/// is what made the plain node-iterator quadratic in hub degree. Each found
/// triangle credits all three corners. The counts are integers and any total
/// order of the nodes finds the same triangles, so the result is the same in any
/// order and on any thread count.
///
/// The nodes are numbered by rank and the lists hold ranks, sorted
/// ([`Forward`]), so the corners above `v` in `u`'s list are the entries after
/// `v`, and only those are read (#420). A node of degree under 2 is in no
/// triangle and is no common neighbour of two nodes, so it has no rank and no
/// list: the pass runs over the other nodes only, and its working memory does
/// not grow with the nodes that have no edge (#326).
///
/// A count is a `u64`: a node of degree `d` is in up to `d(d - 1)/2` triangles,
/// which passes `u32::MAX` from a degree of 92,683 (URSA-68).
pub fn per_node_triangles(adj: &UndirectedCsr) -> Vec<u64> {
    let n = adj.offsets.len().saturating_sub(1);
    count(Forward::build(adj), n)
}

/// Per-node triangle counts and undirected degrees over the edges `mask`
/// keeps: the counts of [`per_node_triangles`] over [`undirected_view`], and
/// the degrees of that view, without building the view when it is not
/// already cached on `topo` (URSA-43).
///
/// The view holds a slot for each end of each undirected edge, and with the
/// transpose it took to build, it was most of the peak of the triangle
/// kernels. Here the oriented lists are gathered straight from the
/// out-adjacency instead, holding one slot per edge at their peak
/// ([`Topology::gather_lists`]), and nothing is left cached on `topo`.
///
/// The nodes are ranked by their edge ends ([`Topology::edge_ends`]), which
/// one pass counts, not by their undirected degrees, which took a gather of
/// their own: the triangles found are the same in any order, and the ends
/// order the nodes about as the degrees do, a reciprocated edge counting
/// twice. Every node with an end is ranked, so every undirected edge is in
/// a list, once, and a node's degree is its list's length and the lists it
/// is in ([`Forward::degrees`]). The counts and the degrees are the ones
/// of the view.
pub fn triangles_and_degrees(topo: &Topology, mask: Option<&EdgeMask>) -> (Vec<u64>, Vec<u32>) {
    let n = topo.n_nodes();
    if let (None, Some(adj)) = (mask, topo.undirected_if_built()) {
        let degree = (0..n as u32).map(|u| adj.degree(u) as u32).collect();
        return (per_node_triangles(adj), degree);
    }
    let ends = topo.edge_ends(mask);
    let fwd = Forward::gather(topo, mask, &ends, 1);
    drop(ends);
    let degree = fwd.degrees(n);
    (count(fwd, n), degree)
}

/// The per-node triangle counts of [`triangles_and_degrees`], without the
/// degrees: only the nodes with two ends or more are ranked, as a node
/// with fewer has fewer than two neighbours and is in no triangle.
pub fn triangles_only(topo: &Topology, mask: Option<&EdgeMask>) -> Vec<u64> {
    let n = topo.n_nodes();
    if let (None, Some(adj)) = (mask, topo.undirected_if_built()) {
        return per_node_triangles(adj);
    }
    let ends = topo.edge_ends(mask);
    let fwd = Forward::gather(topo, mask, &ends, 2);
    drop(ends);
    count(fwd, n)
}

/// The per-node triangle counts of the `n` nodes over the oriented lists
/// `fwd`, which are dropped as soon as the counting is done.
fn count(fwd: Forward, n: usize) -> Vec<u64> {
    use std::sync::atomic::AtomicU64;

    let n_ranked = fwd.order.len();
    // No list from here down is long enough to be marked, so the position
    // tables start at this rank.
    let base = (0..n_ranked)
        .find(|&u| fwd.list(u as u32).len() >= MARK_MIN)
        .unwrap_or(n_ranked);

    let counts: Vec<AtomicU64> = (0..n_ranked).map(|_| AtomicU64::new(0)).collect();
    // One scratch per block being counted, so at most one per thread.
    let pool = std::sync::Mutex::new(Vec::<Scratch>::new());
    (0..n_ranked.div_ceil(BLOCK)).into_par_iter().for_each(|b| {
        let mut scratch = pool.lock().unwrap().pop().unwrap_or_default();
        let Scratch { credit, pos } = &mut scratch;
        for u in b * BLOCK..((b + 1) * BLOCK).min(n_ranked) {
            let nu = fwd.list(u as u32);
            // The lowest corner of a triangle has the two others in its list.
            if nu.len() < 2 {
                continue;
            }
            // credit[i]: the triangles found here that have nu[i] as a corner.
            credit.clear();
            credit.resize(nu.len(), 0);
            let mark = nu.len() >= MARK_MIN;
            if mark {
                if pos.is_empty() {
                    pos.resize(n_ranked - base, 0);
                }
                for (i, &w) in nu.iter().enumerate() {
                    pos[w as usize - base] = i as u32 + 1;
                }
            }
            let last = nu[nu.len() - 1];
            // The triangles with u as their lowest corner: up to one per pair
            // of entries of its list, so it can pass `u32::MAX` where no single
            // `found_v` or credit can (see `Scratch::credit`).
            let mut found_u = 0u64;
            for k in 0..nu.len() - 1 {
                // A common entry w of the lists of u and v closes the triangle
                // {u, v, w}. The list of v holds ranks above v only, so w is
                // among the entries of u's list after v.
                let (above, nv) = (&nu[k + 1..], fwd.list(nu[k]));
                let found_v = if mark && nv.len() < MARK_RATIO * above.len() {
                    let mut found = 0u32;
                    for &w in nv {
                        if w > last {
                            break;
                        }
                        let p = pos[w as usize - base];
                        if p != 0 {
                            credit[p as usize - 1] += 1;
                            found += 1;
                        }
                    }
                    found
                } else {
                    intersect(above, nv, &mut credit[k + 1..])
                };
                credit[k] += found_v;
                found_u += u64::from(found_v);
            }
            if mark {
                for &w in nu {
                    pos[w as usize - base] = 0;
                }
            }
            // One add per corner, not one per triangle: the corners above u
            // are mostly hubs, which every thread would otherwise write to
            // all the time.
            add_corner(&counts, u, found_u, nu, credit);
        }
        pool.lock().unwrap().push(scratch);
    });

    let Forward { order, .. } = fwd;
    let mut result = vec![0u64; n];
    for (&v, c) in order.iter().zip(counts) {
        result[v as usize] = c.into_inner();
    }
    result
}

/// Adds what one lowest corner `u` found to the totals: `found_u` triangles to
/// `u` itself and `credit[i]` to `list[i]`, the corners above it.
///
/// The totals are where the counts of many lowest corners meet, so they are
/// `u64`: a node is the upper corner of triangles found at any number of lower
/// ones, and its total is bounded only by `d(d - 1)/2` for its degree `d`
/// (URSA-68). A `u64` total cannot wrap: node ids are `u32`, so `d < 2^32` and
/// `d(d - 1)/2 < 2^63`.
#[inline]
fn add_corner(
    counts: &[std::sync::atomic::AtomicU64],
    u: usize,
    found_u: u64,
    list: &[u32],
    credit: &[u32],
) {
    use std::sync::atomic::Ordering;
    if found_u > 0 {
        counts[u].fetch_add(found_u, Ordering::Relaxed);
        for (&w, &c) in list.iter().zip(credit) {
            if c > 0 {
                counts[w as usize].fetch_add(u64::from(c), Ordering::Relaxed);
            }
        }
    }
}

/// A list at least this long is marked in the thread's position table while its
/// node is the lowest corner, and the lists it meets are looked up in the table
/// instead of merged with it.
const MARK_MIN: usize = 32;

/// A list is looked up in the marks unless it is this many times longer than
/// what is left of the marked list; then the shorter is searched for in it.
const MARK_RATIO: usize = 4;

/// Of two sorted lists, one at least this many times longer than the other is
/// searched for the other's entries; closer lengths are merged.
const GALLOP_RATIO: usize = 8;

/// How many nodes, consecutive in rank, one task counts.
const BLOCK: usize = 256;

/// A thread's working memory for the counting pass.
#[derive(Default)]
struct Scratch {
    /// The triangles found at the current lowest corner, per entry of its list.
    ///
    /// A `u32` holds it. With `u` the lowest corner and `list` its list,
    /// `credit[i]` counts the triangles `{u, list[i], w}`, one per other entry
    /// `w` of the list at most, so it is under `list.len()`; and a list is
    /// distinct `u32` ranks, all above `u`'s, so it is shorter than `2^32`. The
    /// same holds for what one middle corner finds (`found_v`, the return of
    /// [`intersect`]): one triangle per entry after it at most. So the adds to
    /// a credit are plain adds, which a debug build checks. Their sum over the
    /// list is another matter: up to `len(len - 1)/2`, past `u32::MAX` for a
    /// list of 92,683, so `found_u` and the totals are `u64`.
    credit: Vec<u32>,
    /// For rank `base + i`, at index `i`: its position in the marked list plus
    /// one, or 0. All 0 between nodes. Empty until a list is first marked:
    /// 4 bytes per ranked node from `base` up, per thread.
    pos: Vec<u32>,
}

/// The oriented adjacency in rank order.
///
/// The nodes of degree 2 or more, ordered by `(degree, id)`, are numbered by
/// their place in that order, their rank. Each has the list of its neighbours
/// of higher rank, as ranks, ascending.
pub(super) struct Forward {
    /// The node of each rank.
    pub(super) order: Vec<u32>,
    /// The list of rank `r` is `lists[offsets[r]..offsets[r + 1]]`.
    pub(super) offsets: Vec<u64>,
    pub(super) lists: Vec<u32>,
}

/// The ranks of the `n` nodes of degree `degree(v)`: the nodes of degree
/// `min` or more ordered by `(degree, id)`, and `rank1[v]`, the rank of
/// node `v` plus one, or 0 when it has none.
pub(super) fn ranks(n: usize, min: usize, degree: impl Fn(u32) -> usize) -> (Vec<u32>, Vec<u32>) {
    // A counting sort by degree, stable, so nodes of equal degree stay in
    // id order.
    let mut start: Vec<usize> = Vec::new();
    for v in 0..n as u32 {
        let d = degree(v);
        if d >= min {
            if start.len() <= d {
                start.resize(d + 1, 0);
            }
            start[d] += 1;
        }
    }
    let mut n_ranked = 0;
    for s in &mut start {
        n_ranked += std::mem::replace(s, n_ranked);
    }
    let mut order = vec![0u32; n_ranked];
    let mut rank1 = vec![0u32; n];
    for v in 0..n as u32 {
        let d = degree(v);
        if d >= min {
            order[start[d]] = v;
            start[d] += 1;
            rank1[v as usize] = start[d] as u32;
        }
    }
    (order, rank1)
}

impl Forward {
    /// The oriented lists of the undirected adjacency `adj`.
    fn build(adj: &UndirectedCsr) -> Forward {
        Forward::ranked(adj).0
    }

    /// The oriented lists of `adj`, and each node's rank plus one, or 0 for a
    /// node of degree under 2, which has none.
    pub(super) fn ranked(adj: &UndirectedCsr) -> (Forward, Vec<u32>) {
        let n = adj.offsets.len().saturating_sub(1);
        let (order, rank1) = ranks(n, 2, |v| adj.degree(v));
        (Forward::oriented(adj, order, &rank1), rank1)
    }

    /// The oriented lists of `adj` under a ranking of the caller's: `order`
    /// the node of each rank, `rank1[v]` the rank of node `v` plus one, or 0
    /// for a node left out.
    pub(super) fn oriented(adj: &UndirectedCsr, order: Vec<u32>, rank1: &[u32]) -> Forward {
        let n_ranked = order.len();

        // The ranks above rank `r` among the neighbours of its node.
        let above = |r: u32| {
            adj.neighbors(order[r as usize])
                .iter()
                .map(|&v| rank1[v as usize])
                .filter(move |&r1| r1 > r + 1)
                .map(|r1| r1 - 1)
        };
        // Ranks that go up by degree have the heavy ones contiguous: blocks
        // of about equal degree (see `Blocks`).
        let blocks = Blocks::of_costs(n_ranked, |r| adj.degree(order[r]) as u64);
        let mut lens = vec![0u32; n_ranked];
        blocks.for_each_mut(&mut lens, |ranks, lens| {
            for (r, len) in ranks.zip(lens) {
                *len = above(r as u32).count() as u32;
            }
        });
        let mut offsets = vec![0u64; n_ranked + 1];
        for r in 0..n_ranked {
            offsets[r + 1] = offsets[r] + u64::from(lens[r]);
        }
        drop(lens);
        let mut lists = vec![0u32; offsets[n_ranked] as usize];
        // Each rank fills and sorts its own segment `offsets[r]..offsets[r + 1]`;
        // the segments are disjoint, so the parallel writes never overlap. The
        // pointer crosses the thread boundary as a plain address, as in the CSR
        // build.
        let lists_addr = lists.as_mut_ptr() as usize;
        blocks.for_each(|ranks| {
            ranks.for_each(|r| {
                let r = r as u32;
                let (lo, hi) = (
                    offsets[r as usize] as usize,
                    offsets[r as usize + 1] as usize,
                );
                // SAFETY: `lo..hi` is within `lists`, which outlives the loop, and
                // no other rank reads or writes this segment.
                let list = unsafe {
                    std::slice::from_raw_parts_mut((lists_addr as *mut u32).add(lo), hi - lo)
                };
                // `above` yields exactly the `lens[r]` ranks counted before.
                for (slot, w) in list.iter_mut().zip(above(r)) {
                    *slot = w;
                }
                list.sort_unstable();
            })
        });
        Forward {
            order,
            offsets,
            lists,
        }
    }

    /// The oriented lists of the undirected view of `topo` over the edges
    /// `mask` keeps, its nodes ranked by `degree` (from `min` up), gathered
    /// from the out-adjacency without the view ([`Topology::gather_lists`]):
    /// each edge between two ranked nodes goes to the list of its
    /// lower-ranked end, as the higher rank, and each list is sorted and
    /// deduplicated. Ranked by the view's degrees from 2 up, that is the set
    /// of ranks [`Forward::build`] puts in it, in the same order.
    pub(super) fn gather(
        topo: &Topology,
        mask: Option<&EdgeMask>,
        degree: &[u32],
        min: usize,
    ) -> Forward {
        let (order, rank1) = ranks(topo.n_nodes(), min, |v| degree[v as usize] as usize);
        let lists = topo.gather_lists(mask, order.len(), |u, w| {
            let (ru, rw) = (rank1[u as usize], rank1[w as usize]);
            // `u != w`, so their ranks differ unless neither has one.
            let pair = (ru != 0 && rw != 0).then(|| (ru.min(rw) - 1, ru.max(rw) - 1));
            [pair, None]
        });
        drop(rank1);
        let (offsets, lists) = lists.compact();
        Forward {
            order,
            offsets,
            lists,
        }
    }

    /// As [`Forward::gather`] with every node of an edge ranked by its ends,
    /// but an entry of a list is the rank of its node doubled, plus one if
    /// the two are joined both ways: still ascending. `None` for a graph with
    /// too many nodes for that.
    pub(super) fn gather_ways(topo: &Topology, mask: Option<&EdgeMask>) -> Option<Forward> {
        if topo.n_nodes() > 1 << 31 {
            return None;
        }
        let (order, rank1) = {
            let ends = topo.edge_ends(mask);
            ranks(topo.n_nodes(), 1, |v| ends[v as usize] as usize)
        };
        // Until both ways are seen, the low bit is which way the row runs.
        let lists = topo.gather_lists(mask, order.len(), |u, w| {
            let (ru, rw) = (rank1[u as usize] - 1, rank1[w as usize] - 1);
            [
                Some((ru.min(rw), ru.max(rw) << 1 | u32::from(ru < rw))),
                None,
            ]
        });
        drop(rank1);
        let (mut offsets, mut lists) = lists.compact();
        let mut write = 0;
        for r in 0..order.len() {
            let list = offsets[r] as usize..offsets[r + 1] as usize;
            offsets[r] = write as u64;
            let first = write;
            for at in list {
                let entry = lists[at];
                if write > first && lists[write - 1] >> 1 == entry >> 1 {
                    lists[write - 1] = entry | 1;
                } else {
                    lists[write] = entry & !1;
                    write += 1;
                }
            }
        }
        offsets[order.len()] = write as u64;
        lists.truncate(write);
        Some(Forward {
            order,
            offsets,
            lists,
        })
    }

    /// The degree of each of the `n` nodes in the undirected view these
    /// lists were gathered from, every node with an edge ranked: a list
    /// holds each undirected edge once, at its lower-ranked end, so a node's
    /// neighbours are its list and the nodes whose lists it is in.
    fn degrees(&self, n: usize) -> Vec<u32> {
        use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
        let n_ranked = self.order.len();
        let degree: Vec<AtomicU32> = (0..n).map(|_| AtomicU32::new(0)).collect();
        let blocks = Blocks::of_offsets(&self.offsets);
        blocks.for_each(|ranks| {
            for r in ranks {
                let list = self.list(r as u32);
                if !list.is_empty() {
                    degree[self.order[r] as usize].fetch_add(list.len() as u32, Relaxed);
                }
                for &w in list {
                    degree[self.order[w as usize] as usize].fetch_add(1, Relaxed);
                }
            }
        });
        debug_assert!(n_ranked <= n);
        degree.into_iter().map(AtomicU32::into_inner).collect()
    }

    /// The ranks above rank `r` that it has an edge to, ascending.
    #[inline]
    pub(super) fn list(&self, r: u32) -> &[u32] {
        &self.lists[self.offsets[r as usize] as usize..self.offsets[r as usize + 1] as usize]
    }
}

/// How many values are in both `a` and `b`, each ascending and distinct; adds 1
/// to `credit[i]` for each `a[i]` that is.
///
/// The count is at most `a.len()`, and a credit gets at most one from each
/// call, so neither add can pass a `u32` (see [`Scratch::credit`]).
#[inline]
fn intersect(a: &[u32], b: &[u32], credit: &mut [u32]) -> u32 {
    let mut found = 0u32;
    common(a, b, |i, _| {
        credit[i] += 1;
        found += 1;
        true
    });
    found
}

/// `hit(i, j)` for every value in both `a` and `b`, each ascending and
/// distinct, where `a[i] == b[j]` is that value, in ascending order; stops
/// when `hit` returns false. Lists of close lengths are merged, and a much
/// longer one is searched for the entries of the other.
#[inline]
pub(super) fn common(a: &[u32], b: &[u32], mut hit: impl FnMut(usize, usize) -> bool) {
    let (mut i, mut j) = (0usize, 0usize);
    if a.len() * GALLOP_RATIO <= b.len() {
        while i < a.len() {
            j = lower_bound(b, j, a[i]);
            if j == b.len() {
                break;
            }
            if b[j] == a[i] {
                if !hit(i, j) {
                    return;
                }
                j += 1;
            }
            i += 1;
        }
    } else if b.len() * GALLOP_RATIO <= a.len() {
        while j < b.len() {
            i = lower_bound(a, i, b[j]);
            if i == a.len() {
                break;
            }
            if a[i] == b[j] {
                if !hit(i, j) {
                    return;
                }
                i += 1;
            }
            j += 1;
        }
    } else {
        while i < a.len() && j < b.len() {
            match a[i].cmp(&b[j]) {
                std::cmp::Ordering::Less => i += 1,
                std::cmp::Ordering::Greater => j += 1,
                std::cmp::Ordering::Equal => {
                    if !hit(i, j) {
                        return;
                    }
                    i += 1;
                    j += 1;
                }
            }
        }
    }
}

/// The first index at or after `from` whose value in the ascending `list` is at
/// least `x` (`list.len()` when none is): doubling steps from `from`, then a
/// binary search of the last step, so the cost grows with the log of the
/// distance moved, not of the list.
#[inline]
pub(super) fn lower_bound(list: &[u32], from: usize, x: u32) -> usize {
    let (mut lo, mut hi, mut step) = (from, from, 1usize);
    // Every value before `lo` is below `x`.
    while hi < list.len() && list[hi] < x {
        lo = hi + 1;
        hi += step;
        step *= 2;
    }
    let hi = hi.min(list.len());
    lo + list[lo..hi].partition_point(|&y| y < x)
}

/// Per-node triangle count, dense-indexed. A subgraph `mask` restricts triangles
/// to kept edges — computed over the masked undirected view (built per subgraph;
/// no CSR/id rebuild).
///
/// The undirected view is read when it is cached on `topo` and otherwise not
/// built (see [`triangles_and_degrees`]).
pub fn triangle_count(topo: &Topology, mask: Option<&EdgeMask>) -> Vec<u64> {
    if topo.n_nodes() == 0 {
        return Vec::new();
    }
    triangles_only(topo, mask)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_brute_force_on_random_multigraphs() {
        // Skewed random graphs with hubs, self-loops and parallel/reciprocal edges:
        // the degree-ordered count must equal checking every node triple.
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = |bound: u32| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % bound as u64) as u32
        };
        for &(n, m) in &[(12u32, 40usize), (30, 200), (60, 300)] {
            let (mut src, mut dst) = (Vec::new(), Vec::new());
            for _ in 0..m {
                let a = next(n).min(next(n)); // skew toward low ids -> hubs
                src.push(a);
                dst.push(next(n));
            }
            let t = Topology::build(n as usize, src, dst);
            let adj = t.undirected();
            let linked = |a: u32, b: u32| adj.neighbors(a).binary_search(&b).is_ok();
            let mut expect = vec![0u64; n as usize];
            for a in 0..n {
                for b in a + 1..n {
                    for c in b + 1..n {
                        if linked(a, b) && linked(b, c) && linked(a, c) {
                            for x in [a, b, c] {
                                expect[x as usize] += 1;
                            }
                        }
                    }
                }
            }
            assert_eq!(triangle_count(&t, None), expect, "n={n} m={m}");
        }
    }

    /// The kernel as it was before #420: lists of the higher-ranked neighbours
    /// sorted by node id, a merge of two whole lists per edge, and one credit
    /// per corner per triangle.
    fn reference(adj: &UndirectedCsr) -> Vec<u64> {
        let n = adj.offsets.len().saturating_sub(1);
        let ranks_above = |u: u32, v: u32| {
            let (du, dv) = (adj.degree(u), adj.degree(v));
            dv > du || (dv == du && v > u)
        };
        let fwd: Vec<Vec<u32>> = (0..n as u32)
            .map(|u| {
                let ups = adj.neighbors(u).iter().copied();
                ups.filter(|&v| ranks_above(u, v)).collect()
            })
            .collect();
        let mut counts = vec![0u64; n];
        for u in 0..n {
            for &v in &fwd[u] {
                let (a, b) = (&fwd[u], &fwd[v as usize]);
                let (mut i, mut j) = (0usize, 0usize);
                while i < a.len() && j < b.len() {
                    match a[i].cmp(&b[j]) {
                        std::cmp::Ordering::Less => i += 1,
                        std::cmp::Ordering::Greater => j += 1,
                        std::cmp::Ordering::Equal => {
                            for x in [u, v as usize, a[i] as usize] {
                                counts[x] += 1;
                            }
                            i += 1;
                            j += 1;
                        }
                    }
                }
            }
        }
        counts
    }

    /// The counts are those of the kernel before #420, on graphs where most
    /// nodes have no edge (#326) and under a mask.
    #[test]
    fn counts_are_the_reference_counts() {
        use crate::algo::linked::testing::{sparse, CASES};
        for &(seed, n, m) in CASES {
            let (t, mask) = sparse(seed, n, m.max(3) * 3);
            for view in [undirected_view(&t, None), undirected_view(&t, Some(&mask))] {
                let adj = view.get();
                let full = reference(adj);
                assert_eq!(per_node_triangles(adj), full, "graph {seed}");
                assert!(n < 1000 || full.iter().any(|&c| c > 0));
            }
        }
    }

    /// Lists of very different lengths meet (a clique whose nodes also have
    /// many leaves), so the marks, the search of the longer list and the merge
    /// are all taken, and the counts are still the reference's.
    #[test]
    fn long_and_short_lists_count_as_the_reference() {
        let k = 3 * MARK_MIN as u32;
        let (mut src, mut dst) = (Vec::new(), Vec::new());
        let mut edge = |a: u32, b: u32| {
            src.push(a);
            dst.push(b);
        };
        for a in 0..k {
            for b in a + 1..k {
                // A third of the pairs are left out, so the lists differ.
                if (a * 7 + b * 3) % 5 > 1 || b == a + 1 {
                    edge(a, b);
                }
            }
        }
        // Leaves on two or three clique nodes each; node `a` of the clique
        // gets more the higher `a` is, so degrees spread widely.
        let mut next = k;
        for a in 0..k {
            for i in 0..a * 4 {
                edge(next, a);
                edge(next, (a + 1 + i) % k);
                if i % 2 == 0 {
                    edge(next, (a + 2 + 3 * i) % k);
                }
                next += 1;
            }
        }
        let t = Topology::build(next as usize, src, dst);
        let adj = t.undirected();
        let fwd = Forward::build(adj);
        let lens: Vec<usize> = (0..fwd.order.len() as u32)
            .map(|r| fwd.list(r).len())
            .collect();
        assert!(lens.iter().any(|&l| l >= MARK_MIN));
        assert!(lens
            .iter()
            .any(|&l| (2..MARK_MIN / GALLOP_RATIO).contains(&l)));
        let counts = per_node_triangles(adj);
        assert_eq!(counts, reference(adj));
        assert!(counts.iter().filter(|&&c| c > 0).count() > k as usize);
    }

    #[test]
    fn forward_lists_are_the_higher_ranked_neighbours() {
        use crate::algo::linked::testing::{sparse, CASES};
        for &(seed, n, m) in CASES {
            let (t, _) = sparse(seed, n, m.max(3) * 3);
            let adj = t.undirected();
            let fwd = Forward::build(adj);
            let key = |v: u32| (adj.degree(v), v);
            assert!(fwd.order.windows(2).all(|w| key(w[0]) < key(w[1])));
            let ranked = (0..n as u32).filter(|&v| adj.degree(v) >= 2).count();
            assert_eq!(fwd.order.len(), ranked, "graph {seed}");
            for (r, &u) in fwd.order.iter().enumerate() {
                let list = fwd.list(r as u32);
                assert!(list.windows(2).all(|w| w[0] < w[1]));
                let mut nodes: Vec<u32> = list.iter().map(|&w| fwd.order[w as usize]).collect();
                nodes.sort_unstable();
                let ups = adj.neighbors(u).iter().copied();
                let expect: Vec<u32> = ups
                    .filter(|&v| adj.degree(v) >= 2 && key(v) > key(u))
                    .collect();
                assert_eq!(nodes, expect, "graph {seed}, node {u}");
            }
        }
    }

    #[test]
    fn gathered_lists_and_counts_are_the_reference_ones() {
        // Gathered from the out-adjacency (URSA-43), the oriented lists, the
        // counts, the degrees and the clustering coefficients are the ones
        // built from the view of the reference construction, bit for bit;
        // and nothing is left cached on the topology.
        use crate::algo::{clustering_coefficient, clustering_from_triangles};
        use crate::topology::NodeOrder;
        for (t, mask) in crate::topology::tests::undirected_cases() {
            let n = t.n_nodes();
            let (src, dst): (Vec<u32>, Vec<u32>) = (0..n as u32)
                .flat_map(|u| t.out().neighbors(u).iter().map(move |&v| (u, v)))
                .unzip();
            let keep: Vec<bool> = (0..n as u32)
                .flat_map(|u| t.out().edge_ids(u).iter().map(|&e| mask.keep(e)))
                .collect();
            let regrouped = EdgeMask::from_bools(&keep);
            let compressed = Topology::build(n, src.clone(), dst.clone()).compressed(None);
            let relabelled = Topology::build_ordered(n, src, dst, NodeOrder::InDegree);
            for (t, mask) in [
                (&t, &mask),
                (&compressed, &regrouped),
                (&relabelled, &regrouped),
            ] {
                // Counted first, so what the reference builds is not there yet.
                let got: Vec<_> = [None, Some(mask)]
                    .into_iter()
                    .map(|mask| {
                        let bits = clustering_coefficient(t, mask)
                            .into_iter()
                            .map(f64::to_bits);
                        (triangles_and_degrees(t, mask), bits.collect::<Vec<_>>())
                    })
                    .collect();
                assert!(t.undirected_if_built().is_none());
                assert!(t.incoming_if_built().is_none());
                for (mask, (got, got_bits)) in [None, Some(mask)].into_iter().zip(got) {
                    let adj = t.build_undirected_reference(mask);
                    let degree: Vec<u32> = (0..n as u32).map(|u| adj.degree(u) as u32).collect();
                    let built = Forward::build(&adj);
                    let gathered = Forward::gather(t, mask, &degree, 2);
                    assert_eq!(gathered.order, built.order, "{n} nodes");
                    assert_eq!(gathered.offsets, built.offsets, "{n} nodes");
                    assert_eq!(gathered.lists, built.lists, "{n} nodes");
                    // The ends bound the degrees, and are them up to 1: so
                    // ranking by them from 1 up puts every edge in a list,
                    // and from 2 up leaves out only nodes in no triangle.
                    let ends = t.edge_ends(mask);
                    for (&e, &d) in ends.iter().zip(&degree) {
                        assert!(e >= d && (e > 1 || e == d), "{n} nodes");
                    }
                    let by_ends = Forward::gather(t, mask, &ends, 1);
                    assert_eq!(by_ends.degrees(n), degree, "{n} nodes");
                    let counts = per_node_triangles(&adj);
                    let cc = clustering_from_triangles(&adj, &counts);
                    assert_eq!(got, (counts.clone(), degree));
                    assert_eq!(triangle_count(t, mask), counts);
                    assert_eq!(triangles_only(t, mask), counts);
                    let bits: Vec<u64> = cc.into_iter().map(f64::to_bits).collect();
                    assert_eq!(got_bits, bits, "{n} nodes");
                }
            }
            // With the view cached, it is read instead, to the same result.
            let adj = t.undirected();
            let degree: Vec<u32> = (0..n as u32).map(|u| adj.degree(u) as u32).collect();
            assert_eq!(
                triangles_and_degrees(&t, None),
                (per_node_triangles(adj), degree)
            );
        }
    }

    #[test]
    fn intersect_credits_the_common_entries() {
        // Evens against multiples of three, at lengths that take each branch.
        for (na, nb) in [(40u32, 40u32), (4, 400), (400, 4), (0, 9), (9, 0), (1, 1)] {
            let a: Vec<u32> = (0..na).map(|i| 2 * i).collect();
            let b: Vec<u32> = (0..nb).map(|i| 3 * i).collect();
            let mut credit = vec![0u32; a.len()];
            let found = intersect(&a, &b, &mut credit);
            let expect: Vec<u32> = a
                .iter()
                .map(|x| u32::from(b.binary_search(x).is_ok()))
                .collect();
            assert_eq!(credit, expect, "{na} and {nb}");
            assert_eq!(found, expect.iter().sum::<u32>());
        }
        let list = [1, 3, 5, 7, 9, 11];
        for from in 0..=list.len() {
            for x in 0..13 {
                let expect = from + list[from..].iter().filter(|&&y| y < x).count();
                assert_eq!(lower_bound(&list, from, x), expect);
            }
        }
    }

    /// A node's total passes `u32::MAX` and is exact (URSA-68): no graph
    /// small enough to build has such a node, so the step that adds a lowest
    /// corner's counts to the totals is fed them directly. As `u32` totals
    /// these wrapped, silently.
    #[test]
    fn totals_past_u32_max_are_exact() {
        use std::sync::atomic::AtomicU64;
        let max = u32::MAX;
        let wide = u64::from(max);
        let counts: Vec<AtomicU64> = (0..4).map(|_| AtomicU64::new(0)).collect();
        // Rank 0 is the lowest corner of more triangles than a `u32` holds
        // (a list of 92,683 can close 4,295,022,903), all with rank 3.
        add_corner(&counts, 0, 4_295_022_903, &[2, 3], &[7, max]);
        // Rank 3 is an upper corner again, at two more lowest corners.
        add_corner(&counts, 1, wide + 5, &[3], &[max]);
        add_corner(&counts, 2, 1, &[3], &[1]);
        // A corner that found nothing adds nothing.
        add_corner(&counts, 2, 0, &[3], &[0]);
        let totals: Vec<u64> = counts.into_iter().map(AtomicU64::into_inner).collect();
        assert_eq!(totals, [4_295_022_903, wide + 5, 8, 2 * wide + 1]);
        assert!(totals[0] > wide && totals[1] > wide && totals[3] > wide);
        // What the `u32` totals held instead.
        assert_eq!(totals[3] as u32, max);
        assert_eq!(totals[0] as u32, 55_607);
    }

    #[test]
    fn single_triangle_counts_once_per_node() {
        // 0->1, 0->2, 1->2, 2->0  (undirected: the triangle 0-1-2)
        let t = Topology::build(3, vec![0, 0, 1, 2], vec![1, 2, 2, 0]);
        assert_eq!(triangle_count(&t, None), vec![1, 1, 1]);
    }

    #[test]
    fn path_has_no_triangles() {
        // 0->1->2 : no triangle
        let t = Topology::build(3, vec![0, 1], vec![1, 2]);
        assert_eq!(triangle_count(&t, None), vec![0, 0, 0]);
    }

    #[test]
    fn k4_gives_three_per_node() {
        // complete graph on 4 nodes: every node is in C(3,2) = 3 triangles
        let src = vec![0, 0, 0, 1, 1, 2];
        let dst = vec![1, 2, 3, 2, 3, 3];
        let t = Topology::build(4, src, dst);
        assert_eq!(triangle_count(&t, None), vec![3, 3, 3, 3]);
    }

    #[test]
    fn ignores_self_loops_and_parallel_edges() {
        // triangle 0-1-2 plus a self-loop on 0 and a duplicated 0->1 edge
        let src = vec![0, 0, 1, 2, 0, 0];
        let dst = vec![1, 2, 2, 0, 0, 1];
        let t = Topology::build(3, src, dst);
        assert_eq!(triangle_count(&t, None), vec![1, 1, 1]);
    }
}
