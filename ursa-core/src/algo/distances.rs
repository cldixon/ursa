//! Distances from one source to every node it reaches, with the shortest
//! path each was reached by (URSA-128): NetworkX's
//! `single_source_dijkstra(G, source, cutoff=, weight=)` (unweighted:
//! `single_source_shortest_path_length`), igraph's `distances(source)`.
//! The source may be several nodes read as one (URSA-180): NetworkX's
//! `multi_source_dijkstra`.
//!
//! Where [`super::bfs_distances`] and [`super::dijkstra_distances`] give one
//! distance per node of the graph, this gives one entry per node reached,
//! the source first, and for each the number of edges on the path chosen and
//! the node before it. Its search stops at a cut-off, so a query about the
//! neighbourhood of a node costs that neighbourhood.
//!
//! **Which path.** A node usually has several shortest paths; the one chosen
//! is the same on any thread count (a large weighted search finishes in
//! parallel, see the `delta_stepping` module, and its paths are read off the
//! final distances) and under a locality relabel (#172): among the paths of
//! least distance, one of the fewest edges, and among those, the one whose
//! last step comes from the node first in the graph's node order (its original
//! id, see [`Topology::original_id`]). The path to the predecessor is chosen by the
//! same rule, so the predecessors form a tree rooted at the source (from
//! several sources, one tree at each). Without
//! weights the distance is the number of edges and the rule is the
//! predecessor first in node order. Distances are summed in `f64`, so two
//! paths are of equal distance when their sums are equal there.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use super::bfs::TotalF64;
use super::delta_stepping::{self, Handover, Limit};
use crate::parallel::*;
use crate::topology::{Direction, EdgeMask, Topology};

/// The nodes a search from one source (or a set read as one) reached, as parallel vectors: entry
/// `i` is node `node[i]`, at `distance[i]` from the source over the path
/// of `hops[i]` edges whose last step is from `predecessor[i]`.
///
/// The source is the first entry (distance 0, no edges, no predecessor);
/// several sources are the first entries, each so.
/// The entries are ordered by distance, then by the number of edges, then
/// by node order (original id), so a node comes after its predecessor.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Distances {
    /// The dense node reached.
    pub node: Vec<u32>,
    /// Its distance from the source: the least total weight of a path to
    /// it, or without weights its number of edges.
    pub distance: Vec<f64>,
    /// The number of edges on the path chosen (see the module docs).
    pub hops: Vec<u32>,
    /// The dense node before it on that path; `None` for the source.
    pub predecessor: Vec<Option<u32>>,
}

impl Distances {
    /// How many nodes were reached, the source included.
    pub fn len(&self) -> usize {
        self.node.len()
    }

    /// Whether nothing was reached: the source is not a node.
    pub fn is_empty(&self) -> bool {
        self.node.is_empty()
    }

    fn push(&mut self, node: u32, distance: f64, hops: u32, predecessor: Option<u32>) {
        self.node.push(node);
        self.distance.push(distance);
        self.hops.push(hops);
        self.predecessor.push(predecessor);
    }
}

/// The distance from `source` to every node it reaches along `dir`, at most
/// `max_distance` (inclusive; `None`: no limit), with the path each was
/// reached by (see [`Distances`] and the module docs for which path).
///
/// `weights` is one non-negative weight per edge row (`weights.len() ==
/// topo.n_edges()`; the caller validates them), read per CSR slot as
/// [`Topology::for_each_weighted_neighbor`] reads it, or `None` for the
/// number of edges: a breadth-first search. An out-of-range `source`
/// reaches nothing, not even itself.
pub fn distances(
    topo: &Topology,
    weights: Option<&[f64]>,
    source: u32,
    max_distance: Option<f64>,
    dir: Direction,
) -> Distances {
    distances_masked(topo, None, weights, source, max_distance, dir)
}

/// [`distances`] over the subgraph view `mask` (`None`: the whole graph):
/// only kept edges are followed.
pub fn distances_masked(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    weights: Option<&[f64]>,
    source: u32,
    max_distance: Option<f64>,
    dir: Direction,
) -> Distances {
    distances_from_set_masked(topo, mask, weights, &[source], max_distance, dir)
}

