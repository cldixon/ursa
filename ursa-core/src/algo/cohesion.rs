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
//! its end of lower degree, each triangle is found once, by intersecting two
//! sorted lists, and credits its three edges. The oriented lists are at most
//! `O(√m)` long, so this is `O(m^1.5)` where intersecting the full adjacency of
//! every edge's ends would read a hub's list once per neighbour.
//!
//! **Truss numbers.** The k-truss is the largest subgraph in which every edge
//! is in at least `k - 2` triangles of the subgraph (Cohen 2008); an edge's
//! truss number is the largest `k` whose k-truss holds it, 2 for an edge in no
//! triangle. This is the peeling of Wang and Cheng ("Truss Decomposition in
//! Massive Networks", 2012): the edges sit in buckets by support, the one of
//! least support is removed first, and each triangle that goes with it lowers
//! the support of its two other edges (never below the support being peeled).
//! It is to edges and triangles what [`super::core_number`] is to nodes and
//! edges. The triangles of a removed edge are found from its end of lower
//! degree.
//!
//! Both are properties of the graph: neither depends on the thread count or on
//! the order edges of equal support are taken in.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use super::triangle::{common, Forward};
use crate::blocks::Blocks;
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

/// The triangles each edge (slot of `fwd.lists`) is in. An edge is in at most
/// one per other node, so a `u32` holds the count.
fn support(fwd: &Forward) -> Vec<u32> {
    let n = fwd.order.len();
    let support: Vec<AtomicU32> = (0..fwd.lists.len()).map(|_| AtomicU32::new(0)).collect();
    (0..n.div_ceil(BLOCK)).into_par_iter().for_each(|b| {
        // What the triangles of one lowest corner add to its own edges, so
        // that only the edge across from it is written once per triangle.
        let mut own: Vec<u32> = Vec::new();
        for u in b * BLOCK..((b + 1) * BLOCK).min(n) {
            let nu = fwd.list(u as u32);
            if nu.len() < 2 {
                continue;
            }
            own.clear();
            own.resize(nu.len(), 0);
            for (k, &v) in nu.iter().enumerate() {
                // A common entry w closes the triangle {u, v, w}: the edges
                // are u's slots of v and w, and v's slot of w.
                let across = fwd.offsets[v as usize] as usize;
                let mut found = 0;
                common(&nu[k + 1..], fwd.list(v), |i, j| {
                    own[k + 1 + i] += 1;
                    found += 1;
                    support[across + j].fetch_add(1, Relaxed);
                    true
                });
                own[k] += found;
            }
            let start = fwd.offsets[u] as usize;
            for (s, &c) in support[start..].iter().zip(&own) {
                if c > 0 {
                    s.fetch_add(c, Relaxed);
                }
            }
        }
    });
    support.into_iter().map(AtomicU32::into_inner).collect()
}

/// Every node's neighbours, by rank, each with the slot of its edge.
struct Slots {
    offsets: Vec<u64>,
    /// Ascending within a node.
    neighbor: Vec<u32>,
    slot: Vec<u32>,
}

impl Slots {
    fn new(fwd: &Forward) -> Slots {
        let n = fwd.order.len();
        let mut offsets = vec![0u64; n + 1];
        for u in 0..n {
            let list = fwd.list(u as u32);
            offsets[u + 1] += list.len() as u64;
            for &w in list {
                offsets[w as usize + 1] += 1;
            }
        }
        for u in 0..n {
            offsets[u + 1] += offsets[u];
        }
        let mut next = offsets.clone();
        let (mut neighbor, mut slot) = (
            vec![0u32; 2 * fwd.lists.len()],
            vec![0u32; 2 * fwd.lists.len()],
        );
        let mut put = |at: u32, w: u32, s: usize| {
            let i = &mut next[at as usize];
            neighbor[*i as usize] = w;
            slot[*i as usize] = s as u32;
            *i += 1;
        };
        // In rank order, a node has got every neighbour below it before its
        // own list, the neighbours above it, is added: ascending.
        for u in 0..n as u32 {
            let start = fwd.offsets[u as usize] as usize;
            for (i, &w) in fwd.list(u).iter().enumerate() {
                put(u, w, start + i);
                put(w, u, start + i);
            }
        }
        Slots {
            offsets,
            neighbor,
            slot,
        }
    }

