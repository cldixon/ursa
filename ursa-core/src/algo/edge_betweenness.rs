//! Edge betweenness centrality: Brandes' algorithm, credited to edges.
//!
//! For each source, a BFS (or Dijkstra, weighted) counts the shortest paths to
//! every node (`sigma`); a reverse pass over the visit order then gives each
//! edge `v -> w` on a shortest path the share `sigma[v] / sigma[w] * (1 +
//! delta[w])` of the pairs whose paths run through it, and adds the same
//! amount to `delta[v]` (Brandes 2008, "On variants of shortest-path
//! betweenness centrality", §3.4). The node kernel ([`super::betweenness`])
//! runs the same passes and keeps only the node sums.
//!
//! Directed, following out-edges, with no halving: the score of an edge row is
//! the number of ordered pairs `(s, t)` whose shortest paths it lies on, each
//! pair split evenly over its shortest paths. Every edge row is its own edge,
//! as in the node kernel: parallel rows are distinct shortest paths and share
//! a pair's credit (a multigraph's scores therefore differ from a simple-graph
//! reference, as the node kernel's do). A self-loop is on no shortest path and
//! scores `0.0`. The weighted form counts two paths as tied only when their
//! total costs are exactly float-equal.
//!
//! `sample = Some(frac)` runs from the node kernel's `seed`-derived random subset of
//! `⌈frac · n⌉` sources and scales by `n / k`.
//!
//! A source with no kept out-edge reaches nothing and credits nothing, so it
//! is dropped before the sources are cut into chunks: on a graph whose
//! vertex table holds many nodes on no edge, no chunk is run for them. The
//! list that is cut depends only on the graph, so the grouping is still
//! fixed.
//!
//! **Determinism.** Sources run in fixed [`SRC_CHUNK`]-sized chunks, in
//! parallel; each chunk adds its sources' credits into a fresh zero partial in
//! source order, and the partials are added into the total in chunk order. A
//! source credits an edge at most once, so every edge's total is pinned to
//! that one order, whatever the thread count. A partial is one `f64` per edge
//! row, and a window of one chunk per thread is alive at a time.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::parallel::*;

use super::betweenness::{node_set, sample_sources, EveryTarget, TargetSet, Targets};
use super::bfs::TotalF64;
use crate::topology::{EdgeMask, Topology};

/// Sources per chunk: each chunk is summed into its own partial in source
/// order, and the partials in chunk order. This grouping is the summation
/// order the results are pinned to, so it must not follow the thread count.
const SRC_CHUNK: usize = 64;

/// Per-source scratch, held clean between sources: each pass resets exactly
/// the nodes it visited.
trait EdgeState {
    fn reset(&mut self);
}

/// Unweighted scratch.
struct BfsScratch {
    dist: Vec<i32>,
    sigma: Vec<f64>,
    delta: Vec<f64>,
    /// The visit order, which doubles as the BFS queue.
    order: Vec<u32>,
}

impl BfsScratch {
    fn new(n: usize) -> Self {
        BfsScratch {
            dist: vec![-1; n],
            sigma: vec![0.0; n],
            delta: vec![0.0; n],
            order: Vec::new(),
        }
    }
}

impl EdgeState for BfsScratch {
    fn reset(&mut self) {
        for &w in &self.order {
            let w = w as usize;
            self.dist[w] = -1;
            self.sigma[w] = 0.0;
            self.delta[w] = 0.0;
        }
        self.order.clear();
    }
}

/// Weighted scratch: predecessors are stored with the edge row that reaches
/// the node from each.
struct DijkstraScratch {
    dist: Vec<f64>,
    sigma: Vec<f64>,
    delta: Vec<f64>,
    preds: Vec<Vec<(u32, u32)>>,
    settled: Vec<bool>,
    order: Vec<u32>,
    heap: BinaryHeap<Reverse<(TotalF64, u32)>>,
}

impl DijkstraScratch {
    fn new(n: usize) -> Self {
        DijkstraScratch {
            dist: vec![f64::INFINITY; n],
            sigma: vec![0.0; n],
            delta: vec![0.0; n],
            preds: vec![Vec::new(); n],
            settled: vec![false; n],
            order: Vec::new(),
            heap: BinaryHeap::new(),
        }
    }
}