/// [`distances_masked`] from several nodes read as one source (URSA-180):
/// each node's distance from the source nearest it, by one search, as
/// NetworkX's `multi_source_dijkstra`.
///
/// Every source is an entry at distance 0 with no predecessor, the sources
/// first, in node order; the predecessors form one tree per source, so
/// following them from a node ends at a source nearest it. Repeated and
/// out-of-range sources are dropped.
pub fn distances_from_set_masked(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    weights: Option<&[f64]>,
    sources: &[u32],
    max_distance: Option<f64>,
    dir: Direction,
) -> Distances {
    let mut sources: Vec<u32> = sources
        .iter()
        .copied()
        .filter(|&s| (s as usize) < topo.n_nodes())
        .collect();
    sources.sort_unstable_by_key(|&s| topo.original_id(s));
    sources.dedup();
    if sources.is_empty() {
        return Distances::default();
    }
    match weights {
        None => breadth_first(topo, mask, sources, max_distance, dir),
        Some(w) => {
            assert_eq!(
                w.len(),
                topo.n_edges(),
                "weights length must equal the edge count"
            );
            let handover = Handover::of(
                topo,
                delta_stepping::TREE_MIN_GRAPH,
                delta_stepping::TREE_MIN_QUEUE,
            );
            dijkstra(topo, mask, w, &sources, max_distance, dir, handover)
        }
    }
}

/// The unweighted search, a level at a time. Each level is sorted into node
/// order before it is expanded, so the first node of a level to reach a node
/// of the next is the one first in node order: its predecessor by the rule.
fn breadth_first(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    sources: Vec<u32>,
    max_distance: Option<f64>,
    dir: Direction,
) -> Distances {
    // parent[v] is v's predecessor plus one, 0 while v is unreached, so the
    // array comes zeroed from the allocator and the search writes only the
    // pages it reaches. A source is its own.
    let mut parent = vec![0u32; topo.n_nodes()];
    let mut out = Distances::default();
    for &s in &sources {
        parent[s as usize] = s + 1;
        out.push(s, 0.0, 0, None);
    }
    let mut frontier = sources;
    let mut level = 0u32;
    while !frontier.is_empty() && max_distance.is_none_or(|m| f64::from(level + 1) <= m) {
        let mut next = Vec::new();
        for &u in &frontier {
            topo.for_each_neighbor(u, dir, mask, |v| {
                if parent[v as usize] == 0 {
                    parent[v as usize] = u + 1;
                    next.push(v);
                }
            });
        }
        level += 1;
        next.sort_unstable_by_key(|&v| topo.original_id(v));
        for &v in &next {
            out.push(v, f64::from(level), level, Some(parent[v as usize] - 1));
        }
        frontier = next;
    }
    out
}

/// The weighted search: Dijkstra on the key (distance, edges), so a node is
/// settled with its least distance and, among the paths of that distance,
/// the fewest edges. A weight is at least zero and an edge adds one to the
/// count, so every step strictly increases the key and the search is exact
/// with zero weights too. Ties in the heap go by original id, so the nodes
/// are settled in [`Distances`]'s order.
///
/// Every node that can be a node's predecessor by the rule (a node whose key
/// plus the step is the node's key) has a smaller key, so it is settled, and
/// offers the step, before the node is: the node keeps the one first in node
/// order among them.
///
/// From `handover` on it goes on as delta-stepping, on every thread, to the
/// same rows (URSA-105).
pub(super) fn dijkstra(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    weights: &[f64],
    sources: &[u32],
    max_distance: Option<f64>,
    dir: Direction,
    handover: Handover,
) -> Distances {
    let n = topo.n_nodes();
    // Zero is the clean state of every array (see `breadth_first`): parent[v]
    // is v's predecessor plus one, 0 while no edge has reached v, and dist[v]
    // and hops[v] are read only once parent[v] is set. A source is its own
    // predecessor, at (0, 0), which no step improves on or equals.
    let mut dist = vec![0.0f64; n];
    let mut hops = vec![0u32; n];
    let mut parent = vec![0u32; n];
    let mut settled = vec![false; n];
    let mut out = Distances::default();
    let mut left = handover.edges;

    let mut heap = BinaryHeap::new();
    for &s in sources {
        parent[s as usize] = s + 1;
        heap.push(Reverse((TotalF64(0.0), 0u32, topo.original_id(s))));
    }
    while let Some(Reverse((TotalF64(du), hu, o))) = heap.pop() {
        let u = topo.node_of_original(o);
        if settled[u as usize] {
            continue; // stale heap entry
        }
        if handover.due(&mut left, heap.len()) {
            // Without a width the search stays as it is.
            if let Some(plan) = delta_stepping::plan(topo, mask, weights, dir) {
                let queued = heap.into_iter().map(|Reverse((d, _, o))| (d.0, o));
                let queued = queued
                    .chain([(du, o)])
                    .map(|(d, o)| (d, topo.node_of_original(o)))
                    .collect();
                delta_stepping::unreached_to_infinity(&mut dist, &parent);
                drop((hops, parent, settled));
                delta_stepping::finish(
                    topo,
                    mask,
                    weights,
                    dir,
                    Limit::Distance(max_distance.unwrap_or(f64::INFINITY)),
                    plan.delta,
                    &mut dist,
                    queued,
                );
                return from_distances(topo, mask, weights, sources, dir, dist);
            }
        }
        left = left.saturating_sub(delta_stepping::edges_of(topo, dir, u));
        settled[u as usize] = true;
        let before = Some(parent[u as usize] - 1).filter(|&p| p != u);
        out.push(u, du, hu, before);
        topo.for_each_weighted_neighbor(u, weights, dir, mask, |v, w| {
            if settled[v as usize] {
                return;
            }
            let (nd, nh) = (du + w, hu + 1);
            if max_distance.is_some_and(|m| nd > m) {
                return;
            }
            let reached = parent[v as usize] != 0;
            let known = if reached {
                (dist[v as usize], hops[v as usize])
            } else {
                (f64::INFINITY, u32::MAX)
            };
            if nd < known.0 || (nd == known.0 && nh < known.1) {
                dist[v as usize] = nd;
                hops[v as usize] = nh;
                parent[v as usize] = u + 1;
                heap.push(Reverse((TotalF64(nd), nh, topo.original_id(v))));
            } else if reached
                && (nd, nh) == known
                && topo.original_id(u) < topo.original_id(parent[v as usize] - 1)
            {
                // An equal path through a node first in node order: the key
                // is the same, so the heap entry stands.
                parent[v as usize] = u + 1;
            }
        });
    }
    out
}

