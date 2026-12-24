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
//! `shortest_path` searches from both ends when the reverse adjacency is at
//! hand (URSA-104): forward from the source, backward from the target, until
//! the two meet, and returns the same path the one-ended search would. With
//! direction `out` and no transpose in memory it searches from the source
//! alone, as before, rather than build one for a point query.
//!
//! Direction is a per-operation parameter. `Both` is a true undirected walk over
//! out- and in-neighbours, via the shared [`Topology::for_each_neighbor`] /
//! [`Topology::for_each_weighted_neighbor`] helpers.

use super::delta_stepping::{self, Handover, Limit};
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
    shortest_path_counted(topo, mask, source, target, dir, true).0
}

/// [`shortest_path_masked`], with the number of nodes the search reached
/// (each endpoint counted once per side that starts from it). With
/// `bidirectional` false it is always the one-ended search: the reference
/// the two-ended one is compared with, in tests and in the `rmat_kernel`
/// example. Not a stable interface.
#[doc(hidden)]
pub fn shortest_path_counted(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    source: u32,
    target: u32,
    dir: Direction,
    bidirectional: bool,
) -> (Option<Vec<u32>>, usize) {
    let n = topo.n_nodes();
    if (source as usize) >= n || (target as usize) >= n {
        return (None, 0);
    }
    if source == target {
        return (Some(vec![source]), 1);
    }
    let mut touched = 0;
    let path = if bidirectional && reverse_at_hand(topo, mask, dir) {
        two_ended(topo, mask, source, target, dir, &mut touched)
    } else {
        one_ended(topo, mask, source, target, dir, &mut touched)
    };
    (path, touched)
}

/// `dir` walked backwards: a `u -> v` step in `dir` is a `v -> u` step in
/// the result, through the same edge row.
fn reversed(dir: Direction) -> Direction {
    match dir {
        Direction::Out => Direction::In,
        Direction::In => Direction::Out,
        Direction::Both => Direction::Both,
    }
}

/// Whether a search from the target, against `dir`, costs nothing to set
/// up. In direction `in` or `both` the one-ended search reads the
/// in-adjacency anyway, so the transpose is built either way; in direction
/// `out` it is used only if it is in memory or stored in the index file
/// ([`Topology::incoming_is_cheap`], the rule the frontier kernels use): a
/// point query never builds it (URSA-104). With a mask, the adjacency only
/// the backward side reads must be in memory with its edge ids built as
/// well, as building them is a pass over every edge.
fn reverse_at_hand(topo: &Topology, mask: Option<&EdgeMask>, dir: Direction) -> bool {
    let ids_ready = |adj: &crate::topology::Adjacency| mask.is_none() || adj.edge_ids.is_built();
    match dir {
        Direction::Out if mask.is_none() => topo.incoming_is_cheap(),
        Direction::Out => topo.incoming_if_built().is_some_and(ids_ready),
        Direction::In => ids_ready(topo.out()),
        Direction::Both => true,
    }
}

/// The edges a step from `frontier` in `dir` reads.
fn frontier_edges(topo: &Topology, dir: Direction, frontier: &[u32]) -> u64 {
    let deg = |adj: &crate::topology::Adjacency| -> u64 {
        frontier.iter().map(|&u| u64::from(adj.degree(u))).sum()
    };
    match dir {
        Direction::Out => deg(topo.out()),
        Direction::In => deg(topo.incoming()),
        Direction::Both => deg(topo.out()) + deg(topo.incoming()),
    }
}

/// One level of one side of [`two_ended`]: every node first reached from
/// `frontier` in `dir` gets `seen[v] = mark` and goes to `next`, in the
/// order the one-ended search would find it. Whether one of them has been
/// reached by the other side (`other[v] != 0`).
#[allow(clippy::too_many_arguments)]
fn expand(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    dir: Direction,
    frontier: &[u32],
    seen: &mut [u32],
    other: &[u32],
    mark: u32,
    next: &mut Vec<u32>,
) -> bool {
    let mut met = false;
    next.clear();
    for &u in frontier {
        topo.for_each_neighbor(u, dir, mask, |v| {
            if seen[v as usize] == 0 {
                seen[v as usize] = mark;
                met |= other[v as usize] != 0;
                next.push(v);
            }
        });
    }
    met
}

