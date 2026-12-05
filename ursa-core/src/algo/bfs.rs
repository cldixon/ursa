//! Single-source breadth-first search — the frontier kernel behind unweighted
//! `shortest_path` and the BFS-derived stats (`diameter`, `avg_path_length`).
//!
//! Two variants: [`bfs_distances`] records the hop distance to every node, and
//! [`shortest_path`] keeps predecessor pointers so a single source→target path
//! can be reconstructed. Both run to exhaustion (no `k` cap, unlike `k_hop`).
//! `bfs_distances` switches direction on large levels (see the `frontier` module);
//! `shortest_path` stays top-down, because which of several shortest paths it
//! returns depends on the order the search finds nodes in. Both read a large
//! top-down level on every thread, in a way that finds the nodes in the same
//! order and from the same parents as one thread does (URSA-81).
//!
//! Direction is a per-operation parameter. `Both` is a true undirected walk over
//! out- and in-neighbours, via the shared [`Topology::for_each_neighbor`] /
//! [`Topology::for_each_weighted_neighbor`] helpers.

use super::frontier::{atomic_u32s, top_down_goes_parallel, top_down_parallel, Frontier, Parents};
use crate::topology::{Direction, EdgeMask, Topology};

/// Hop distance from `source` to every node: `dist[v]` is the number of edges on
/// a shortest `source → v` path, or `-1` if `v` is unreachable. `dist[source]` is
/// `0`. An out-of-range `source` yields an all-`-1` vector.
///
/// The search switches to bottom-up steps on large levels and may split a
/// large level, of either kind, across threads (see the `frontier` module);
/// the distances are the same.
pub fn bfs_distances(topo: &Topology, source: u32, dir: Direction) -> Vec<i32> {
    let n = topo.n_nodes();
    let mut dist = vec![-1i32; n];
    if (source as usize) >= n {
        return dist;
    }
    if dir != Direction::Out {
        topo.incoming();
    }
    dist[source as usize] = 0;
    let mut search = Frontier::once(n);
    search.start(topo, dir, &[source]);
    let mut level = 1;
    while search.advance(topo, dir, None) {
        for &v in search.level() {
            dist[v as usize] = level;
        }
        level += 1;
    }
    dist
}

/// The unweighted shortest path from `source` to `target` as an inclusive dense
/// node sequence `[source, .., target]`, or `None` if `target` is unreachable.
/// `source == target` yields `Some(vec![source])` (a zero-edge path). Out-of-range
/// endpoints yield `None`.
pub fn shortest_path(
    topo: &Topology,
    source: u32,
    target: u32,
    dir: Direction,
) -> Option<Vec<u32>> {
    shortest_path_masked(topo, None, source, target, dir)
}

/// [`shortest_path`] over the subgraph view `mask` (`None`: the whole graph).
pub fn shortest_path_masked(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    source: u32,
    target: u32,
    dir: Direction,
) -> Option<Vec<u32>> {
    let n = topo.n_nodes();
    if (source as usize) >= n || (target as usize) >= n {
        return None;
    }
    if source == target {
        return Some(vec![source]);
    }

    // parent[v] is v's parent plus one, and 0 while v is unvisited (the source
    // is its own parent). Zero is the clean state so that the array comes
    // zeroed from the allocator and the pages a search never reaches are
    // never written: filling it with -1 cost 8n bytes of writes before a
    // search that may touch a few thousand nodes. A node index is below
    // `u32::MAX` (`n_nodes <= u32::MAX`), so the plus one fits.
    let mut parent = vec![0u32; n];
    parent[source as usize] = source + 1;
    let mut frontier = vec![source];
    let mut next = Vec::new();
    let mut found = false;
    // The scratch of the parallel steps, allocated by the first one.
    let mut claim = Vec::new();

    'search: while !frontier.is_empty() {
        next.clear();
        if top_down_goes_parallel(topo, dir, &frontier) {
            // A large level, on every thread (URSA-81): the same next level
            // in the same order, and each node's parent the frontier node
            // that the loop below finds it from. The loop stops at the node
            // that reaches the target and this reads the whole level, which
            // changes no parent on the path.
            let marks = Parents(atomic_u32s(&mut parent));
            top_down_parallel(topo, dir, mask, &frontier, &mut claim, &marks, &mut next);
            if parent[target as usize] != 0 {
                found = true;
                break 'search;
            }
            std::mem::swap(&mut frontier, &mut next);
            continue;
        }
        for &u in &frontier {
            let mut hit = false;
            topo.for_each_neighbor(u, dir, mask, |v| {
                if parent[v as usize] == 0 {
                    parent[v as usize] = u + 1;
                    if v == target {
                        hit = true;
                    }
                    next.push(v);
                }
            });
            if hit {
                found = true;
                break 'search;
            }
        }
        std::mem::swap(&mut frontier, &mut next);
    }

    if !found {
        return None;
    }
    Some(backtrack(&parent, source, target))
}