/// The rows of a finished parallel search: the paths by the rule, read off
/// the distances (see [`delta_stepping::tight_tree`]), in the order Dijkstra
/// settles the nodes.
fn from_distances(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    weights: &[f64],
    sources: &[u32],
    dir: Direction,
    mut dist: Vec<f64>,
) -> Distances {
    let (nodes, level, before) =
        delta_stepping::tight_tree(topo, mask, weights, dir, &mut dist, sources);
    // (distance, edges, original id) as one integer: no distance is negative,
    // so their bits order as they do.
    let mut keys: Vec<u128> = nodes
        .par_iter()
        .map(|&v| {
            let hops = level[v as usize] - 1;
            u128::from(dist[v as usize].to_bits()) << 64
                | u128::from(hops) << 32
                | u128::from(topo.original_id(v))
        })
        .collect();
    drop(nodes);
    keys.par_sort_unstable();
    let node: Vec<u32> = keys
        .par_iter()
        .map(|&k| topo.node_of_original(k as u32))
        .collect();
    let predecessor = node
        .par_iter()
        .map(|&v| match before[v as usize] {
            u32::MAX => None,
            o => Some(topo.node_of_original(o)),
        })
        .collect();
    Distances {
        distance: keys
            .par_iter()
            .map(|&k| f64::from_bits((k >> 64) as u64))
            .collect(),
        hops: keys.par_iter().map(|&k| (k >> 32) as u32).collect(),
        node,
        predecessor,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NodeOrder;

    type Row = (u32, f64, u32, Option<u32>);

    fn rows(d: &Distances) -> Vec<Row> {
        (0..d.len())
            .map(|i| (d.node[i], d.distance[i], d.hops[i], d.predecessor[i]))
            .collect()
    }

    // path 0 -> 1 -> 2 -> 3, plus a branch 1 -> 4, and 5 on no edge.
    fn path() -> Topology {
        Topology::build(6, vec![0, 1, 2, 1], vec![1, 2, 3, 4])
    }

    #[test]
    fn unweighted_is_the_number_of_edges() {
        let t = path();
        // nx.single_source_shortest_path_length(G, 0) on the path:
        // {0: 0, 1: 1, 2: 2, 4: 2, 3: 3}; 5 is unreached.
        assert_eq!(
            rows(&distances(&t, None, 0, None, Direction::Out)),
            vec![
                (0, 0.0, 0, None),
                (1, 1.0, 1, Some(0)),
                (2, 2.0, 2, Some(1)),
                (4, 2.0, 2, Some(1)),
                (3, 3.0, 3, Some(2)),
            ]
        );
        // Against the edges: 3 reaches 2, 1, 0.
        assert_eq!(
            rows(&distances(&t, None, 3, None, Direction::In)),
            vec![
                (3, 0.0, 0, None),
                (2, 1.0, 1, Some(3)),
                (1, 2.0, 2, Some(2)),
                (0, 3.0, 3, Some(1)),
            ]
        );
        // A node on no edge reaches only itself; one out of range, nothing.
        assert_eq!(
            rows(&distances(&t, None, 5, None, Direction::Both)),
            vec![(5, 0.0, 0, None)]
        );
        assert!(distances(&t, None, 6, None, Direction::Out).is_empty());
    }

    #[test]
    fn the_cut_off_is_inclusive() {
        let t = path();
        let reached = |m: f64| distances(&t, None, 0, Some(m), Direction::Out).node;
        assert_eq!(reached(0.0), vec![0]);
        assert_eq!(reached(1.0), vec![0, 1]);
        assert_eq!(reached(2.5), vec![0, 1, 2, 4]);
        let w = [1.0, 0.5, 0.5, 2.0];
        let weighted = |m: f64| distances(&t, Some(&w), 0, Some(m), Direction::Out).node;
        // 0:0, 1:1, 2:1.5, 3:2, 4:3.
        assert_eq!(weighted(1.5), vec![0, 1, 2]);
        assert_eq!(weighted(2.0), vec![0, 1, 2, 3]);
        assert_eq!(weighted(3.0), vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn weighted_takes_the_cheaper_longer_route() {
        // rows: 0=(0->1) 1, 1=(1->3) 1, 2=(0->3) 5.
        let t = Topology::build(4, vec![0, 1, 0], vec![1, 3, 3]);
        assert_eq!(
            rows(&distances(
                &t,
                Some(&[1.0, 1.0, 5.0]),
                0,
                None,
                Direction::Out
            )),
            vec![
                (0, 0.0, 0, None),
                (1, 1.0, 1, Some(0)),
                (3, 2.0, 2, Some(1))
            ]
        );
        // The unweighted search takes the direct edge.
        assert_eq!(
            rows(&distances(&t, None, 0, None, Direction::Out)),
            vec![
                (0, 0.0, 0, None),
                (1, 1.0, 1, Some(0)),
                (3, 1.0, 1, Some(0))
            ]
        );
    }

    #[test]
    fn ties_take_fewest_edges_then_node_order() {
        // 0 -> 3 costs 2 three ways: 0->1->3 (1+1), 0->2->3 (1+1), and
        // 0->4->5->3 (1+0+1, three edges). Fewest edges: through 1 or 2;
        // first in node order: 1, whatever order the edges are stored in.
        let (src, dst) = (vec![0, 0, 0, 4, 5, 2, 1], vec![4, 2, 1, 5, 3, 3, 3]);
        let w = [1.0, 1.0, 1.0, 0.0, 1.0, 1.0, 1.0];
        let t = Topology::build(6, src.clone(), dst.clone());
        let d = distances(&t, Some(&w), 0, None, Direction::Out);
        let at = |v: u32| d.node.iter().position(|&x| x == v).unwrap();
        assert_eq!(d.distance[at(3)], 2.0);
        assert_eq!(d.hops[at(3)], 2);
        assert_eq!(d.predecessor[at(3)], Some(1));
        // 5 is at 1 over two edges: 0->4->5.
        assert_eq!((d.distance[at(5)], d.hops[at(5)]), (1.0, 2));
        // Unweighted, 3 is two edges from 0 through 1 or 2: 1.
        let u = distances(&t, None, 0, None, Direction::Out);
        let at = |v: u32| u.node.iter().position(|&x| x == v).unwrap();
        assert_eq!(u.predecessor[at(3)], Some(1));
    }

    #[test]
    fn zero_weight_cycles_settle() {
        // 0 -> 1 -> 2 -> 1, all of weight 0: every node at 0.
        let t = Topology::build(3, vec![0, 1, 2], vec![1, 2, 1]);
        assert_eq!(
            rows(&distances(&t, Some(&[0.0; 3]), 0, None, Direction::Out)),
            vec![
                (0, 0.0, 0, None),
                (1, 0.0, 1, Some(0)),
                (2, 0.0, 2, Some(1))
            ]
        );
    }

    #[test]
    fn several_sources_are_one() {
        let t = path();
        // From 3 and 0 (one repeated, one unknown): 0 and 3 at 0, whichever
        // reaches the other; the rest from the nearest.
        let from = |w: Option<&[f64]>, sources: &[u32], m: Option<f64>| {
            rows(&distances_from_set_masked(
                &t,
                None,
                w,
                sources,
                m,
                Direction::Out,
            ))
        };
        let want = vec![
            (0, 0.0, 0, None),
            (3, 0.0, 0, None),
            (1, 1.0, 1, Some(0)),
            (2, 2.0, 2, Some(1)),
            (4, 2.0, 2, Some(1)),
        ];
        let ones = [1.0; 4];
        for w in [None, Some(ones.as_slice())] {
            assert_eq!(from(w, &[3, 0, 3, 99], None), want);
            assert_eq!(from(w, &[3, 0], Some(1.0)), want[..3]);
            assert!(from(w, &[99], None).is_empty());
            assert!(from(w, &[], None).is_empty());
        }
        // Edges of weight 0 between sources leave each its own source.
        assert_eq!(
            from(Some(&[0.0; 4]), &[1, 0], None)[..2],
            [(0, 0.0, 0, None), (1, 0.0, 0, None)]
        );
    }

    /// A node as near one source as another takes the path of fewest edges,
    /// then the predecessor first in node order, whichever source that is
    /// from, and whether or not the search is handed over.
    #[test]
    fn a_node_between_two_sources() {
        // Sources 0 and 1. 2: at 1 from either, one edge. 3: at 1 from 0 over
        // 4, and from 1 by one edge. 5: at 1 from 1 over 6, and from 0 over
        // 4, both two edges. An edge of weight 0 joins the sources, each way.
        let rows_of = [
            (1, 2, 1.0),
            (0, 2, 1.0),
            (0, 4, 0.5),
            (4, 3, 0.5),
            (1, 3, 1.0),
            (1, 6, 0.5),
            (6, 5, 0.5),
            (4, 5, 0.5),
            (0, 1, 0.0),
            (1, 0, 0.0),
        ];
        let (src, dst) = rows_of.iter().map(|r| (r.0, r.1)).unzip();
        let w: Vec<f64> = rows_of.iter().map(|r| r.2).collect();
        let t = Topology::build(7, src, dst);
        for handover in [Handover::NEVER, Handover::after(0), Handover::after(3)] {
            let d = dijkstra(&t, None, &w, &[0, 1], None, Direction::Out, handover);
            assert_eq!(
                rows(&d),
                vec![
                    (0, 0.0, 0, None),
                    (1, 0.0, 0, None),
                    (4, 0.5, 1, Some(0)),
                    (6, 0.5, 1, Some(1)),
                    (2, 1.0, 1, Some(0)),
                    (3, 1.0, 1, Some(1)),
                    (5, 1.0, 2, Some(4)),
                ]
            );
        }
    }

    #[test]
    fn masked_follow_only_kept_edges() {
        // path(): rows 0:0->1, 1:1->2, 2:2->3, 3:1->4. Dropping row 1 cuts 1->2.
        let t = path();
        let m = EdgeMask::from_bools(&[true, false, true, true]);
        for w in [None, Some([1.0; 4].as_slice())] {
            assert_eq!(
                distances_masked(&t, Some(&m), w, 0, None, Direction::Out).node,
                vec![0, 1, 4]
            );
        }
    }

    /// A locality relabel (#172) picks the same paths, read through the
    /// original ids, in the same order.
    #[test]
    fn a_relabel_changes_nothing() {
        // A ring with chords, every pair of nodes joined by several equal
        // paths, and in-degrees that differ, so the relabel moves nodes.
        let n = 40u32;
        let mut src = Vec::new();
        let mut dst = Vec::new();
        for i in 0..n {
            for step in [1, 3, 7] {
                src.push(i);
                dst.push((i + step) % n);
            }
            src.push(i);
            dst.push((i * i) % 11);
        }
        let w: Vec<f64> = (0..src.len()).map(|e| f64::from(e as u32 % 3)).collect();
        let plain = Topology::build(n as usize, src.clone(), dst.clone());
        let relabelled = Topology::build_ordered(n as usize, src, dst, NodeOrder::InDegree);
        assert!(
            relabelled.original_ids().is_some(),
            "the graph is relabelled"
        );
        let original = |t: &Topology, d: Distances| -> Vec<Row> {
            rows(&d)
                .into_iter()
                .map(|(v, x, h, p)| (t.original_id(v), x, h, p.map(|p| t.original_id(p))))
                .collect()
        };
        for dir in [Direction::Out, Direction::In, Direction::Both] {
            for weights in [None, Some(w.as_slice())] {
                let s = relabelled.node_of_original(5);
                assert_eq!(
                    original(&plain, distances(&plain, weights, 5, None, dir)),
                    original(&relabelled, distances(&relabelled, weights, s, None, dir)),
                    "{dir:?} {}",
                    weights.is_some()
                );
            }
        }
    }
}
