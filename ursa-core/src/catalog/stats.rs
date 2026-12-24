//! Whole-graph statistics: `density`, `avg_path_length`, `diameter` and
//! `describe`.
//!
//! `density` needs only node and edge counts; `diameter` and `avg_path_length`
//! run BFS from a set of source nodes. Each runs over a subgraph view: the
//! parent's topology and an optional [`EdgeMask`] of the edge rows it keeps.
//!
//! Every statistic takes a [`Direction`]. `Out` reads the rows as stored. `In`
//! follows in-edges; over the whole graph it gives the same value as `Out` (the
//! same pairs, reversed), and differs only for a sampled estimate. `Both` reads
//! the graph as undirected — the simple undirected view the triangle kernels use
//! ([`Topology::undirected`]: one edge per distinct unordered pair, self-loops
//! dropped) — which is what NetworkX reports for `G.to_undirected()`.

use std::collections::HashMap;

use crate::algo::connected_components_weak;
use crate::algo::frontier::{Frontier, FrontierPool};
use crate::algo::EdgeEnds;
use crate::parallel::*;
use crate::topology::{Direction, EdgeMask, Topology};

/// `describe`'s one row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Description {
    pub n_nodes: i64,
    pub n_edges: i64,
    pub density: f64,
    pub avg_degree: f64,
    /// The weak component count; `None` unless `full`.
    pub n_components: Option<i64>,
}

/// The nodes at an end of an edge row `mask` keeps, in node order.
pub fn touched_nodes(topo: &Topology, mask: &EdgeMask) -> Vec<u32> {
    let seen = on_an_edge(topo, Some(mask));
    (0..topo.n_nodes() as u32)
        .filter(|&u| seen[u as usize])
        .collect()
}

/// Per node, whether it is at an end of an edge row `mask` keeps (`None`:
/// any edge row).
fn on_an_edge(topo: &Topology, mask: Option<&EdgeMask>) -> Vec<bool> {
    let n = topo.n_nodes();
    let mut seen = vec![false; n];
    match mask {
        Some(mask) => {
            for u in 0..n as u32 {
                topo.for_each_neighbor(u, Direction::Out, Some(mask), |v| {
                    seen[u as usize] = true;
                    seen[v as usize] = true;
                });
            }
        }
        None => {
            let out = topo.out();
            for (s, w) in seen.iter_mut().zip(out.offsets.windows(2)) {
                *s = w[1] > w[0];
            }
            out.for_each_segment(|_, targets| {
                for &v in targets {
                    seen[v as usize] = true;
                }
            });
        }
    }
    seen
}

/// The nodes at an end of an edge row `mask` keeps (`None`: any edge row), in
/// node order; `None` when that is every node. A graph whose nodes are given
/// apart from its edges (the SQL engine's vertex table) can have nodes on no
/// edge with no mask at all.
fn touched(topo: &Topology, mask: Option<&EdgeMask>) -> Option<Vec<u32>> {
    let seen = on_an_edge(topo, mask);
    if mask.is_none() && seen.iter().all(|&s| s) {
        return None;
    }
    Some(
        (0..topo.n_nodes() as u32)
            .filter(|&u| seen[u as usize])
            .collect(),
    )
}

/// The edge count a statistic reads under `dir` over the view `mask` keeps:
/// the (kept) row count for `Out`/`In`, or the number of distinct unordered
/// pairs among them, self-loops dropped, for `Both`.
fn edge_count(topo: &Topology, mask: Option<&EdgeMask>, dir: Direction) -> u64 {
    match (mask, dir) {
        (None, Direction::Both) => topo.undirected().targets.len() as u64 / 2,
        (None, _) => topo.n_edges() as u64,
        (Some(m), Direction::Both) => topo.undirected_masked(m).targets.len() as u64 / 2,
        (Some(m), _) => m.n_kept() as u64,
    }
}