/// The path `[source, .., target]` read off `parent` (each node's parent plus
/// one): target back to source, then reversed into forward order.
fn backtrack(parent: &[u32], source: u32, target: u32) -> Vec<u32> {
    let mut path = vec![target];
    let mut cur = target;
    while cur != source {
        cur = parent[cur as usize] - 1;
        path.push(cur);
    }
    path.reverse();
    path
}

/// Total order over `f64` (only `PartialOrd` by default) so distances can key a
/// `BinaryHeap`. Uses `total_cmp`, which orders NaN consistently; real distances
/// here are non-negative and finite. Shared by the weighted kernels (Dijkstra
/// distances, weighted Brandes).
#[derive(PartialEq)]
pub(crate) struct TotalF64(pub(crate) f64);
impl Eq for TotalF64 {}
impl PartialOrd for TotalF64 {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for TotalF64 {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

/// Weighted single-source distances (Dijkstra): `dist[v]` is the minimum total
/// edge weight from `source` to `v`, `+INFINITY` if unreachable, `0.0` for the
/// source. The weighted analogue of [`bfs_distances`], reused by weighted
/// closeness. `weights` must be non-negative (validated by the caller).
pub fn dijkstra_distances(
    topo: &Topology,
    weights: &[f64],
    source: u32,
    dir: Direction,
) -> Vec<f64> {
    assert_eq!(
        weights.len(),
        topo.n_edges(),
        "weights length must equal the edge count"
    );
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;

    let n = topo.n_nodes();
    let mut dist = vec![f64::INFINITY; n];
    if (source as usize) >= n {
        return dist;
    }
    let mut settled = vec![false; n];
    dist[source as usize] = 0.0;
    let mut heap = BinaryHeap::new();
    heap.push(Reverse((TotalF64(0.0), source)));

    while let Some(Reverse((TotalF64(du), u))) = heap.pop() {
        if settled[u as usize] {
            continue;
        }
        settled[u as usize] = true;
        topo.for_each_weighted_neighbor(u, weights, dir, None, |v, w| {
            if !settled[v as usize] {
                let nd = du + w;
                if nd < dist[v as usize] {
                    dist[v as usize] = nd;
                    heap.push(Reverse((TotalF64(nd), v)));
                }
            }
        });
    }
    dist
}

/// Weighted single-pair shortest path (Dijkstra). Returns the inclusive dense node
/// sequence `[source, .., target]` of minimum total edge weight, or `None` if
/// `target` is unreachable. `source == target` yields `Some(vec![source])`;
/// out-of-range endpoints yield `None`. Mirrors [`shortest_path`]'s return shape.
///
/// `weights[e]` is the weight of original edge row `e` (`weights.len() ==
/// topo.n_edges()`), gathered per CSR slot via `Adjacency::edge_ids`. Weights must
/// be non-negative (Dijkstra's requirement); the caller validates this.
pub fn shortest_path_weighted(
    topo: &Topology,
    weights: &[f64],
    source: u32,
    target: u32,
    dir: Direction,
) -> Option<Vec<u32>> {
    shortest_path_weighted_with_cost(topo, weights, source, target, dir).map(|(path, _)| path)
}

/// Like [`shortest_path_weighted`], but also returns the cumulative cost to each
/// node on the route: `costs[i]` is the minimum total edge weight from `source` to
/// `path[i]`, so `costs[0] == 0.0` and `costs.last()` is the whole path's cost.
/// These are the exact `dist[]` values Dijkstra already settled (correct even when
/// parallel edges connect two nodes — the settled distance reflects the minimum),
/// read off for free during backtrack rather than recomputed.
pub fn shortest_path_weighted_with_cost(
    topo: &Topology,
    weights: &[f64],
    source: u32,
    target: u32,
    dir: Direction,
) -> Option<(Vec<u32>, Vec<f64>)> {
    shortest_path_weighted_with_cost_masked(topo, None, weights, source, target, dir)
}

/// [`shortest_path_weighted_with_cost`] over the subgraph view `mask` (`None`:
/// the whole graph).
pub fn shortest_path_weighted_with_cost_masked(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    weights: &[f64],
    source: u32,
    target: u32,
    dir: Direction,
) -> Option<(Vec<u32>, Vec<f64>)> {
    assert_eq!(
        weights.len(),
        topo.n_edges(),
        "weights length must equal the edge count"
    );
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;

    let n = topo.n_nodes();
    if (source as usize) >= n || (target as usize) >= n {
        return None;
    }
    if source == target {
        return Some((vec![source], vec![0.0]));
    }

    // Zero is the clean state of all three arrays, so they come zeroed from
    // the allocator and a search writes only the pages it reaches (see
    // `shortest_path_masked`). parent[v] is v's parent plus one, 0 while no
    // edge has reached v; dist[v] is read only once parent[v] is set, and an
    // unreached node's distance is taken as infinite, as when the array was
    // filled with it.
    let mut dist = vec![0.0f64; n];
    let mut parent = vec![0u32; n];
    let mut settled = vec![false; n];
    parent[source as usize] = source + 1;

    // Min-heap on tentative distance, ties by original id
    // (`Topology::original_ids`), so a locality relabel (#172) settles the
    // nodes in the same order and picks the same path among equal ones.
    let mut heap = BinaryHeap::new();
    heap.push(Reverse((TotalF64(0.0), topo.original_id(source))));

    while let Some(Reverse((TotalF64(du), o))) = heap.pop() {
        let u = topo.node_of_original(o);
        if settled[u as usize] {
            continue; // stale heap entry
        }
        settled[u as usize] = true;
        if u == target {
            break; // settled the target — its distance is final
        }
        topo.for_each_weighted_neighbor(u, weights, dir, mask, |v, w| {
            if !settled[v as usize] {
                let nd = du + w;
                let known = if parent[v as usize] == 0 {
                    f64::INFINITY
                } else {
                    dist[v as usize]
                };
                if nd < known {
                    dist[v as usize] = nd;
                    parent[v as usize] = u + 1;
                    heap.push(Reverse((TotalF64(nd), topo.original_id(v))));
                }
            }
        });
    }

    if !settled[target as usize] {
        return None; // unreachable
    }
    let path = backtrack(&parent, source, target);
    // Cumulative cost to each node on the route, in the same forward order.
    let costs: Vec<f64> = path.iter().map(|&v| dist[v as usize]).collect();
    Some((path, costs))
}

#[cfg(test)]
mod tests {
    use super::*;