/// The bidirectional search (URSA-104): a BFS from `source` along `dir` and
/// one from `target` against it, a whole level at a time, each step growing
/// the side whose frontier has fewer edges to read, until a level reaches a
/// node the other side has. Serial, so the same on any thread count.
///
/// It returns the path the one-ended search returns. That search keeps, for
/// each node, the first frontier node to reach it, and its levels come out
/// in the order of their nodes' first-found paths. So the path it returns
/// is the least shortest path when a path is read as the positions of its
/// steps in their nodes' neighbour lists, compared position by position.
/// Here that path is walked from the source: at each node, the first
/// neighbour (in `for_each_neighbor` order) that is one step nearer the
/// target along a shortest path. That needs the distance to the target of
/// every node on a shortest path, which the backward side gives for its
/// half; the forward half's nodes get theirs by a walk back from the
/// meeting level over the forward levels (the on-path nodes alone).
///
/// The scratch is zero while untouched, as the one-ended search's, so a
/// search writes only the pages it reaches.
fn two_ended(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    source: u32,
    target: u32,
    dir: Direction,
    touched: &mut usize,
) -> Option<Vec<u32>> {
    let n = topo.n_nodes();
    let back = reversed(dir);
    // fwd[v] is the distance from the source plus one, bwd[v] the distance
    // to the target plus one; 0 while not reached. A distance is below
    // `n <= u32::MAX`, so the plus one fits.
    let mut fwd = vec![0u32; n];
    let mut bwd = vec![0u32; n];
    fwd[source as usize] = 1;
    bwd[target as usize] = 1;
    *touched += 2;
    let (mut ff, mut bf) = (vec![source], vec![target]);
    // The levels the frontiers are at.
    let (mut a, mut b) = (0u32, 0u32);
    let mut next = Vec::new();
    loop {
        if ff.is_empty() || bf.is_empty() {
            return None;
        }
        // Ties go forward, so the choice depends on the graph alone.
        let met = if frontier_edges(topo, dir, &ff) <= frontier_edges(topo, back, &bf) {
            a += 1;
            let met = expand(topo, mask, dir, &ff, &mut fwd, &bwd, a + 1, &mut next);
            std::mem::swap(&mut ff, &mut next);
            *touched += ff.len();
            met
        } else {
            b += 1;
            let met = expand(topo, mask, back, &bf, &mut bwd, &fwd, b + 1, &mut next);
            std::mem::swap(&mut bf, &mut next);
            *touched += bf.len();
            met
        };
        if met {
            break;
        }
    }

    // No level met before this one, so the distance is a + b; the forward
    // level `a` nodes the backward side has reached are at exactly `b` from
    // the target (one nearer would have met sooner), and they are the
    // shortest paths' nodes at that level. Each forward level below gets
    // its on-path nodes, and their distance to the target, from the level
    // above: the nodes of the level with an edge into an on-path node.
    let d = a + b;
    let mut layer: Vec<u32> = ff
        .iter()
        .copied()
        .filter(|&v| bwd[v as usize] != 0)
        .collect();
    for j in (0..a).rev() {
        next.clear();
        for &w in &layer {
            topo.for_each_neighbor(w, back, mask, |u| {
                if fwd[u as usize] == j + 1 && bwd[u as usize] == 0 {
                    bwd[u as usize] = d - j + 1;
                    next.push(u);
                }
            });
        }
        std::mem::swap(&mut layer, &mut next);
    }

    // From the source, the first neighbour a step nearer the target each
    // time. Every node with `bwd` set has its true distance there, and
    // every node on a shortest path has it set.
    let mut path = Vec::with_capacity(d as usize + 1);
    path.push(source);
    let mut cur = source;
    for j in 0..d {
        let want = d - j; // a distance of d - j - 1, plus one
        let mut step = None;
        topo.for_each_neighbor(cur, dir, mask, |v| {
            if step.is_none() && bwd[v as usize] == want {
                step = Some(v);
            }
        });
        cur = step.expect("a node on a shortest path has a next step");
        path.push(cur);
    }
    debug_assert_eq!(cur, target);
    Some(path)
}

/// The one-ended search: from `source` until a level reaches `target`. The
/// fallback when the backward side would need a transpose built.
fn one_ended(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    source: u32,
    target: u32,
    dir: Direction,
    touched: &mut usize,
) -> Option<Vec<u32>> {
    let n = topo.n_nodes();
    // parent[v] is v's parent plus one, and 0 while v is unvisited (the source
    // is its own parent). Zero is the clean state so that the array comes
    // zeroed from the allocator and the pages a search never reaches are
    // never written: filling it with -1 cost 8n bytes of writes before a
    // search that may touch a few thousand nodes. A node index is below
    // `u32::MAX` (`n_nodes <= u32::MAX`), so the plus one fits.
    let mut parent = vec![0u32; n];
    parent[source as usize] = source + 1;
    *touched += 1;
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
            *touched += next.len();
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
                *touched += next.len();
                break 'search;
            }
        }
        *touched += next.len();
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