impl EdgeState for DijkstraScratch {
    fn reset(&mut self) {
        // The heap is drained by the pass.
        for &w in &self.order {
            let w = w as usize;
            self.dist[w] = f64::INFINITY;
            self.sigma[w] = 0.0;
            self.delta[w] = 0.0;
            self.settled[w] = false;
            self.preds[w].clear();
        }
        self.order.clear();
    }
}

/// Add every source's edge credits into one total per edge row, in the
/// pinned order (see the module docs). `per_source` adds one source's credits
/// into the partial it is given, from clean scratch.
fn accumulate<S: EdgeState + Send>(
    n_edges: usize,
    sources: &[u32],
    make_scratch: impl Fn() -> S + Sync,
    per_source: impl Fn(u32, &mut S, &mut [f64]) + Sync,
) -> Vec<f64> {
    let mut total = vec![0.0f64; n_edges];
    let chunks: Vec<&[u32]> = sources.chunks(SRC_CHUNK).collect();
    let pool = std::sync::Mutex::new(Vec::<S>::new());
    for window in chunks.chunks(current_num_threads().max(1)) {
        let partials: Vec<Vec<f64>> = window
            .par_iter()
            .map(|chunk| {
                let popped = pool.lock().unwrap().pop();
                let mut sc = popped.unwrap_or_else(&make_scratch);
                let mut acc = vec![0.0f64; n_edges];
                for &s in chunk.iter() {
                    per_source(s, &mut sc, &mut acc);
                    sc.reset();
                }
                pool.lock().unwrap().push(sc);
                acc
            })
            .collect();
        for partial in &partials {
            total
                .par_iter_mut()
                .zip(partial.par_iter())
                .for_each(|(t, p)| *t += p);
        }
    }
    total
}

/// Edge betweenness of every edge row (directed, following out-edges), as
/// `out[e]` for row `e`; a row `mask` leaves out scores `0.0`. See the module
/// docs for what a score counts and for `sample`.
pub fn edge_betweenness(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    sample: Option<f64>,
    seed: Option<u64>,
) -> Vec<f64> {
    let sources = sample_sources(topo, sample, seed);
    let k = sources.len();
    let scores = passes(topo, None, mask, sources, &EveryTarget);
    scaled(scores, topo.n_nodes(), k, sample)
}

/// [`edge_betweenness`] with shortest paths of least total weight;
/// `weights[e]` is row `e`'s (non-negative; `len == n_edges`).
pub fn edge_betweenness_weighted(
    topo: &Topology,
    weights: &[f64],
    mask: Option<&EdgeMask>,
    sample: Option<f64>,
    seed: Option<u64>,
) -> Vec<f64> {
    let sources = sample_sources(topo, sample, seed);
    let k = sources.len();
    let scores = passes(topo, Some(weights), mask, sources, &EveryTarget);
    scaled(scores, topo.n_nodes(), k, sample)
}

/// Edge betweenness counting only the shortest paths from a node of `sources`
/// to a node of `targets` (URSA-192), by ordered pair as
/// [`edge_betweenness`]: one pass per source. The two are sets: a repeat
/// counts once, and a node may be in both. `weights` is as in
/// [`edge_betweenness_weighted`]; `None` counts edges.
///
/// A pair is split evenly over its shortest paths, wherever they branch.
/// NetworkX 3.7's `edge_betweenness_centrality_subset` splits it evenly over
/// the *edges into* a node that is not a target, however many shortest paths
/// each carries, so its values differ where those numbers do; its
/// `edge_betweenness_centrality` splits by paths, as this does.
pub fn edge_betweenness_subset(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    sources: &[u32],
    targets: &[u32],
) -> Vec<f64> {
    let to = TargetSet::new(topo.n_nodes(), targets);
    let sources = match targets {
        [] => Vec::new(),
        _ => node_set(sources),
    };
    passes(topo, weights, mask, sources, &to)
}