    // path 0 -> 1 -> 2 -> 3, plus a branch 1 -> 4
    fn path() -> Topology {
        Topology::build(5, vec![0, 1, 2, 1], vec![1, 2, 3, 4])
    }

    #[test]
    fn distances_along_a_path() {
        let t = path();
        let d = bfs_distances(&t, 0, Direction::Out);
        assert_eq!(d[0], 0);
        assert_eq!(d[1], 1);
        assert_eq!(d[2], 2);
        assert_eq!(d[3], 3);
        assert_eq!(d[4], 2); // 0 -> 1 -> 4
    }

    #[test]
    fn unreachable_is_negative_one() {
        let t = path();
        // node 3 has no out-edges; from 3 nothing else is reachable
        let d = bfs_distances(&t, 3, Direction::Out);
        assert_eq!(d[3], 0);
        assert_eq!(d[0], -1);
        assert_eq!(d[1], -1);
    }

    #[test]
    fn both_direction_merges_adjacencies() {
        let t = path();
        // undirected: from 3 we can walk back to 0 (dist 3) and to 4 (3->2->1->4 = 3)
        let d = bfs_distances(&t, 3, Direction::Both);
        assert_eq!(d[0], 3);
        assert_eq!(d[4], 3);
    }

    #[test]
    fn shortest_path_reconstructs_the_route() {
        let t = path();
        assert_eq!(
            shortest_path(&t, 0, 3, Direction::Out),
            Some(vec![0, 1, 2, 3])
        );
        assert_eq!(shortest_path(&t, 0, 4, Direction::Out), Some(vec![0, 1, 4]));
    }