    fn of(&self, u: u32) -> (&[u32], &[u32]) {
        let at = self.offsets[u as usize] as usize..self.offsets[u as usize + 1] as usize;
        (&self.neighbor[at.clone()], &self.slot[at])
    }
}

/// Each edge's support when it is peeled, its truss number less 2, from its
/// support in the whole graph.
fn peel(fwd: &Forward, mut support: Vec<u32>) -> Vec<u32> {
    let m = support.len();
    let slots = Slots::new(fwd);
    // Each slot's lower end; the list has the other.
    let mut low = vec![0u32; m];
    for u in 0..fwd.order.len() {
        low[fwd.offsets[u] as usize..fwd.offsets[u + 1] as usize].fill(u as u32);
    }
    // The buckets, as in `core_number_over`: `order` the edges by current
    // support, `pos[e]` e's place in it, `start[s]` where the bucket of
    // support `s` begins.
    let most = support.iter().copied().max().unwrap_or(0) as usize;
    let mut start = vec![0u32; most + 2];
    for &s in &support {
        start[s as usize + 1] += 1;
    }
    for s in 0..=most {
        start[s + 1] += start[s];
    }
    let mut order = vec![0u32; m];
    let mut pos = vec![0u32; m];
    {
        let mut next = start.clone();
        for (e, &s) in support.iter().enumerate() {
            let at = &mut next[s as usize];
            pos[e] = *at;
            order[*at as usize] = e as u32;
            *at += 1;
        }
    }
    // Serial: each removal depends on the ones before it. A parallel form (PKT,
    // Kabir and Madduri 2017) peels every edge of the current support at once,
    // to the same numbers; it would go here.
    for i in 0..m {
        let e = order[i] as usize;
        let k = support[e];
        // An edge has at most `support` triangles left: it is lowered for
        // each one that goes, but not below the support being peeled.
        let mut left = k;
        if left == 0 {
            continue;
        }
        let (a, b) = (slots.of(low[e]), slots.of(fwd.lists[e]));
        let (a, b) = if a.0.len() <= b.0.len() {
            (a, b)
        } else {
            (b, a)
        };
        common(a.0, b.0, |x, y| {
            let (f, g) = (a.1[x] as usize, b.1[y] as usize);
            // A triangle an edge of which is gone went with it.
            if (pos[f] as usize) < i || (pos[g] as usize) < i {
                return true;
            }
            for f in [f, g] {
                let s = support[f];
                if s > k {
                    // To the front of its bucket, which then begins after it.
                    let (pf, ph) = (pos[f], start[s as usize]);
                    let h = order[ph as usize];
                    order.swap(pf as usize, ph as usize);
                    pos[h as usize] = pf;
                    pos[f] = ph;
                    start[s as usize] += 1;
                    support[f] = s - 1;
                }
            }
            left -= 1;
            left > 0
        });
    }
    support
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
    // The edges by first row: rows are distinct, so each has one place.
    const NONE: u32 = u32::MAX;
    let mut at = vec![(NONE, 0u32); topo.n_edges()];
    for u in 0..fwd.order.len() {
        for s in fwd.offsets[u] as usize..fwd.offsets[u + 1] as usize {
            at[(first[s].load(Relaxed) >> 1) as usize] = (u as u32, s as u32);
        }
    }
    let mut rows = EdgeCounts {
        src: Vec::with_capacity(count.len()),
        dst: Vec::with_capacity(count.len()),
        edge: Vec::with_capacity(count.len()),
        count: Vec::with_capacity(count.len()),
    };
    for (e, &(low, s)) in at.iter().enumerate() {
        if low == NONE {
            continue;
        }
        let (a, b) = (
            fwd.order[low as usize],
            fwd.order[fwd.lists[s as usize] as usize],
        );
        let reversed = first[s as usize].load(Relaxed) & 1 == 1;
        let (src, dst) = if reversed { (b, a) } else { (a, b) };
        rows.src.push(src);
        rows.dst.push(dst);
        rows.edge.push(e as u32);
        rows.count.push(count[s as usize]);
    }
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