/// The credits of a pass from each of `sources` over the paths `to` counts,
/// per edge row, added up in the pinned order.
fn passes(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    sources: Vec<u32>,
    to: &impl Targets,
) -> Vec<f64> {
    let (n, m) = (topo.n_nodes(), topo.n_edges());
    if let Some(w) = weights {
        assert_eq!(w.len(), m, "weights length must equal the edge count");
    }
    let linked = with_out_edges(topo, mask, sources);
    if linked.is_empty() {
        return vec![0.0; m];
    }
    match weights {
        None => accumulate(
            m,
            &linked,
            || BfsScratch::new(n),
            |s, sc, acc| edges_from(topo, mask, s, to, sc, acc),
        ),
        Some(w) => accumulate(
            m,
            &linked,
            || DijkstraScratch::new(n),
            |s, sc, acc| edges_from_weighted(topo, w, mask, s, to, sc, acc),
        ),
    }
}

/// The sources with at least one out-edge `mask` keeps, in order.
fn with_out_edges(topo: &Topology, mask: Option<&EdgeMask>, mut sources: Vec<u32>) -> Vec<u32> {
    let out = topo.out();
    sources.retain(|&s| match mask {
        None => out.degree(s) > 0,
        Some(m) => out.edge_ids(s).iter().any(|&e| m.keep(e)),
    });
    sources
}

/// A sample's estimate scaled by `n / k` (Brandes–Pich), as the node kernel's.
fn scaled(scores: Vec<f64>, n: usize, k: usize, sample: Option<f64>) -> Vec<f64> {
    if sample.is_none() {
        return scores;
    }
    let scale = n as f64 / k as f64;
    scores.into_iter().map(|x| x * scale).collect()
}

/// One unweighted pass from `s`, adding its credits into `acc`. The reverse
/// pass reads each node's shortest-path successors off its out-edges (`x`
/// one level further on), whose `delta` is final by then: they come later
/// in the BFS order.
fn edges_from(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    s: u32,
    to: &impl Targets,
    sc: &mut BfsScratch,
    acc: &mut [f64],
) {
    let BfsScratch {
        dist,
        sigma,
        delta,
        order,
    } = sc;
    dist[s as usize] = 0;
    sigma[s as usize] = 1.0;
    order.push(s);
    let out = topo.out();
    let mut head = 0;
    while head < order.len() {
        let v = order[head];
        head += 1;
        let (dv, sv) = (dist[v as usize], sigma[v as usize]);
        out.for_each_neighbor_row(v, |w, e| {
            if !mask.is_none_or(|m| m.keep(e)) {
                return;
            }
            let w = w as usize;
            if dist[w] < 0 {
                dist[w] = dv + 1;
                order.push(w as u32);
            }
            if dist[w] == dv + 1 {
                sigma[w] += sv;
            }
        });
    }
    for &v in order.iter().rev() {
        let (dv, sv) = (dist[v as usize], sigma[v as usize]);
        let mut dep = 0.0;
        out.for_each_neighbor_row(v, |x, e| {
            if !mask.is_none_or(|m| m.keep(e)) {
                return;
            }
            let x = x as usize;
            if dist[x] == dv + 1 {
                let c = sv / sigma[x] * (to.counts(x as u32) + delta[x]);
                acc[e as usize] += c;
                dep += c;
            }
        });
        delta[v as usize] = dep;
    }
}