/// A tentative distance per node, infinite until it is set. Each is kept as
/// its bits XORed with infinity's, so the clean state is all zero bits: the
/// array comes zeroed from the allocator, and a search writes only the pages
/// it reaches rather than filling a slot for every node of the graph first
/// (URSA-100). Every `f64` reads back bit for bit.
pub(super) struct TentativeDistances(Vec<u64>);

impl TentativeDistances {
    const CLEAN: u64 = f64::INFINITY.to_bits();

    pub(super) fn new(n: usize) -> Self {
        TentativeDistances(vec![0; n])
    }

    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    #[inline(always)]
    pub(super) fn get(&self, v: u32) -> f64 {
        f64::from_bits(self.0[v as usize] ^ Self::CLEAN)
    }

    /// Every node's distance, in node order.
    pub(super) fn iter(&self) -> impl Iterator<Item = f64> + '_ {
        self.0
            .iter()
            .map(|&bits| f64::from_bits(bits ^ Self::CLEAN))
    }

    #[inline(always)]
    pub(super) fn set(&mut self, v: u32, d: f64) {
        self.0[v as usize] = d.to_bits() ^ Self::CLEAN;
    }

    /// Back to infinite.
    #[inline(always)]
    pub(super) fn clear(&mut self, v: u32) {
        self.0[v as usize] = 0;
    }
}

/// Weighted single-source distances (Dijkstra): `dist[v]` is the minimum total
/// edge weight from `source` to `v`, `+INFINITY` if unreachable, `0.0` for the
/// source. The weighted analogue of [`bfs_distances`], reused by weighted
/// closeness. `weights` must be non-negative (validated by the caller).
///
/// A search that reads many edges goes on as delta-stepping, on every thread
/// (URSA-105, see the `delta_stepping` module); the distances are the same,
/// bit for bit.
pub fn dijkstra_distances(
    topo: &Topology,
    weights: &[f64],
    source: u32,
    dir: Direction,
) -> Vec<f64> {
    dijkstra_handing_over(topo, weights, source, dir, Handover::of(topo, 0, 0))
}

