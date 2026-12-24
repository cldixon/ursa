//! Structural holes and local structure (URSA-191): who stands between
//! groups that are not joined otherwise.
//!
//! - [`constraint`] and [`effective_size`] are Burt's measures (*Structural
//!   Holes*, 1992). Both read the ties of a node with their *mutual weight*
//!   `m_uv = a_uv + a_vu`, the weight of the rows each way between two nodes
//!   (see [`super::undirected::mutual_weights`]), self-loops dropped: a node
//!   is no contact of its own.
//! - [`local_efficiency`] is Latora and Marchiori's (2001): how well a node's
//!   neighbours reach each other without it.
//! - [`local_bridges`] are the edges whose ends have no common neighbour
//!   (Granovetter 1973), each with its *span*, how far apart its ends are
//!   without it.
//!
//! The first three read a node's *ego net*: its neighbours and the ties
//! between them, found by intersecting its sorted neighbour list with each
//! neighbour's ([`Ties::each`]), which costs about the length of the shorter
//! list. Over all nodes that is `O(m^1.5)` at worst. Every sum belongs to one
//! node and runs in the order of its neighbours, so the results are the same
//! bits on any thread count.

use std::sync::Mutex;

use super::biconnected::{lowpoint, Lowpoint};
use super::cohesion::edge_support;
use super::triangle::{common, undirected_view};
use super::undirected::mutual_weights;
use crate::parallel::*;
use crate::topology::{EdgeMask, Topology, UndirectedCsr};

/// How many nodes, or candidate edges, one task takes. Few, as the hubs, which
/// cost the most, can be next to each other.
const BLOCK: usize = 64;

/// A node of at least this many neighbours marks them in a table, where the
/// neighbours of its neighbours are then looked up.
const MARK_MIN: usize = 32;

/// A list this many times longer than the marked one is searched instead.
const MARK_RATIO: usize = 4;

/// Finds the ties between the neighbours of one node after another.
#[derive(Default)]
struct Ties {
    /// Per node, its place among the current node's neighbours plus one, or 0.
    /// Empty until a node is first marked.
    place: Vec<u32>,
}

impl Ties {
    /// `hit(i, j, slot)` for every ordered pair of neighbours of `u` that are
    /// joined: the `i`-th and the `j`-th, `slot` holding the second in the
    /// list of the first. By `i`, then by `j`.
    fn each(&mut self, adj: &UndirectedCsr, u: u32, mut hit: impl FnMut(usize, usize, usize)) {
        let mine = adj.neighbors(u);
        if mine.len() < 2 {
            return;
        }
        let mark = mine.len() >= MARK_MIN;
        if mark {
            self.place.resize(adj.offsets.len() - 1, 0);
            for (j, &v) in mine.iter().enumerate() {
                self.place[v as usize] = j as u32 + 1;
            }
        }
        for (i, &v) in mine.iter().enumerate() {
            let (start, theirs) = (adj.offsets[v as usize] as usize, adj.neighbors(v));
            if mark && theirs.len() < MARK_RATIO * mine.len() {
                for (k, &w) in theirs.iter().enumerate() {
                    let j = self.place[w as usize];
                    if j != 0 {
                        hit(i, j as usize - 1, start + k);
                    }
                }
            } else {
                common(mine, theirs, |j, k| {
                    hit(i, j, start + k);
                    true
                });
            }
        }
        if mark {
            for &v in mine {
                self.place[v as usize] = 0;
            }
        }
    }
}

/// `f(i, scratch)` for each of `0..n`, in parallel, in order. A task takes a
/// scratch that an earlier one is done with, so there are about as many as
/// threads.
fn each_with<S: Default + Send, T: Send>(
    n: usize,
    f: impl Fn(usize, &mut S) -> T + Sync,
) -> Vec<T> {
    let pool = Mutex::new(Vec::<S>::new());
    let blocks: Vec<Vec<T>> = (0..n.div_ceil(BLOCK))
        .into_par_iter()
        .map(|b| {
            let mut scratch = pool.lock().unwrap().pop().unwrap_or_default();
            let done = (b * BLOCK..((b + 1) * BLOCK).min(n))
                .map(|i| f(i, &mut scratch))
                .collect();
            pool.lock().unwrap().push(scratch);
            done
        })
        .collect();
    blocks.into_iter().flatten().collect()
}