/// Density from a node and an edge count. Directed (`Out`/`In`):
/// `m / (n * (n - 1))`. Undirected (`Both`): `m_u / (n * (n - 1) / 2)`. `0.0`
/// for fewer than two nodes.
fn density_from(n_nodes: usize, n_edges: u64, dir: Direction) -> f64 {
    let n = n_nodes as f64;
    if n < 2.0 {
        return 0.0;
    }
    let m = n_edges as f64;
    match dir {
        Direction::Both => 2.0 * m / (n * (n - 1.0)),
        _ => m / (n * (n - 1.0)),
    }
}

/// Edge density over the parent's node set and the edge rows `mask` keeps.
///
/// Directed (`Out`, and `In`, which is identical): `m / (n * (n - 1))`, edges
/// present over edges possible (excluding self-loops). Multiplicity is counted
/// as given — duplicate rows and self-loops contribute to `m`, so a multigraph
/// can report density > 1.
///
/// Undirected (`Both`): `m_u / (n * (n - 1) / 2)` over the distinct unordered
/// pairs joined by any row, self-loops dropped: `nx.density(G.to_undirected())`
/// for a graph without self-loops. Always in `[0, 1]`.
pub fn density(topo: &Topology, mask: Option<&EdgeMask>, dir: Direction) -> f64 {
    density_from(topo.n_nodes(), edge_count(topo, mask, dir), dir)
}

/// A one-row summary over the view `mask` keeps (`None`: the whole graph).
///
/// Directed (`Out`/`In`): `n_edges` is the row count and `avg_degree` the mean
/// out-degree (`m / n`). Undirected (`Both`): `n_edges` is the undirected edge
/// count, `density` the undirected density and `avg_degree` the mean undirected
/// degree (`2 * m_u / n`). `n_components` is the weak count, and only computed
/// with `full`.
///
/// With `touched` the node set is only the nodes at an end of a kept edge:
/// `n_nodes` counts them, `density` and `avg_degree` divide by that count, and
/// `n_components` leaves out the parent's other nodes. Over a whole graph of
/// edges it changes nothing; over a graph with nodes on no edge (a vertex
/// table's), it leaves those out.
pub fn describe(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    full: bool,
    dir: Direction,
    touched: bool,
) -> Description {
    let all_nodes = topo.n_nodes();
    let n = match touched {
        true => self::touched(topo, mask).map_or(all_nodes, |t| t.len()),
        false => all_nodes,
    };
    let n_nodes = n as i64;
    let edges = edge_count(topo, mask, dir);
    let n_edges = edges as i64;
    let density = density_from(n, edges, dir);
    let endpoints_per_edge = if dir == Direction::Both { 2.0 } else { 1.0 };
    let avg_degree = if n_nodes == 0 {
        0.0
    } else {
        endpoints_per_edge * n_edges as f64 / n_nodes as f64
    };
    let n_components = full.then(|| {
        // A component's label is the least original id among its nodes, so
        // exactly one node of each holds its own original id as its label:
        // counting those counts the components, in parallel.
        let labels = connected_components_weak(topo, mask);
        let distinct = labels
            .par_iter()
            .enumerate()
            .filter(|&(v, &l)| l == topo.original_id(v as u32))
            .count() as i64;
        // The untouched nodes are each a component of their own in the view.
        distinct - (all_nodes - n) as i64
    });
    Description {
        n_nodes,
        n_edges,
        density,
        avg_degree,
        n_components,
    }
}

/// Pick the source nodes for a BFS-based statistic. `None`: every node (exact);
/// `Some(frac)`: a deterministic evenly-strided subsample of about `frac * n`
/// nodes (no RNG). At least one source when `n > 0`.
fn sample_sources(n: usize, frac: Option<f64>) -> Vec<u32> {
    match frac {
        None => (0..n as u32).collect(),
        Some(f) => {
            let f = f.clamp(0.0, 1.0);
            let k = ((n as f64) * f).round().max(1.0) as usize;
            let k = k.min(n);
            if k == 0 {
                return Vec::new();
            }
            // Evenly strided across 0..n so the sample isn't a biased prefix.
            let step = (n as f64 / k as f64).max(1.0);
            (0..k)
                .map(|i| ((i as f64 * step).floor() as usize).min(n - 1) as u32)
                .collect()
        }
    }
}