    #[test]
    fn shortest_path_source_equals_target() {
        let t = path();
        assert_eq!(shortest_path(&t, 2, 2, Direction::Out), Some(vec![2]));
    }

    #[test]
    fn shortest_path_unreachable_is_none() {
        let t = path();
        // no directed path 3 -> 0
        assert_eq!(shortest_path(&t, 3, 0, Direction::Out), None);
        // out-of-range endpoint
        assert_eq!(shortest_path(&t, 0, 99, Direction::Out), None);
    }

    #[test]
    fn shortest_path_backward_via_in_edges() {
        let t = path();
        assert_eq!(
            shortest_path(&t, 3, 0, Direction::In),
            Some(vec![3, 2, 1, 0])
        );
    }

    #[test]
    fn weighted_prefers_cheaper_longer_route() {
        // 0->1->3 (cost 1+1=2, two hops) vs the direct 0->3 (cost 5, one hop).
        // Unweighted BFS takes the single hop; Dijkstra takes the cheaper route.
        // edge rows: 0=(0->1), 1=(1->3), 2=(0->3)
        let t = Topology::build(4, vec![0, 1, 0], vec![1, 3, 3]);
        assert_eq!(shortest_path(&t, 0, 3, Direction::Out), Some(vec![0, 3]));
        assert_eq!(
            shortest_path_weighted(&t, &[1.0, 1.0, 5.0], 0, 3, Direction::Out),
            Some(vec![0, 1, 3])
        );
        // Make the direct edge cheap and the two-hop route expensive -> flips back.
        assert_eq!(
            shortest_path_weighted(&t, &[5.0, 5.0, 1.0], 0, 3, Direction::Out),
            Some(vec![0, 3])
        );
    }

    #[test]
    fn weighted_source_equals_target_and_unreachable() {
        let t = Topology::build(4, vec![0, 1, 0], vec![1, 3, 3]);
        assert_eq!(
            shortest_path_weighted(&t, &[1.0, 1.0, 5.0], 2, 2, Direction::Out),
            Some(vec![2])
        );
        // node 2 is isolated -> unreachable target
        assert_eq!(
            shortest_path_weighted(&t, &[1.0, 1.0, 5.0], 0, 2, Direction::Out),
            None
        );
    }

    #[test]
    fn weighted_with_cost_reports_cumulative_distance() {
        // 0->1 (1), 1->3 (1), 0->3 (5). Cheapest 0->3 is via 1 at total cost 2.
        let t = Topology::build(4, vec![0, 1, 0], vec![1, 3, 3]);
        let (path, costs) =
            shortest_path_weighted_with_cost(&t, &[1.0, 1.0, 5.0], 0, 3, Direction::Out).unwrap();
        assert_eq!(path, vec![0, 1, 3]);
        // Cumulative cost to each node on the route: source 0.0, then 1.0, then 2.0.
        assert_eq!(costs, vec![0.0, 1.0, 2.0]);
        // source == target: single node, zero cost.
        assert_eq!(
            shortest_path_weighted_with_cost(&t, &[1.0, 1.0, 5.0], 0, 0, Direction::Out),
            Some((vec![0], vec![0.0]))
        );
        // A parallel cheaper edge is honored: add a second 0->3 at cost 0.5.
        let t2 = Topology::build(4, vec![0, 1, 0, 0], vec![1, 3, 3, 3]);
        let (p2, c2) =
            shortest_path_weighted_with_cost(&t2, &[1.0, 1.0, 5.0, 0.5], 0, 3, Direction::Out)
                .unwrap();
        assert_eq!(p2, vec![0, 3]);
        assert_eq!(c2, vec![0.0, 0.5]);
    }