/// `of(weights of u's ties)` for each node `u`.
fn per_node(adj: &UndirectedCsr, m: &[f64], of: impl Fn(&[f64]) -> f64 + Sync) -> Vec<f64> {
    (0..adj.offsets.len() - 1)
        .into_par_iter()
        .map(|u| of(&m[adj.offsets[u] as usize..adj.offsets[u + 1] as usize]))
        .collect()
}

/// Burt's constraint of each node over the edges `mask` keeps: how far its
/// ties lead back to one group,
///
/// ```text
/// c(u) = sum over neighbours v of (p_uv + sum over q of p_uq p_qv)^2
/// ```
///
/// with `p_uv` the share of `u`'s mutual weight that is with `v`, and `q` the
/// neighbours the two have in common. `None` for a node with no tie.
pub fn constraint(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
) -> Vec<Option<f64>> {
    let (adj, m) = mutual_weights(topo, weights, mask);
    let total = per_node(&adj, &m, |m| m.iter().sum());
    #[derive(Default)]
    struct Scratch {
        ties: Ties,
        invested: Vec<f64>,
    }
    each_with(topo.n_nodes(), |u, scratch: &mut Scratch| {
        let Scratch { ties, invested } = scratch;
        let mine = &m[adj.offsets[u] as usize..adj.offsets[u + 1] as usize];
        if mine.is_empty() {
            return None;
        }
        // Per neighbour, straight and through each common neighbour.
        invested.clear();
        invested.extend_from_slice(mine);
        let near = adj.neighbors(u as u32);
        ties.each(&adj, u as u32, |v, q, slot| {
            invested[v] += mine[q] * (m[slot] / total[near[q] as usize]);
        });
        Some(invested.iter().map(|x| (x / total[u]).powi(2)).sum())
    })
}

/// [`effective_size`]'s two columns, one entry per node, `None` for a node
/// with no tie.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EffectiveSize {
    /// The neighbours, less what is redundant between them.
    pub size: Vec<Option<f64>>,
    /// `size` over the number of neighbours.
    pub efficiency: Vec<Option<f64>>,
}

/// Burt's effective size of each node's network over the edges `mask` keeps:
/// its neighbours, less how far each is reached through the others too,
///
/// ```text
/// e(u) = sum over neighbours v of (1 - sum over q of p_uq m_vq / max(m_v))
/// ```
///
/// with `p_uq` as in [`constraint`], `max(m_v)` the weight of `v`'s strongest
/// tie, and `q` the neighbours the two have in common. With all ties equal it
/// is Borgatti's `n - 2t / n`, for `n` neighbours with `t` ties between them.
pub fn effective_size(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
) -> EffectiveSize {
    let (adj, m) = mutual_weights(topo, weights, mask);
    let strongest = per_node(&adj, &m, |m| m.iter().copied().fold(0.0, f64::max));
    let size = each_with(topo.n_nodes(), |u, ties: &mut Ties| {
        let mine = &m[adj.offsets[u] as usize..adj.offsets[u + 1] as usize];
        if mine.is_empty() {
            return None;
        }
        let near = adj.neighbors(u as u32);
        let mut redundant = 0.0;
        ties.each(&adj, u as u32, |v, q, slot| {
            redundant += mine[q] * (m[slot] / strongest[near[v] as usize]);
        });
        Some(mine.len() as f64 - redundant / mine.iter().sum::<f64>())
    });
    let efficiency = size
        .iter()
        .enumerate()
        .map(|(u, s)| s.map(|s| s / adj.degree(u as u32) as f64))
        .collect();
    EffectiveSize { size, efficiency }
}