/// One source's `(sum, count, max)` over the finite distances `>= 1`, on a
/// reusable search state (clean on entry, reset to clean on exit). The
/// distances are integers, so the `f64` sum is exact. Each level adds `level ×
/// its size`, so the order a level's nodes are found in (top-down or bottom-up,
/// see `algo::frontier`) does not matter.
fn bfs_fold_one(
    topo: &Topology,
    s: u32,
    dir: Direction,
    mask: Option<&EdgeMask>,
    search: &mut Frontier,
) -> (f64, u64, i32) {
    let mut level = 1i32;
    let mut sum = 0.0f64;
    let mut count = 0u64;
    let mut max = 0i32;
    search.start(topo, dir, &[s]);
    while search.advance(topo, dir, mask) {
        let size = search.level().len();
        sum += level as f64 * size as f64;
        count += size as u64;
        max = level;
        level += 1;
    }
    search.reset();
    (sum, count, max)
}

/// Run BFS from each source and fold the finite distances `>= 1`. Returns
/// `(sum, count, max)` over all reachable ordered pairs from the sources.
///
/// The sources run in parallel, each thread reusing one search state; the
/// per-source partials are collected in source order and folded sequentially,
/// so the sum is reduced in a fixed order whatever the thread count.
pub(crate) fn bfs_source_scan(
    topo: &Topology,
    sources: &[u32],
    dir: Direction,
    mask: Option<&EdgeMask>,
) -> (f64, u64, i32) {
    if dir != Direction::Out {
        // Build the cached transpose once, before the parallel scan requests it.
        topo.incoming();
    }
    // One search state per thread, not per piece of the split loop (see
    // `FrontierPool`).
    let pool = FrontierPool::new(topo.n_nodes());
    let partials: Vec<(f64, u64, i32)> = sources
        .par_iter()
        .map(|&s| pool.with(|search| bfs_fold_one(topo, s, dir, mask, search)))
        .collect();

    let mut sum = 0.0f64;
    let mut count = 0u64;
    let mut max = 0i32;
    for (s, c, m) in partials {
        sum += s;
        count += c;
        if m > max {
            max = m;
        }
    }
    (sum, count, max)
}

/// The BFS sources a path statistic may pick from: the nodes at an end of a
/// kept edge (the others reach nothing and are reached by nothing); `None`
/// when that is every node, as over a whole graph of edges.
fn candidate_sources(topo: &Topology, mask: Option<&EdgeMask>) -> Option<Vec<u32>> {
    touched(topo, mask)
}

/// [`sample_sources`] over `candidates` (`None`: every node of `topo`), in
/// original id order ([`Topology::original_ids`]), so that a locality relabel
/// (#172) picks the same nodes, in the same order.
fn pick_sources(topo: &Topology, candidates: Option<&[u32]>, frac: Option<f64>) -> Vec<u32> {
    let mut candidates = candidates.map(<[u32]>::to_vec);
    if let (Some(c), Some(_)) = (candidates.as_mut(), topo.original_ids()) {
        c.sort_unstable_by_key(|&v| topo.original_id(v));
    }
    match candidates {
        None => sample_sources(topo.n_nodes(), frac)
            .into_iter()
            .map(|o| topo.node_of_original(o))
            .collect(),
        Some(c) => sample_sources(c.len(), frac)
            .into_iter()
            .map(|i| c[i as usize])
            .collect(),
    }
}

/// Average shortest-path length over reachable ordered pairs, following edges
/// in `dir` (`Both` ignores direction). `sample=None` is exact (BFS from every
/// node); `Some(frac)` estimates from a deterministic strided subsample of
/// sources, drawn from the nodes at an end of a kept edge. A graph
/// with no reachable pair gives `0.0`.
pub fn avg_path_length(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    sample: Option<f64>,
    dir: Direction,
) -> f64 {
    let candidates = candidate_sources(topo, mask);
    let sources = pick_sources(topo, candidates.as_deref(), sample);
    let (sum, count, _max) = bfs_source_scan(topo, &sources, dir, mask);
    if count == 0 {
        0.0
    } else {
        sum / count as f64
    }
}