/// One weighted pass from `s` (Dijkstra), adding its credits into `acc`.
/// Predecessors are recorded with their edge rows as the paths are counted,
/// so the reverse pass credits exactly the rows that were counted.
#[allow(clippy::too_many_arguments)]
fn edges_from_weighted(
    topo: &Topology,
    weights: &[f64],
    mask: Option<&EdgeMask>,
    s: u32,
    to: &impl Targets,
    sc: &mut DijkstraScratch,
    acc: &mut [f64],
) {
    let DijkstraScratch {
        dist,
        sigma,
        delta,
        preds,
        settled,
        order,
        heap,
    } = sc;
    dist[s as usize] = 0.0;
    sigma[s as usize] = 1.0;
    heap.push(Reverse((TotalF64(0.0), s)));
    let out = topo.out();
    while let Some(Reverse((TotalF64(du), u))) = heap.pop() {
        if settled[u as usize] {
            continue;
        }
        settled[u as usize] = true;
        order.push(u);
        let su = sigma[u as usize];
        out.for_each_neighbor_row(u, |w, e| {
            if !mask.is_none_or(|m| m.keep(e)) || settled[w as usize] {
                return;
            }
            let w = w as usize;
            let nd = du + weights[e as usize];
            if nd < dist[w] {
                dist[w] = nd;
                sigma[w] = su;
                preds[w].clear();
                preds[w].push((u, e));
                heap.push(Reverse((TotalF64(nd), w as u32)));
            } else if nd == dist[w] {
                sigma[w] += su;
                preds[w].push((u, e));
            }
        });
    }
    for &w in order.iter().rev() {
        let coeff = (to.counts(w) + delta[w as usize]) / sigma[w as usize];
        for &(v, e) in &preds[w as usize] {
            let c = sigma[v as usize] * coeff;
            acc[e as usize] += c;
            delta[v as usize] += c;
        }
    }
}

/// Per-edge rows: one per edge picked out, ascending by `edge`, with a score.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EdgeScores {
    /// The dense node the edge row leaves.
    pub src: Vec<u32>,
    /// The dense node the edge row enters.
    pub dst: Vec<u32>,
    /// The edge row ([`crate::topology::Adjacency::edge_ids`]). Ascending.
    pub edge: Vec<u32>,
    pub score: Vec<f64>,
}

/// The two ends of every edge row, by row: the node it leaves and the one it
/// enters, both `u32::MAX` for a row `mask` leaves out.
pub(super) fn kept_ends(topo: &Topology, mask: Option<&EdgeMask>) -> Vec<(u32, u32)> {
    let mut ends = vec![(u32::MAX, u32::MAX); topo.n_edges()];
    let out = topo.out();
    for u in 0..topo.n_nodes() as u32 {
        out.for_each_neighbor_row(u, |v, e| {
            if mask.is_none_or(|k| k.keep(e)) {
                ends[e as usize] = (u, v);
            }
        });
    }
    ends
}

/// Every edge row `mask` keeps, ascending, with `scores[e]` (one per row of
/// `topo`) as its score.
pub fn edge_rows(topo: &Topology, mask: Option<&EdgeMask>, scores: &[f64]) -> EdgeScores {
    debug_assert_eq!(scores.len(), topo.n_edges());
    let mut rows = EdgeScores::default();
    for (e, (u, v)) in kept_ends(topo, mask).into_iter().enumerate() {
        if u != u32::MAX {
            rows.src.push(u);
            rows.dst.push(v);
            rows.edge.push(e as u32);
            rows.score.push(scores[e]);
        }
    }
    rows
}