/// The local efficiency of each node over the edges `mask` keeps, read as
/// undirected: the mean, over the pairs of its neighbours, of one over the
/// distance between them in the subgraph of the neighbours alone, 0 where
/// there is no path. 0 for a node of fewer than two neighbours.
///
/// The distances of one ego net of `e` edges take a breadth-first search from
/// each neighbour, up to 512 of them run as one ([`distance_counts`]). Those
/// of a hub of `d` neighbours cost `d e / 512` steps a level, which on a graph
/// with large hubs is far more than finding the ties.
pub fn local_efficiency(topo: &Topology, mask: Option<&EdgeMask>) -> Vec<f64> {
    let view = undirected_view(topo, mask);
    let adj = view.get();
    #[derive(Default)]
    struct Scratch {
        ties: Ties,
        ego: Ego,
    }
    each_with(topo.n_nodes(), |u, scratch: &mut Scratch| {
        let Scratch { ties, ego } = scratch;
        ego.clear();
        ties.each(adj, u as u32, |i, j, _| ego.push(i as u32, j as u32));
        let k = adj.degree(u as u32) as u64;
        let ordered = k * k.saturating_sub(1);
        if ego.targets.is_empty() {
            return 0.0;
        }
        if ego.targets.len() as u64 == ordered {
            return 1.0;
        }
        ego.finish(k as usize);
        let counts = if ego.nodes.len() <= 64 {
            distance_counts::<1>(ego)
        } else {
            distance_counts::<8>(ego)
        };
        let sum: f64 = (1u32..)
            .zip(&counts)
            .map(|(d, &pairs)| pairs as f64 / f64::from(d))
            .sum();
        sum / ordered as f64
    })
}

/// The ties between a node's neighbours: a small graph of those that have
/// one.
#[derive(Default)]
struct Ego {
    /// Per node of this graph, its place among the neighbours.
    nodes: Vec<u32>,
    offsets: Vec<usize>,
    targets: Vec<u32>,
    /// Per neighbour, its node here.
    number: Vec<u32>,
}

impl Ego {
    fn clear(&mut self) {
        self.nodes.clear();
        self.offsets.clear();
        self.targets.clear();
    }

    /// Adds a tie, `i` never falling.
    fn push(&mut self, i: u32, j: u32) {
        if self.nodes.last() != Some(&i) {
            self.nodes.push(i);
            self.offsets.push(self.targets.len());
        }
        self.targets.push(j);
    }

    /// Ends the lists, and numbers the targets as the nodes. Every target has
    /// a list, as a tie is pushed both ways.
    fn finish(&mut self, neighbors: usize) {
        self.offsets.push(self.targets.len());
        self.number.resize(neighbors.max(self.number.len()), 0);
        for (x, &i) in self.nodes.iter().enumerate() {
            self.number[i as usize] = x as u32;
        }
        for t in &mut self.targets {
            *t = self.number[*t as usize];
        }
    }
}

/// How many batches of sources one task searches from.
const SERIAL_BATCHES: usize = 4;

/// How many ordered pairs of nodes of `ego` are at distance 1, 2 and so on.
///
/// The searches of `64 W` sources run at once, a bit of each node's words for
/// each (Then et al., "The More the Merrier", 2014): a level is one pass over
/// the edges.
fn distance_counts<const W: usize>(ego: &Ego) -> Vec<u64> {
    let batches = ego.nodes.len().div_ceil(64 * W);
    let search = |batch: usize| {
        let n = ego.nodes.len();
        let from = batch * 64 * W;
        let sources = (n - from).min(64 * W);
        let mut all = [0u64; W];
        for s in 0..sources {
            all[s / 64] |= 1 << (s % 64);
        }
        let mut frontier = vec![[0u64; W]; n];
        for s in 0..sources {
            frontier[from + s][s / 64] |= 1 << (s % 64);
        }
        let mut seen = frontier.clone();
        let mut next = vec![[0u64; W]; n];
        let mut counts: Vec<u64> = Vec::new();
        loop {
            let mut found = 0u64;
            for x in 0..n {
                let mut reached = [0u64; W];
                if seen[x] != all {
                    for &y in &ego.targets[ego.offsets[x]..ego.offsets[x + 1]] {
                        for (r, f) in reached.iter_mut().zip(&frontier[y as usize]) {
                            *r |= f;
                        }
                    }
                    for (r, s) in reached.iter_mut().zip(&mut seen[x]) {
                        *r &= !*s;
                        *s |= *r;
                        found += u64::from(r.count_ones());
                    }
                }
                next[x] = reached;
            }
            if found == 0 {
                return counts;
            }
            counts.push(found);
            std::mem::swap(&mut frontier, &mut next);
        }
    };
    let found: Vec<Vec<u64>> = if batches <= SERIAL_BATCHES {
        (0..batches).map(search).collect()
    } else {
        // A hub: its batches are shared out too.
        (0..batches).into_par_iter().map(search).collect()
    };
    let mut counts = vec![0u64; found.iter().map(Vec::len).max().unwrap_or(0)];
    for batch in found {
        for (c, b) in counts.iter_mut().zip(batch) {
            *c += b;
        }
    }
    counts
}