/// Global efficiency (Latora and Marchiori): the mean of `1 / d(u, v)` over
/// every ordered pair of distinct nodes, following edges in `dir` (`Both`
/// ignores direction), an unreachable pair adding 0. Unlike the average path
/// length it is defined on a graph in pieces, so it measures what a closure
/// costs: 1 on a complete graph, 0 with no edge, and every node counts
/// toward the pairs, isolated ones too. `sample=None` is exact (BFS from
/// every node at an end of a kept edge; the others reach nothing);
/// `Some(frac)` estimates the sum from a deterministic strided subsample of
/// those sources. Fewer than two nodes gives `0.0`.
pub fn efficiency(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    sample: Option<f64>,
    dir: Direction,
) -> f64 {
    let n = topo.n_nodes();
    if n < 2 {
        return 0.0;
    }
    let candidates = candidate_sources(topo, mask);
    let sources = pick_sources(topo, candidates.as_deref(), sample);
    if sources.is_empty() {
        return 0.0;
    }
    if dir != Direction::Out {
        topo.incoming();
    }
    let pool = FrontierPool::new(n);
    let partials: Vec<f64> = sources
        .par_iter()
        .map(|&s| {
            pool.with(|search| {
                let (mut level, mut sum) = (1u32, 0.0f64);
                search.start(topo, dir, &[s]);
                while search.advance(topo, dir, mask) {
                    sum += search.level().len() as f64 / f64::from(level);
                    level += 1;
                }
                search.reset();
                sum
            })
        })
        .collect();
    // Folded in source order, whatever the thread count.
    let sum: f64 = partials.iter().sum();
    let n_candidates = candidates.as_ref().map_or(n, Vec::len);
    let total = sum * n_candidates as f64 / sources.len() as f64;
    total / (n as f64 * (n as f64 - 1.0))
}

/// Each node's eccentricity: the most edges on a shortest path from it to a
/// node it reaches, following edges in `dir` (`Both` ignores direction).
/// NetworkX's `eccentricity` needs a (strongly) connected graph and raises
/// otherwise; here, as igraph's `eccentricity` does, a node counts only the
/// nodes it reaches, so one that reaches none (a sink, an isolated node) has
/// 0. The largest is the [`diameter`] and the smallest over the nodes that
/// reach something the radius. One breadth-first search per node, in
/// parallel.
pub fn eccentricity(topo: &Topology, mask: Option<&EdgeMask>, dir: Direction) -> Vec<u32> {
    let n = topo.n_nodes();
    if dir != Direction::Out {
        topo.incoming();
    }
    let pool = FrontierPool::new(n);
    (0..n as u32)
        .into_par_iter()
        .map(|s| {
            pool.with(|search| {
                let mut levels = 0u32;
                search.start(topo, dir, &[s]);
                while search.advance(topo, dir, mask) {
                    levels += 1;
                }
                search.reset();
                levels
            })
        })
        .collect()
}

/// How many BFS sources the diameter's lower bound searches from: a
/// deterministic stride over the candidates ([`sample_sources`]).
pub const DIAMETER_SAMPLE: usize = 128;

/// The most work, in node and edge visits (sources × (nodes + edges read per
/// search)), the diameter does to be exact when `approximate` is not given
/// (URSA-132).
///
/// Each search reads at most every node and every edge once, so the exact
/// diameter, a search from every candidate node, costs `n / 128` times the
/// bound's [`DIAMETER_SAMPLE`] searches. 2^30 visits is what the bound itself
/// does on a graph of 8M nodes and edges (128 × 2^23), so being exact by
/// default never costs more than a bound costs on a mid-sized graph. It
/// covers, in direction `out`, every graph of up to 4,096 nodes and 258,000
/// edges, or 20,000 nodes and 33,000 edges (a network of a few thousand
/// airports is exact). Above it the default is the bound, whatever the
/// graph's size: 128 searches.
pub const DIAMETER_EXACT_WORK: u64 = 1 << 30;