    /// splitmix64.
    fn next(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// `shortest_path_masked` as it was with an `i64` parent array filled
    /// with -1: the reference the zero-default scratch is compared with.
    fn path_filled(
        topo: &Topology,
        mask: Option<&EdgeMask>,
        source: u32,
        target: u32,
        dir: Direction,
    ) -> Option<Vec<u32>> {
        let n = topo.n_nodes();
        if (source as usize) >= n || (target as usize) >= n {
            return None;
        }
        if source == target {
            return Some(vec![source]);
        }
        let mut parent = vec![-1i64; n];
        parent[source as usize] = source as i64;
        let mut frontier = vec![source];
        let mut next = Vec::new();
        let mut found = false;
        'search: while !frontier.is_empty() {
            next.clear();
            for &u in &frontier {
                let mut hit = false;
                topo.for_each_neighbor(u, dir, mask, |v| {
                    if parent[v as usize] < 0 {
                        parent[v as usize] = u as i64;
                        if v == target {
                            hit = true;
                        }
                        next.push(v);
                    }
                });
                if hit {
                    found = true;
                    break 'search;
                }
            }
            std::mem::swap(&mut frontier, &mut next);
        }
        if !found {
            return None;
        }
        let mut path = vec![target];
        let mut cur = target;
        while cur != source {
            cur = parent[cur as usize] as u32;
            path.push(cur);
        }
        path.reverse();
        Some(path)
    }

    /// `shortest_path_weighted_with_cost_masked` as it was with `dist` filled
    /// with infinity and `parent` with -1.
    fn weighted_filled(
        topo: &Topology,
        mask: Option<&EdgeMask>,
        weights: &[f64],
        source: u32,
        target: u32,
        dir: Direction,
    ) -> Option<(Vec<u32>, Vec<f64>)> {
        use std::cmp::Reverse;
        use std::collections::BinaryHeap;
        let n = topo.n_nodes();
        if (source as usize) >= n || (target as usize) >= n {
            return None;
        }
        if source == target {
            return Some((vec![source], vec![0.0]));
        }
        let mut dist = vec![f64::INFINITY; n];
        let mut parent = vec![-1i64; n];
        let mut settled = vec![false; n];
        dist[source as usize] = 0.0;
        parent[source as usize] = source as i64;
        let mut heap = BinaryHeap::new();
        heap.push(Reverse((TotalF64(0.0), topo.original_id(source))));
        while let Some(Reverse((TotalF64(du), o))) = heap.pop() {
            let u = topo.node_of_original(o);
            if settled[u as usize] {
                continue;
            }
            settled[u as usize] = true;
            if u == target {
                break;
            }
            topo.for_each_weighted_neighbor(u, weights, dir, mask, |v, w| {
                if !settled[v as usize] {
                    let nd = du + w;
                    if nd < dist[v as usize] {
                        dist[v as usize] = nd;
                        parent[v as usize] = u as i64;
                        heap.push(Reverse((TotalF64(nd), topo.original_id(v))));
                    }
                }
            });
        }
        if !settled[target as usize] {
            return None;
        }
        let mut path = vec![target];
        let mut cur = target;
        while cur != source {
            cur = parent[cur as usize] as u32;
            path.push(cur);
        }
        path.reverse();
        let costs: Vec<f64> = path.iter().map(|&v| dist[v as usize]).collect();
        Some((path, costs))
    }