/// The local bridges of a graph, as parallel vectors in edge order, each
/// named by the first of the rows joining its ends, as [`super::edge_support`]
/// names an edge.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalBridges {
    pub src: Vec<u32>,
    pub dst: Vec<u32>,
    pub edge: Vec<u32>,
    /// The edges on a shortest path between the two ends without this one, at
    /// least 3; `None` where there is no other path: a bridge.
    pub span: Vec<Option<u32>>,
}

/// The local bridges of `topo` over the edges `mask` keeps (see
/// [`local_bridges_from`]).
pub fn local_bridges(topo: &Topology, mask: Option<&EdgeMask>) -> LocalBridges {
    local_bridges_from(topo, mask, &lowpoint(topo, mask))
}

/// The edges of the simple undirected view whose ends have no common
/// neighbour, with their spans, `search` being the lowpoint search over the
/// same `topo` and `mask`.
///
/// The search says which are bridges, and have no other path to look for. Each
/// other edge is on a cycle, and a breadth-first search from both its ends at
/// once stops where they meet, halfway round the shortest. That is near on
/// most graphs, but on one long cycle every edge reads all of it.
pub fn local_bridges_from(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    search: &Lowpoint,
) -> LocalBridges {
    let edges = edge_support(topo, mask);
    let mut rows = LocalBridges::default();
    for (i, _) in edges.count.iter().enumerate().filter(|(_, &c)| c == 0) {
        rows.src.push(edges.src[i]);
        rows.dst.push(edges.dst[i]);
        rows.edge.push(edges.edge[i]);
    }
    drop(edges);
    let view = undirected_view(topo, mask);
    let adj = view.get();
    rows.span = each_with(rows.edge.len(), |i, detour: &mut Detour| {
        let (a, b) = (rows.src[i], rows.dst[i]);
        match search.is_only_way(a, b) {
            true => None,
            false => detour.length(adj, a, b),
        }
    });
    rows
}

/// Searches for the shortest way round one edge after another.
#[derive(Default)]
struct Detour {
    /// Per node, the end it was reached from, 1 or 2, or 0.
    from: Vec<u8>,
    /// The nodes reached from each end, nearest first.
    reached: [Vec<u32>; 2],
}

impl Detour {
    /// The fewest edges on a path from `a` to `b` that does not use the edge
    /// between them.
    fn length(&mut self, adj: &UndirectedCsr, a: u32, b: u32) -> Option<u32> {
        let ends = [a, b];
        self.from.resize(adj.offsets.len() - 1, 0);
        for (side, &v) in ends.iter().enumerate() {
            self.from[v as usize] = side as u8 + 1;
            self.reached[side].push(v);
        }
        let found = self.search(adj, ends);
        for side in &mut self.reached {
            for v in side.drain(..) {
                self.from[v as usize] = 0;
            }
        }
        found
    }