/// The diameter, and the sources it was computed from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Diameter {
    /// The longest shortest path over the reachable ordered pairs from the
    /// sources searched.
    pub value: i64,
    /// The sources searched.
    pub sources: usize,
    /// The nodes the sources were drawn from: those at an end of a kept
    /// edge (the others reach nothing and are reached by nothing).
    pub candidates: usize,
}

impl Diameter {
    /// Whether the value is the exact diameter: every candidate was searched
    /// from. Otherwise it is a lower bound.
    pub fn is_exact(&self) -> bool {
        self.sources == self.candidates
    }
}

/// Whether [`diameter`] with `approximate` unset is exact over `candidates`
/// sources: when the bound would search from every one of them anyway, or
/// the exact search's work is within [`DIAMETER_EXACT_WORK`].
fn exact_by_default(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    candidates: usize,
    dir: Direction,
) -> bool {
    if candidates <= DIAMETER_SAMPLE {
        return true;
    }
    let edges = mask.map_or(topo.n_edges(), EdgeMask::n_kept) as u64;
    // `Both` reads each row from either end.
    let edges = if dir == Direction::Both {
        2 * edges
    } else {
        edges
    };
    let per_search = topo.n_nodes() as u64 + edges;
    (candidates as u64).saturating_mul(per_search) <= DIAMETER_EXACT_WORK
}

/// The diameter: the longest shortest path over reachable ordered pairs,
/// following edges in `dir`. `0` when no pair is reachable.
///
/// - `approximate = Some(false)`: exact, the largest eccentricity over every
///   source.
/// - `Some(true)`: a lower bound from a deterministic stride of
///   [`DIAMETER_SAMPLE`] sources, exact when the graph has no more nodes.
/// - `None` (URSA-132): exact when that costs at most
///   [`DIAMETER_EXACT_WORK`] visits, the bound otherwise.
///
/// [`Diameter::is_exact`] says which the value is.
pub fn diameter(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    approximate: Option<bool>,
    dir: Direction,
) -> Diameter {
    let candidates = candidate_sources(topo, mask);
    let n = candidates.as_ref().map_or(topo.n_nodes(), Vec::len);
    let approximate = approximate.unwrap_or_else(|| !exact_by_default(topo, mask, n, dir));
    // Approximate: sample a bounded number of sources (deterministic stride).
    let frac = (approximate && n > 0).then(|| (DIAMETER_SAMPLE as f64 / n as f64).min(1.0));
    let sources = pick_sources(topo, candidates.as_deref(), frac);
    let (_sum, _count, max) = bfs_source_scan(topo, &sources, dir, mask);
    Diameter {
        value: max as i64,
        sources: sources.len(),
        candidates: n,
    }
}

/// `transitivity`'s one row: the global clustering coefficient and the
/// triangle count, reading edges as undirected.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transitivity {
    /// Three times the triangles over the connected triples (paths of two
    /// edges): `nx.transitivity(U)`; 0 when there is no triangle.
    pub transitivity: f64,
    /// The graph's triangles, each counted once.
    pub triangles: i64,
}

/// Transitivity from the per-node triangle counts and undirected degrees of
/// [`crate::algo::triangles_and_degrees`]. Each triangle is counted at each
/// of its three corners, and a node of degree `d` is the middle of
/// `d (d - 1) / 2` triples. The sums are of integers, so the value is the
/// same however they were counted.
pub fn transitivity_from(triangles: &[u64], degree: &[u32]) -> Transitivity {
    let corners: u64 = triangles.iter().sum();
    let triples: u128 = degree
        .iter()
        .map(|&d| u128::from(d) * u128::from(d.saturating_sub(1)) / 2)
        .sum();
    Transitivity {
        transitivity: match corners {
            0 => 0.0,
            c => c as f64 / triples as f64,
        },
        triangles: (corners / 3) as i64,
    }
}