    /// A random graph with a mask and weights that tie often: small integers,
    /// zeros, and a few infinite and NaN ones (which no path may use).
    fn random(n: usize, m: usize, seed: u64) -> (Topology, EdgeMask, Vec<f64>) {
        let mut st = seed;
        let (src, dst): (Vec<u32>, Vec<u32>) = (0..m)
            .map(|_| {
                (
                    (next(&mut st) % n as u64) as u32,
                    (next(&mut st) % n as u64) as u32,
                )
            })
            .unzip();
        let keep: Vec<bool> = (0..m).map(|_| !next(&mut st).is_multiple_of(4)).collect();
        let weights: Vec<f64> = (0..m)
            .map(|_| match next(&mut st) % 40 {
                0 => f64::INFINITY,
                1 => f64::NAN,
                x => (x % 4) as f64,
            })
            .collect();
        (
            Topology::build(n, src, dst),
            EdgeMask::from_bools(&keep),
            weights,
        )
    }

    /// A path and its costs, the costs as bits.
    fn bits(r: Option<(Vec<u32>, Vec<f64>)>) -> Option<(Vec<u32>, Vec<u64>)> {
        r.map(|(p, c)| (p, c.iter().map(|x| x.to_bits()).collect()))
    }

    #[test]
    fn zero_default_scratch_finds_the_same_paths() {
        for (n, m) in [(50, 60), (200, 500), (200, 3000)] {
            let (t, mask, weights) = random(n, m, 7 + m as u64);
            let mut st = 99;
            for dir in [Direction::Out, Direction::In, Direction::Both] {
                for mk in [None, Some(&mask)] {
                    for _ in 0..200 {
                        // Now and then an endpoint out of range.
                        let s = (next(&mut st) % (n as u64 + 2)) as u32;
                        let d = (next(&mut st) % (n as u64 + 2)) as u32;
                        assert_eq!(
                            shortest_path_masked(&t, mk, s, d, dir),
                            path_filled(&t, mk, s, d, dir),
                            "n={n} m={m} {dir:?} {s}->{d}"
                        );
                        assert_eq!(
                            bits(shortest_path_weighted_with_cost_masked(
                                &t, mk, &weights, s, d, dir
                            )),
                            bits(weighted_filled(&t, mk, &weights, s, d, dir)),
                            "n={n} m={m} {dir:?} {s}->{d}"
                        );
                    }
                }
            }
        }
    }

    /// Timing, not a check: a short search in a graph of 40M nodes, with the
    /// filled scratch and the zero-default one.
    /// `cargo test -p ursa-core --release shortest_path_scratch_timing -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn shortest_path_scratch_timing() {
        let n = 40_000_000usize;
        // A ring over the first 2000 nodes; the rest are isolated.
        let src: Vec<u32> = (0..2000).collect();
        let dst: Vec<u32> = (0..2000).map(|i| (i + 1) % 2000).collect();
        let weights = vec![1.0; 2000];
        let t = Topology::build(n, src, dst);
        let time = |f: &dyn Fn() -> usize| {
            let mut best = f64::INFINITY;
            for _ in 0..5 {
                let start = std::time::Instant::now();
                std::hint::black_box(f());
                best = best.min(start.elapsed().as_secs_f64() * 1e3);
            }
            best
        };
        let dir = Direction::Out;
        println!(
            "unweighted: filled {:.2} ms, zero-default {:.2} ms",
            time(&|| path_filled(&t, None, 0, 1000, dir).unwrap().len()),
            time(&|| shortest_path(&t, 0, 1000, dir).unwrap().len()),
        );
        println!(
            "weighted: filled {:.2} ms, zero-default {:.2} ms",
            time(&|| weighted_filled(&t, None, &weights, 0, 1000, dir)
                .unwrap()
                .0
                .len()),
            time(
                &|| shortest_path_weighted_with_cost(&t, &weights, 0, 1000, dir)
                    .unwrap()
                    .0
                    .len()
            ),
        );
    }

    #[test]
    fn a_path_through_the_last_node_index() {
        // Parents are stored plus one: the highest index must round-trip.
        let n = 70_000u32;
        let t = Topology::build(n as usize, vec![0, n - 1], vec![n - 1, 5]);
        assert_eq!(
            shortest_path(&t, 0, 5, Direction::Out),
            Some(vec![0, n - 1, 5])
        );
        assert_eq!(
            shortest_path_weighted_with_cost(&t, &[2.0, 3.0], 0, 5, Direction::Out),
            Some((vec![0, n - 1, 5], vec![0.0, 2.0, 5.0]))
        );
    }
}