    fn search(&mut self, adj: &UndirectedCsr, ends: [u32; 2]) -> Option<u32> {
        // Of each side: where the farthest nodes reached begin, and how many
        // neighbours they have.
        let mut start = [0, 0];
        let mut cost = ends.map(|v| adj.degree(v));
        // Each level adds an edge. All nodes nearer to an end than its
        // farthest ones are read, so the first edge that joins the two sides
        // is halfway round a shortest path.
        for length in 1.. {
            let side = usize::from(cost[1] < cost[0]);
            let (from, reached) = (&mut self.from, &mut self.reached[side]);
            let level = start[side]..reached.len();
            if level.is_empty() {
                return None;
            }
            (start[side], cost[side]) = (level.end, 0);
            for i in level {
                let v = reached[i];
                for &w in adj.neighbors(v) {
                    match from[w as usize] {
                        0 => {
                            from[w as usize] = side as u8 + 1;
                            reached.push(w);
                            cost[side] += adj.degree(w);
                        }
                        f if usize::from(f) == side + 1 => {}
                        // The edge itself.
                        _ if v == ends[side] && w == ends[1 - side] => {}
                        _ => return Some(length),
                    }
                }
            }
        }
        unreachable!("the levels run out before the lengths do")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// The mutual weights by the definition: `m[u][v]`.
    fn mutual(t: &Topology, w: Option<&[f64]>, mask: Option<&EdgeMask>) -> Vec<BTreeMap<u32, f64>> {
        let mut one_way: BTreeMap<(u32, u32), f64> = BTreeMap::new();
        for u in 0..t.n_nodes() as u32 {
            t.out().for_each_neighbor_row(u, |v, e| {
                if u != v && mask.is_none_or(|m| m.keep(e)) {
                    let a = one_way.entry((u, v)).or_default();
                    *a = w.map_or(1.0, |w| *a + w[e as usize]);
                }
            });
        }
        let mut m = vec![BTreeMap::new(); t.n_nodes()];
        for ((u, v), a) in one_way {
            if a > 0.0 {
                *m[u as usize].entry(v).or_insert(0.0) += a;
                *m[v as usize].entry(u).or_insert(0.0) += a;
            }
        }
        m
    }

    fn assert_close(got: &[Option<f64>], want: &[Option<f64>]) {
        assert_eq!(got.len(), want.len());
        for (u, (g, w)) in got.iter().zip(want).enumerate() {
            match (g, w) {
                (Some(g), Some(w)) => assert!((g - w).abs() < 1e-9, "{u}: {g} is not {w}"),
                _ => assert_eq!(g, w, "{u}"),
            }
        }
    }

    /// Weights in 0.0, 0.5, ..., 3.0.
    fn some_weights(t: &Topology) -> Vec<f64> {
        (0..t.n_edges())
            .map(|e| (e * 7919 % 7) as f64 * 0.5)
            .collect()
    }

    #[test]
    fn burts_measures_are_their_definitions() {
        for (t, mask) in crate::topology::tests::undirected_cases() {
            let w = some_weights(&t);
            for (w, mask) in [
                (None, None),
                (None, Some(&mask)),
                (Some(&w[..]), Some(&mask)),
            ] {
                // The largest is slow by the definition: once is enough.
                if t.n_nodes() >= 1000 && w.is_none() {
                    continue;
                }
                let m = mutual(&t, w, mask);
                let total: Vec<f64> = m.iter().map(|m| m.values().sum()).collect();
                let most: Vec<f64> = m
                    .iter()
                    .map(|m| m.values().copied().fold(0.0, f64::max))
                    .collect();
                let at = |u: u32, v: u32| m[u as usize].get(&v).copied().unwrap_or(0.0);
                let (mut c, mut e) = (Vec::new(), Vec::new());
                for u in 0..t.n_nodes() as u32 {
                    let near = &m[u as usize];
                    if near.is_empty() {
                        c.push(None);
                        e.push(None);
                        continue;
                    }
                    let p = |q: u32| at(u, q) / total[u as usize];
                    let (mut cu, mut eu) = (0.0, 0.0);
                    for &v in near.keys() {
                        let through = |q: &u32| p(*q) * at(*q, v) / total[*q as usize];
                        cu += (p(v) + near.keys().map(through).sum::<f64>()).powi(2);
                        let shared = |q: &u32| p(*q) * at(v, *q) / most[v as usize];
                        eu += 1.0 - near.keys().map(shared).sum::<f64>();
                    }
                    c.push(Some(cu));
                    e.push(Some(eu));
                }
                assert_close(&constraint(&t, w, mask), &c);
                let got = effective_size(&t, w, mask);
                assert_close(&got.size, &e);
                let share: Vec<_> = (e.iter().zip(&m))
                    .map(|(e, m)| e.map(|e| e / m.len() as f64))
                    .collect();
                assert_close(&got.efficiency, &share);
            }
        }
    }

    /// Distances from `s` in the graph `near`, over the nodes `keep` allows
    /// and not over the edge `cut`.
    fn distances(
        near: &[BTreeMap<u32, f64>],
        s: u32,
        keep: impl Fn(u32) -> bool,
        cut: Option<(u32, u32)>,
    ) -> BTreeMap<u32, u32> {
        let mut dist = BTreeMap::from([(s, 0)]);
        let mut queue = std::collections::VecDeque::from([s]);
        while let Some(v) = queue.pop_front() {
            for &w in near[v as usize].keys() {
                let is_cut = cut == Some((v, w)) || cut == Some((w, v));
                if keep(w) && !is_cut && !dist.contains_key(&w) {
                    dist.insert(w, dist[&v] + 1);
                    queue.push_back(w);
                }
            }
        }
        dist
    }

    fn assert_local_structure(t: &Topology, mask: Option<&EdgeMask>) {
        let near = mutual(t, None, mask);
        let want: Vec<Option<f64>> = near
            .iter()
            .map(|mine| {
                let k = mine.len() as f64;
                let sum: f64 = mine
                    .keys()
                    .flat_map(|&s| distances(&near, s, |v| mine.contains_key(&v), None))
                    .filter(|&(_, d)| d > 0)
                    .map(|(_, d)| 1.0 / f64::from(d))
                    .sum();
                Some(if k < 2.0 { 0.0 } else { sum / (k * (k - 1.0)) })
            })
            .collect();
        let got: Vec<_> = local_efficiency(t, mask).into_iter().map(Some).collect();
        assert_close(&got, &want);

        let mut want = LocalBridges::default();
        let edges = edge_support(t, mask);
        for (i, &e) in edges.edge.iter().enumerate() {
            let (a, b) = (edges.src[i], edges.dst[i]);
            let mine = &near[a as usize];
            if near[b as usize].keys().any(|v| mine.contains_key(v)) {
                continue;
            }
            want.src.push(a);
            want.dst.push(b);
            want.edge.push(e);
            let round = distances(&near, a, |_| true, Some((a, b)));
            want.span.push(round.get(&b).copied());
        }
        assert_eq!(local_bridges(t, mask), want);
    }

    #[test]
    fn local_structure_is_its_definition() {
        for (t, mask) in crate::topology::tests::undirected_cases() {
            // The largest is slow by the definition.
            if t.n_nodes() < 1000 {
                assert_local_structure(&t, None);
                assert_local_structure(&t, Some(&mask));
            }
        }
    }

    /// A hub whose neighbours make a long path with chords, more of them than
    /// the searches of several batches, beside a cycle, a path and a pair of
    /// repeated rows.
    #[test]
    fn a_large_ego_net_and_long_ways_round() {
        let n = 2500u32;
        let (mut src, mut dst) = (Vec::new(), Vec::new());
        for v in 1..n {
            src.push(0);
            dst.push(v);
            if v % 50 != 0 {
                src.push(v + 1);
                dst.push(v);
            }
            if v % 97 == 0 {
                src.push(v);
                dst.push(v / 2);
            }
        }
        // A cycle of 31 nodes, a path out of it, and a repeated edge at its
        // end, which is still the only way. (The first graph has a bridge too: the
        // path's last node is not the hub's.)
        for i in 0..31 {
            src.push(n + 1 + i);
            dst.push(n + 1 + (i + 1) % 31);
        }
        src.extend([n + 1, n + 32, n + 32]);
        dst.extend([n + 32, n + 33, n + 33]);
        let t = Topology::build(n as usize + 34, src, dst);
        assert_local_structure(&t, None);
        let spans = local_bridges(&t, None).span;
        assert_eq!(spans.iter().filter(|s| **s == Some(30)).count(), 31);
        assert_eq!(spans.iter().filter(|s| s.is_none()).count(), 3);
    }

    #[test]
    fn no_edges() {
        for t in [
            Topology::build(0, vec![], vec![]),
            Topology::build(3, vec![1, 1], vec![1, 1]),
        ] {
            let n = t.n_nodes();
            assert_eq!(constraint(&t, None, None), vec![None; n]);
            assert_eq!(effective_size(&t, None, None).size, vec![None; n]);
            assert_eq!(local_efficiency(&t, None), vec![0.0; n]);
            assert_eq!(local_bridges(&t, None), LocalBridges::default());
        }
    }

    #[cfg(feature = "rayon")]
    #[test]
    fn the_same_on_any_thread_count() {
        for (t, mask) in crate::topology::tests::undirected_cases() {
            let w = some_weights(&t);
            let run = |threads| {
                rayon::ThreadPoolBuilder::new()
                    .num_threads(threads)
                    .build()
                    .unwrap()
                    .install(|| {
                        (
                            constraint(&t, Some(&w), None),
                            effective_size(&t, Some(&w), Some(&mask)),
                            local_efficiency(&t, None),
                            local_bridges(&t, Some(&mask)),
                        )
                    })
            };
            assert_eq!(run(1), run(4));
        }
    }
}