/// Degree assortativity: the Pearson correlation of the degrees at the two
/// ends of an edge (Newman 2002), `nx.degree_assortativity_coefficient`.
/// Positive when hubs join hubs; negative when hubs join small nodes, as on
/// most route and technological networks. `None` when it is undefined: no
/// edge, or every edge end of the same degree (a regular graph), where
/// NetworkX gives NaN.
///
/// `Both` reads the graph as undirected, the simple view (one edge per
/// distinct pair, self-loops dropped): each edge counts once each way, with
/// the degrees of that view, `nx.degree_assortativity_coefficient(U)`.
/// `Out` correlates each kept row's source out-degree with its target
/// in-degree (NetworkX's default for a directed graph, `x='out', y='in'`),
/// degrees counting rows as [`crate::algo::degree`] does. (The reversed
/// graph's pairs are these swapped, and a correlation is symmetric, so `In`
/// is `Out`; the spec takes only `'out'` and `'both'`.)
pub fn assortativity(topo: &Topology, mask: Option<&EdgeMask>, dir: Direction) -> Option<f64> {
    match dir {
        Direction::Both => {
            let view = crate::algo::undirected_view(topo, mask);
            let adj = view.get();
            pearson(|f| {
                for u in 0..topo.n_nodes() as u32 {
                    let du = adj.degree(u) as f64;
                    for &v in adj.neighbors(u) {
                        f(du, adj.degree(v) as f64);
                    }
                }
            })
        }
        Direction::Out | Direction::In => {
            let out = crate::algo::degree(topo, mask, Direction::Out);
            let inc = crate::algo::degree(topo, mask, Direction::In);
            let ends = EdgeEnds::new(topo, mask, Direction::Out);
            pearson(|f| {
                ends.for_each(|u, v| f(f64::from(out[u as usize]), f64::from(inc[v as usize])))
            })
        }
    }
}

/// The Pearson correlation of the pairs `(x, y)` that `pairs` calls its
/// argument with, the same ones each time. `None` when it is undefined: no
/// pair, or every `x` or every `y` the same.
fn pearson(pairs: impl Fn(&mut dyn FnMut(f64, f64))) -> Option<f64> {
    // Two passes, means first, for accuracy; each sums in order, and nothing
    // is stored per pair.
    let (mut k, mut sx, mut sy) = (0u64, 0.0, 0.0);
    // Whether the values vary is asked of them, not of their spread: the
    // mean of equal values can differ from them by a rounding.
    let mut first = None;
    let (mut x_varies, mut y_varies) = (false, false);
    pairs(&mut |x, y| {
        let (x0, y0) = *first.get_or_insert((x, y));
        x_varies |= x != x0;
        y_varies |= y != y0;
        k += 1;
        sx += x;
        sy += y;
    });
    if !(x_varies && y_varies) {
        return None;
    }
    let (mx, my) = (sx / k as f64, sy / k as f64);
    let (mut sxy, mut sxx, mut syy) = (0.0, 0.0, 0.0);
    pairs(&mut |x, y| {
        let (dx, dy) = (x - mx, y - my);
        sxy += dx * dy;
        sxx += dx * dx;
        syy += dy * dy;
    });
    if sxx == 0.0 || syy == 0.0 {
        return None;
    }
    Some(sxy / (sxx * syy).sqrt())
}

/// [`attribute_assortativity`]'s result.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AttributeAssortativity {
    /// From -1 to 1; `None` when it is undefined.
    pub coefficient: Option<f64>,
    /// The edges with an end that has no value, which are not counted.
    pub left_out: u64,
    /// The edges, those left out included.
    pub edges: u64,
}