/// The undirected form of a score per row of a symmetric view `sym` of `topo`
/// ([`super::symmetric_view`] or [`super::symmetric_view_weighted`] over the
/// same `mask`): one row per unordered pair of distinct nodes joined by a kept
/// row, named by the first such row (the smallest edge id; `src` and `dst`
/// are that row's), with the mean of the pair's two directed scores — the
/// halving NetworkX applies to an undirected graph. Rows ascend by edge.
pub fn undirected_edge_rows(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    sym: &Topology,
    sym_scores: &[f64],
) -> EdgeScores {
    debug_assert_eq!(sym.n_nodes(), topo.n_nodes());
    debug_assert_eq!(sym_scores.len(), sym.n_edges());
    let sym_out = sym.out();
    let mut buf = Vec::new();
    // The view's row from `a` to `b`: segments are ascending and distinct.
    let mut slot = |a: u32, b: u32| -> u32 {
        let nbrs = sym_out.neighbors_in(a, &mut buf);
        let i = nbrs
            .binary_search(&b)
            .expect("a kept row's pair is in the symmetric view");
        sym_out.edge_ids(a)[i]
    };
    const NONE: u32 = u32::MAX;
    // Per view row from the smaller node to the larger: the first row of
    // `topo` joining the pair, and its ends.
    let mut first = vec![(NONE, 0u32, 0u32); sym.n_edges()];
    let out = topo.out();
    for u in 0..topo.n_nodes() as u32 {
        out.for_each_neighbor_row(u, |v, e| {
            if u == v || !mask.is_none_or(|k| k.keep(e)) {
                return;
            }
            let k = slot(u.min(v), u.max(v)) as usize;
            if e < first[k].0 {
                first[k] = (e, u, v);
            }
        });
    }
    let mut found: Vec<(u32, u32, u32, f64)> = Vec::new();
    for &(e, u, v) in first.iter().filter(|f| f.0 != NONE) {
        let (a, b) = (u.min(v), u.max(v));
        let score = (sym_scores[slot(a, b) as usize] + sym_scores[slot(b, a) as usize]) * 0.5;
        found.push((e, u, v, score));
    }
    found.sort_unstable_by_key(|f| f.0);
    let mut rows = EdgeScores::default();
    for (e, u, v, score) in found {
        rows.src.push(u);
        rows.dst.push(v);
        rows.edge.push(e);
        rows.score.push(score);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::algo::{betweenness, symmetric_view, symmetric_view_weighted};

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn a_directed_line() {
        // 0->1->2->3: row i carries every pair (s, t) with s <= i < t.
        let t = Topology::build(4, vec![0, 1, 2], vec![1, 2, 3]);
        assert_eq!(edge_betweenness(&t, None, None, None), vec![3.0, 4.0, 3.0]);
    }

    #[test]
    fn a_diamond_splits_the_far_pair() {
        // 0->1, 0->2, 1->3, 2->3. The pair (0, 3) splits over two paths.
        // nx.edge_betweenness_centrality(G, normalized=False):
        // (0,1) 1.5, (0,2) 1.5, (1,3) 1.5, (2,3) 1.5.
        let t = Topology::build(4, vec![0, 0, 1, 2], vec![1, 2, 3, 3]);
        let eb = edge_betweenness(&t, None, None, None);
        assert!(eb.iter().all(|&x| close(x, 1.5)), "{eb:?}");
        // Weighted, with the left route cheaper, it carries everything.
        let w = edge_betweenness_weighted(&t, &[1.0, 5.0, 1.0, 5.0], None, None, None);
        assert_eq!(w, vec![2.0, 1.0, 2.0, 1.0]);
    }

    #[test]
    fn a_subset_splits_a_pair_by_its_paths() {
        // 0 reaches 4 by three shortest paths: two through 3 (by 1 and by 2)
        // and one through 5 (by 1); then 4->6. For the pair (0, 6), 3->4
        // carries two thirds and 5->4 one third.
        let rows = [
            (0, 1),
            (0, 2),
            (1, 3),
            (2, 3),
            (1, 5),
            (3, 4),
            (5, 4),
            (4, 6),
        ];
        let (src, dst) = rows.iter().copied().unzip();
        let t = Topology::build(7, src, dst);
        let third = 1.0 / 3.0;
        let want = [
            2.0 * third,
            third,
            third,
            third,
            third,
            2.0 * third,
            third,
            1.0,
        ];
        for weights in [None, Some([1.0; 8].as_slice())] {
            let got = edge_betweenness_subset(&t, weights, None, &[0, 0], &[6, 0]);
            assert!(got.iter().zip(want).all(|(a, b)| close(*a, b)), "{got:?}");
            let every: Vec<u32> = (0..7).collect();
            assert_eq!(
                edge_betweenness_subset(&t, weights, None, &every, &every),
                match weights {
                    None => edge_betweenness(&t, None, None, None),
                    Some(w) => edge_betweenness_weighted(&t, w, None, None, None),
                }
            );
            assert_eq!(
                edge_betweenness_subset(&t, weights, None, &[0], &[]),
                vec![0.0; 8]
            );
        }
    }

    #[test]
    fn parallel_rows_share_a_pair_and_self_loops_score_nothing() {
        // Two rows 0->1 and a self-loop on 1: each parallel row carries half
        // of the one pair (0, 1).
        let t = Topology::build(2, vec![0, 0, 1], vec![1, 1, 1]);
        assert_eq!(edge_betweenness(&t, None, None, None), vec![0.5, 0.5, 0.0]);
    }

    #[test]
    fn a_mask_leaves_rows_out() {
        // 0->1->2 and a shortcut 0->2 masked out.
        let t = Topology::build(3, vec![0, 1, 0], vec![1, 2, 2]);
        let mask = EdgeMask::from_bools(&[true, true, false]);
        assert_eq!(
            edge_betweenness(&t, Some(&mask), None, None),
            vec![2.0, 2.0, 0.0]
        );
        let rows = edge_rows(&t, Some(&mask), &[2.0, 2.0, 0.0]);
        assert_eq!(rows.edge, vec![0, 1]);
    }

    #[test]
    fn credits_sum_to_the_path_lengths() {
        // Summed over the edges, every reachable ordered pair adds its
        // distance: the edges of a shortest path each carry the pair's share.
        let src = vec![0, 0, 1, 2, 3, 3, 4, 5, 1];
        let dst = vec![1, 2, 3, 3, 4, 5, 5, 0, 4];
        let t = Topology::build(6, src, dst);
        let eb = edge_betweenness(&t, None, None, None);
        let mut total = 0.0;
        for s in 0..6 {
            for d in crate::algo::bfs_distances(&t, s, crate::topology::Direction::Out) {
                if d > 0 {
                    total += d as f64;
                }
            }
        }
        assert!(close(eb.iter().sum::<f64>(), total));
        // A node's betweenness is what flows through it: the credits into it
        // less the pairs that end there.
        let bc = betweenness(&t, None, None, None);
        for v in 0..6u32 {
            let into: f64 = (0..t.n_edges())
                .filter(|&e| {
                    let mut hit = false;
                    for u in 0..6u32 {
                        t.out().for_each_neighbor_row(u, |w, r| {
                            if r as usize == e && w == v {
                                hit = true;
                            }
                        });
                    }
                    hit
                })
                .map(|e| eb[e])
                .sum();
            let ends: f64 = (0..6)
                .filter(|&s| {
                    s != v
                        && crate::algo::bfs_distances(&t, s, crate::topology::Direction::Out)
                            [v as usize]
                            > 0
                })
                .count() as f64;
            assert!(close(into - ends, bc[v as usize]), "node {v}");
        }
    }

    #[test]
    fn undirected_pairs_take_the_first_row() {
        // Rows: 0: 1->0, 1: 1->2, 2: 0->1 (the pair {0,1} again), 3: 2->2.
        // nx.edge_betweenness_centrality(nx.Graph(...), normalized=False) on
        // the path 0-1-2: each edge 2.0.
        let t = Topology::build(3, vec![1, 1, 0, 2], vec![0, 2, 1, 2]);
        let sym = symmetric_view(&t, None);
        let rows = undirected_edge_rows(&t, None, &sym, &edge_betweenness(&sym, None, None, None));
        assert_eq!(rows.edge, vec![0, 1]);
        assert_eq!((rows.src, rows.dst), (vec![1, 1], vec![0, 2]));
        assert_eq!(rows.score, vec![2.0, 2.0]);
        // Weighted: the view takes each pair's least weight.
        let (wsym, ww) = symmetric_view_weighted(&t, &[1.0, 1.0, 1.0, 1.0], None);
        let wrows = undirected_edge_rows(
            &t,
            None,
            &wsym,
            &edge_betweenness_weighted(&wsym, &ww, None, None, None),
        );
        assert_eq!(wrows.score, vec![2.0, 2.0]);
    }

    #[cfg(feature = "rayon")]
    #[test]
    fn the_same_bits_on_any_thread_count() {
        // Enough sources for several chunks.
        let n = 300u32;
        let mut src = Vec::new();
        let mut dst = Vec::new();
        for v in 0..n {
            for k in [1, 7, 31] {
                src.push(v);
                dst.push((v * 13 + k) % n);
            }
        }
        let t = Topology::build(n as usize, src, dst);
        let run = |threads| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap()
                .install(|| edge_betweenness(&t, None, None, None))
        };
        assert_eq!(run(1), run(4));
    }
}