/// [`dijkstra_distances`], as delta-stepping from `handover` on.
pub(super) fn dijkstra_handing_over(
    topo: &Topology,
    weights: &[f64],
    source: u32,
    dir: Direction,
    handover: Handover,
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

    let mut left = handover.edges;

    while let Some(Reverse((TotalF64(du), u))) = heap.pop() {
        if settled[u as usize] {
            continue;
        }
        if handover.due(&mut left, heap.len()) {
            // Without a width the search stays as it is.
            if let Some(plan) = delta_stepping::plan(topo, None, weights, dir) {
                let queued = heap.into_iter().map(|Reverse((d, v))| (d.0, v));
                let queued = queued.chain([(du, u)]).collect();
                delta_stepping::finish(
                    topo,
                    None,
                    weights,
                    dir,
                    Limit::Distance(f64::INFINITY),
                    plan.delta,
                    &mut dist,
                    queued,
                );
                return dist;
            }
        }
        left = left.saturating_sub(delta_stepping::edges_of(topo, dir, u));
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
    let n = topo.n_nodes();
    if (source as usize) >= n || (target as usize) >= n {
        return None;
    }
    if source == target {
        return Some((vec![source], vec![0.0]));
    }
    let handover = Handover::of(topo, delta_stepping::PATH_MIN_GRAPH, 0);
    match weighted_path(topo, mask, weights, source, target, dir, handover) {
        Search::Done(path) => path,
        // The parallel search cannot tell which of the equal paths is this
        // one's (rare: see `first_settled_parents`).
        Search::Unsure => {
            match weighted_path(topo, mask, weights, source, target, dir, Handover::NEVER) {
                Search::Done(path) => path,
                Search::Unsure => unreachable!("the serial search is sure"),
            }
        }
    }
}

/// What a [`weighted_path`] search came to.
pub(super) enum Search {
    Done(Option<(Vec<u32>, Vec<f64>)>),
    /// The parallel half found the distances but not which path.
    Unsure,
}

/// [`shortest_path_weighted_with_cost_masked`] for two different nodes of the
/// graph: Dijkstra, and from `handover` on, delta-stepping.
pub(super) fn weighted_path(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    weights: &[f64],
    source: u32,
    target: u32,
    dir: Direction,
    handover: Handover,
) -> Search {
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;

    let n = topo.n_nodes();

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
    let mut left = handover.edges;
    let mut heap = BinaryHeap::new();
    heap.push(Reverse((TotalF64(0.0), topo.original_id(source))));

    while let Some(Reverse((TotalF64(du), o))) = heap.pop() {
        let u = topo.node_of_original(o);
        if settled[u as usize] {
            continue; // stale heap entry
        }
        if u != target && handover.due(&mut left, heap.len()) {
            // Without a width the search stays as it is.
            // With zero weights the parallel half would seldom be sure of the
            // path (see `first_settled_parents`).
            let plan = delta_stepping::plan(topo, mask, weights, dir).filter(|p| !p.zeros);
            if let Some(plan) = plan {
                let queued = heap.into_iter().map(|Reverse((d, o))| (d.0, o));
                let queued = queued
                    .chain([(du, o)])
                    .map(|(d, o)| (d, topo.node_of_original(o)))
                    .collect();
                delta_stepping::unreached_to_infinity(&mut dist, &parent);
                drop((parent, settled));
                let limit = Limit::Node(target);
                delta_stepping::finish(
                    topo, mask, weights, dir, limit, plan.delta, &mut dist, queued,
                );
                if dist[target as usize] == f64::INFINITY {
                    return Search::Done(None);
                }
                return match delta_stepping::first_settled_parents(
                    topo, mask, weights, dir, &mut dist, source, target,
                ) {
                    Some(parent) => {
                        Search::Done(Some(path_and_costs(&parent, &dist, source, target)))
                    }
                    None => Search::Unsure,
                };
            }
        }
        left = left.saturating_sub(delta_stepping::edges_of(topo, dir, u));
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
        return Search::Done(None); // unreachable
    }
    Search::Done(Some(path_and_costs(&parent, &dist, source, target)))
}

/// The path read off `parent` ([`backtrack`]), and the cumulative cost to
/// each node on it, in the same forward order.
fn path_and_costs(parent: &[u32], dist: &[f64], source: u32, target: u32) -> (Vec<u32>, Vec<f64>) {
    let path = backtrack(parent, source, target);
    let costs = path.iter().map(|&v| dist[v as usize]).collect();
    (path, costs)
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

    /// A path and the nodes its search reached.
    type Counted = (Option<Vec<u32>>, usize);

    /// Both kernels on one query: the two-ended one (the reverse adjacency
    /// and the edge ids are built first, so it runs whatever the direction
    /// and mask) and the one-ended reference, with the nodes each reached.
    fn both_kernels(
        t: &Topology,
        mask: Option<&EdgeMask>,
        s: u32,
        d: u32,
        dir: Direction,
    ) -> (Counted, Counted) {
        let _ = (t.out().edge_ids.get(), t.incoming().edge_ids.get());
        assert!(reverse_at_hand(t, mask, dir));
        let two = shortest_path_counted(t, mask, s, d, dir, true);
        let one = shortest_path_counted(t, mask, s, d, dir, false);
        (two, one)
    }

    /// A random multigraph: duplicate edges, self loops, and (when sparse)
    /// isolated nodes and many components.
    fn multigraph(n: usize, m: usize, seed: u64) -> (Topology, EdgeMask) {
        let mut st = seed;
        let mut src = Vec::with_capacity(m + m / 8);
        let mut dst = Vec::with_capacity(m + m / 8);
        for _ in 0..m {
            let u = (next(&mut st) % n as u64) as u32;
            let v = match next(&mut st) % 16 {
                0 => u, // a self loop
                _ => (next(&mut st) % n as u64) as u32,
            };
            src.push(u);
            dst.push(v);
            if next(&mut st).is_multiple_of(8) {
                // the same edge again
                src.push(u);
                dst.push(v);
            }
        }
        let keep: Vec<bool> = (0..src.len())
            .map(|_| !next(&mut st).is_multiple_of(3))
            .collect();
        (Topology::build(n, src, dst), EdgeMask::from_bools(&keep))
    }

    /// A `w` by `h` grid, edges right and down: many shortest paths between
    /// most pairs, so the tie rule is what picks one.
    fn grid(w: u32, h: u32) -> Topology {
        let (mut src, mut dst) = (vec![], vec![]);
        for y in 0..h {
            for x in 0..w {
                let u = y * w + x;
                if x + 1 < w {
                    src.push(u);
                    dst.push(u + 1);
                }
                if y + 1 < h {
                    src.push(u);
                    dst.push(u + w);
                }
            }
        }
        Topology::build((w * h) as usize, src, dst)
    }

    #[test]
    fn two_ended_finds_the_one_ended_path() {
        let mut graphs: Vec<(String, Topology, Option<EdgeMask>)> = vec![];
        for (n, m) in [(8, 10), (50, 60), (200, 500), (200, 3000), (2000, 1500)] {
            for seed in [1u64, 2, 3] {
                let (t, mask) = multigraph(n, m, seed * 1000 + m as u64);
                // An undirected graph: the symmetric view, its own transpose.
                let u = t.undirected();
                let sym = Topology::from_undirected(n, u.offsets.clone(), u.targets.clone());
                graphs.push((format!("n={n} m={m} seed={seed}"), t, Some(mask)));
                graphs.push((format!("sym n={n} m={m} seed={seed}"), sym, None));
            }
        }
        graphs.push(("grid".into(), grid(9, 7), None));
        let mut st = 5;
        let mut queries = 0;
        for (name, t, mask) in &graphs {
            let n = t.n_nodes() as u64;
            for dir in [Direction::Out, Direction::In, Direction::Both] {
                for mk in [None, mask.as_ref()] {
                    for i in 0..150 {
                        let s = (next(&mut st) % n) as u32;
                        // Now and then the source itself.
                        let d = if i % 25 == 0 {
                            s
                        } else {
                            (next(&mut st) % n) as u32
                        };
                        let ((two, _), (one, _)) = both_kernels(t, mk, s, d, dir);
                        assert_eq!(two, one, "{name} {dir:?} masked={} {s}->{d}", mk.is_some());
                        assert_eq!(one, path_filled(t, mk, s, d, dir));
                        queries += 1;
                    }
                }
            }
        }
        assert!(queries > 10_000);
        // Every pair of the grid, where ties are everywhere.
        let t = grid(6, 5);
        for s in 0..30 {
            for d in 0..30 {
                for dir in [Direction::Out, Direction::In, Direction::Both] {
                    let ((two, _), (one, _)) = both_kernels(&t, None, s, d, dir);
                    assert_eq!(two, one, "grid {dir:?} {s}->{d}");
                }
            }
        }
    }

    #[test]
    fn direction_out_builds_no_transpose_for_a_point_query() {
        let (t, mask) = multigraph(500, 2000, 9);
        let mut st = 11;
        for _ in 0..100 {
            let s = (next(&mut st) % 500) as u32;
            let d = (next(&mut st) % 500) as u32;
            // Cold: the one-ended search, and the transpose stays unbuilt.
            let cold = shortest_path_masked(&t, None, s, d, Direction::Out);
            assert!(t.incoming_if_built().is_none());
            assert_eq!(cold, path_filled(&t, None, s, d, Direction::Out));
        }
        // Built for something else, it is used; with a mask only once the
        // in-adjacency's edge ids are built too.
        let _ = t.incoming();
        assert!(reverse_at_hand(&t, None, Direction::Out));
        assert_eq!(
            reverse_at_hand(&t, Some(&mask), Direction::Out),
            t.incoming().edge_ids.is_built()
        );
        let _ = t.incoming().edge_ids.get();
        assert!(reverse_at_hand(&t, Some(&mask), Direction::Out));
    }

    #[test]
    fn two_ended_reaches_fewer_nodes() {
        // A sparse random graph of 20 000 nodes, average degree 6: a search
        // from one end reaches most of it before it finds a far target.
        let (t, _) = multigraph(20_000, 60_000, 17);
        let mut st = 23;
        let (mut two_total, mut one_total, mut found) = (0usize, 0usize, 0);
        for _ in 0..200 {
            let s = (next(&mut st) % 20_000) as u32;
            let d = (next(&mut st) % 20_000) as u32;
            let ((two, a), (one, b)) = both_kernels(&t, None, s, d, Direction::Out);
            assert_eq!(two, one);
            found += usize::from(one.is_some());
            two_total += a;
            one_total += b;
        }
        println!(
            "200 pairs, {found} connected: two-ended reached {two_total} nodes, \
             one-ended {one_total}"
        );
        assert!(found > 100);
        assert!(two_total * 4 < one_total, "{two_total} vs {one_total}");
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
    fn tentative_distances_are_infinite_until_set() {
        let mut dist = TentativeDistances::new(3);
        assert_eq!(dist.len(), 3);
        assert_eq!(dist.get(1), f64::INFINITY);
        for d in [0.0, -0.0, 1.5, f64::MIN_POSITIVE / 2.0, f64::MAX] {
            dist.set(1, d);
            assert_eq!(dist.get(1).to_bits(), d.to_bits());
        }
        dist.clear(1);
        assert_eq!(dist.get(1), f64::INFINITY);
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