/// Assortativity by an attribute of the nodes (URSA-190), `values` one per
/// node or `None`: whether an edge's two ends are alike in it.
///
/// Numbers: the Pearson correlation of the values at an edge's two ends,
/// `nx.numeric_assortativity_coefficient`. `categorical`: Newman's
/// coefficient, `(tr(e) - Σ a_i b_i) / (1 - Σ a_i b_i)`, with `e` the share
/// of the edges between each two categories, `a` and `b` its row and column
/// sums, `nx.attribute_assortativity_coefficient`; a value is then only the
/// name of its category. An edge with an end that has no value is left out.
/// Undefined with no edge left, or every end of the same value (every
/// source or every target, for numbers), where NetworkX gives NaN.
///
/// The edges are those of [`assortativity`]: `Out` each kept row, source
/// against target, and `Both` the simple undirected view, each edge once
/// each way.
pub fn attribute_assortativity(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    values: &[Option<f64>],
    categorical: bool,
    dir: Direction,
) -> AttributeAssortativity {
    assert_eq!(values.len(), topo.n_nodes(), "one value per node");
    let ends = EdgeEnds::new(topo, mask, dir);
    let (mut calls, mut left_out) = (0u64, 0u64);
    ends.for_each(|u, v| {
        calls += 1;
        let known = values[u as usize].is_some() && values[v as usize].is_some();
        left_out += u64::from(!known);
    });
    let coefficient = if categorical {
        newman(&ends, values)
    } else {
        pearson(|f| {
            ends.for_each(|u, v| {
                if let (Some(x), Some(y)) = (values[u as usize], values[v as usize]) {
                    f(x, y);
                }
            })
        })
    };
    AttributeAssortativity {
        coefficient,
        left_out: ends.edges(left_out),
        edges: ends.edges(calls),
    }
}

/// Newman's assortativity coefficient of the categories `values` names, over
/// `ends`. Counted in integers, so exact until the one division.
fn newman(ends: &EdgeEnds, values: &[Option<f64>]) -> Option<f64> {
    let mut codes: HashMap<u64, u32> = HashMap::new();
    let category: Vec<Option<u32>> = values
        .iter()
        .map(|v| {
            v.map(|x| {
                let next = codes.len() as u32;
                *codes.entry(x.to_bits()).or_insert(next)
            })
        })
        .collect();
    let (mut from, mut to) = (vec![0u64; codes.len()], vec![0u64; codes.len()]);
    let (mut same, mut total) = (0u64, 0u64);
    ends.for_each(|u, v| {
        if let (Some(a), Some(b)) = (category[u as usize], category[v as usize]) {
            from[a as usize] += 1;
            to[b as usize] += 1;
            same += u64::from(a == b);
            total += 1;
        }
    });
    // Both sides of the fraction, times total².
    let total = i128::from(total);
    let by_chance: i128 = from
        .iter()
        .zip(&to)
        .map(|(&a, &b)| i128::from(a) * i128::from(b))
        .sum();
    let most = total * total - by_chance;
    (most != 0).then(|| (i128::from(same) * total - by_chance) as f64 / most as f64)
}

#[cfg(test)]
mod attribute_tests {
    use super::*;

    /// A category for every node on a path of 4 (0 - 1 - 2 - 3), and one
    /// node without.
    #[test]
    fn categories_by_hand() {
        let t = Topology::build(5, vec![0, 1, 2, 3], vec![1, 2, 3, 4]);
        let club = [Some(7.0), Some(7.0), Some(1.0), Some(1.0), None];
        // Out: e = [[1, 1], [0, 1]] / 3, a = (2, 1) / 3, b = (1, 2) / 3:
        // (2/3 - 4/9) / (1 - 4/9) = 2/5.
        let out = attribute_assortativity(&t, None, &club, true, Direction::Out);
        assert_eq!(
            out,
            AttributeAssortativity {
                coefficient: Some(0.4),
                left_out: 1,
                edges: 4
            }
        );
        // Both: tr = 4/6, a = b = (1/2, 1/2): (2/3 - 1/2) / (1/2) = 1/3.
        let both = attribute_assortativity(&t, None, &club, true, Direction::Both);
        assert_eq!(both.coefficient, Some(1.0 / 3.0));
        assert_eq!((both.left_out, both.edges), (1, 4));
    }

    /// The mean of three 0.1s is not 0.1, which must not look like a spread.
    #[test]
    fn one_value_is_undefined() {
        let t = Topology::build(4, vec![0, 1, 2], vec![1, 2, 3]);
        for value in [0.1, 1e300, 3.0] {
            let values = vec![Some(value); 4];
            for categorical in [false, true] {
                for dir in [Direction::Out, Direction::Both] {
                    let r = attribute_assortativity(&t, None, &values, categorical, dir);
                    assert_eq!(r.coefficient, None, "{value} {categorical} {dir:?}");
                }
            }
        }
    }
}
