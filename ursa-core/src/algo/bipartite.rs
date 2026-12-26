//! Two-mode (bipartite) graphs: the projection onto one side, the two sides
//! themselves, and a maximum matching between them (NetworkX's
//! `bipartite.weighted_projected_graph` and its kin, `bipartite.color` and
//! `bipartite.hopcroft_karp_matching`).
//!
//! **The projection** joins two nodes that share a neighbour. It needs no
//! labels for the sides: where every edge runs from one side to the other,
//! only the sources share out-neighbours and only the destinations share
//! in-neighbours, so the direction chooses the side. The pairs come from
//! [`super::pairs_sharing_a_neighbor`]'s kernel, each from one of its ends.
//!
//! **The sides** are a two-colouring of the undirected view: the first node of
//! each component in node order is on side 0, and every other node on the side
//! its distance from there gives, even or odd. That leaves one colouring, so
//! the result does not depend on the order of the search. An edge between two
//! nodes of one side closes an odd cycle through both of its ends, and then
//! there is no colouring; a self-loop is such an edge.
//!
//! **The matching** is Hopcroft and Karp's: from the free nodes of side 0, a
//! breadth-first search gives each node its distance along alternating paths,
//! and depth-first searches down those distances find disjoint shortest
//! augmenting paths; at most about `2 sqrt(n)` rounds of the two are needed.
//!
//! Node order is that of the original ids ([`Topology::original_id`]), so no
//! result depends on a locality relabel. The projection is parallel over the
//! nodes; the other two are serial, the sides in time proportional to the
//! nodes and edges.

use super::similarity::{pairs_of_each, NeighborLists, Tally};
use crate::topology::{Direction, EdgeMask, Topology};

/// What an edge of a projection weighs. `N(a)` is the set of nodes of the
/// other side `a` is joined to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ProjectionMetric {
    /// `|N(a) ∩ N(b)|`.
    Count,
    /// `|N(a) ∩ N(b)| / |N(a) ∪ N(b)|`.
    Jaccard,
    /// `|N(a) ∩ N(b)| / min(|N(a)|, |N(b)|)`.
    Overlap,
    /// Newman's collaboration weight: the sum over the shared `z` of
    /// `1 / (d(z) - 1)`, `d(z)` being how many nodes are joined to `z`.
    Newman,
}

impl ProjectionMetric {
    /// The metrics' names, as [`Self::name`] gives them.
    pub const NAMES: &'static [&'static str] = &["count", "jaccard", "overlap", "newman"];

    pub fn name(self) -> &'static str {
        match self {
            ProjectionMetric::Count => "count",
            ProjectionMetric::Jaccard => "jaccard",
            ProjectionMetric::Overlap => "overlap",
            ProjectionMetric::Newman => "newman",
        }
    }

    /// The metric called `name`.
    pub fn parse(name: &str) -> Option<ProjectionMetric> {
        Some(match name {
            "count" => ProjectionMetric::Count,
            "jaccard" => ProjectionMetric::Jaccard,
            "overlap" => ProjectionMetric::Overlap,
            "newman" => ProjectionMetric::Newman,
            _ => return None,
        })
    }
}

/// The edges of a projection, one entry of each column per edge.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Projection {
    pub src: Vec<u32>,
    pub dst: Vec<u32>,
    pub weight: Vec<f64>,
    /// How many neighbours the two ends share.
    pub shared: Vec<u32>,
}

/// Every pair of nodes that shares at least `min_shared` neighbours (and at
/// least one) in `direction`, over the edges `mask` keeps: each pair once,
/// `src` before `dst` in node order, ordered by `src`, then `dst`.
///
/// Parallel edges count once and self-loops not at all. A neighbour joined to
/// `d` nodes makes `d (d - 1) / 2` pairs. `degree_cutoff` is
/// [`super::pairs_sharing_a_neighbor`]'s: a pair that shares only neighbours joined
/// to more nodes than that is left out, and the others keep their full count
/// and weight.
pub fn bipartite_projection(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    metric: ProjectionMetric,
    min_shared: u32,
    degree_cutoff: Option<u32>,
    direction: Direction,
) -> Projection {
    let lists = NeighborLists::build(topo, mask, None, direction);
    let rows = match metric {
        // The one whose weight is not made of counts.
        ProjectionMetric::Newman => {
            projected::<[f64; 2]>(&lists, metric, min_shared, degree_cutoff)
        }
        _ => projected::<u32>(&lists, metric, min_shared, degree_cutoff),
    };
    Projection {
        src: rows.iter().map(|r| topo.node_of_original(r.0)).collect(),
        dst: rows.iter().map(|r| topo.node_of_original(r.1)).collect(),
        weight: rows.iter().map(|r| r.2).collect(),
        shared: rows.iter().map(|r| r.3).collect(),
    }
}

/// [`bipartite_projection`]'s rows `(src, dst, weight, shared)`, by original
/// ids, what two nodes share added up as a `C`.
fn projected<C: Tally>(
    lists: &NeighborLists,
    metric: ProjectionMetric,
    min_shared: u32,
    degree_cutoff: Option<u32>,
) -> Vec<(u32, u32, f64, u32)> {
    let size = |u: u32| lists.neighbors(u).len() as f64;
    pairs_of_each::<C, _, _>(
        lists,
        None,
        degree_cutoff,
        true,
        |z, _, _| match metric {
            // Two nodes share `z`, so it has at least two holders.
            ProjectionMetric::Newman => 1.0 / (lists.holders(z).len() as f64 - 1.0),
            _ => 0.0,
        },
        |a, pairs, out| {
            let mine = size(a);
            pairs.for_each(|p| {
                if p.shared < min_shared {
                    return;
                }
                let shared = f64::from(p.shared);
                let weight = match metric {
                    ProjectionMetric::Count => shared,
                    ProjectionMetric::Jaccard => shared / (mine + size(p.other) - shared),
                    ProjectionMetric::Overlap => shared / mine.min(size(p.other)),
                    ProjectionMetric::Newman => p.weight,
                };
                out.push((a, p.other, weight, p.shared));
            });
        },
    )
}

/// The graph has a cycle of an odd number of edges, so its nodes do not split
/// into two sides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotBipartite {
    /// A node on an odd cycle: the first in node order of those with an edge
    /// to a node on their own side.
    pub node: u32,
}

/// The nodes in node order (that of their original ids).
fn in_node_order(topo: &Topology) -> impl Iterator<Item = u32> + '_ {
    (0..topo.n_nodes() as u32).map(|o| topo.node_of_original(o))
}

/// The side, 0 or 1, of every node, reading the edges `mask` keeps as
/// undirected: every edge joins the two sides. The first node of each
/// component in node order is on side 0, so a node without edges is too. An
/// error if the graph has a cycle of odd length, a self-loop included.
pub fn bipartite_sets(topo: &Topology, mask: Option<&EdgeMask>) -> Result<Vec<u8>, NotBipartite> {
    const UNSEEN: u8 = u8::MAX;
    let mut side = vec![UNSEEN; topo.n_nodes()];
    let mut queue = Vec::new();
    let mut odd: Option<u32> = None;
    for start in in_node_order(topo) {
        if side[start as usize] != UNSEEN {
            continue;
        }
        // This component, breadth first: a node is on the side its distance
        // gives even where there is no colouring, so which node the error
        // names does not depend on the order of the slots.
        side[start as usize] = 0;
        queue.clear();
        queue.push(start);
        let mut at = 0;
        while at < queue.len() {
            let u = queue[at];
            at += 1;
            let mine = side[u as usize];
            topo.for_each_neighbor(u, Direction::Both, mask, |v| {
                if side[v as usize] == UNSEEN {
                    side[v as usize] = 1 - mine;
                    queue.push(v);
                } else if side[v as usize] == mine
                    && odd.is_none_or(|o| topo.original_id(u) < topo.original_id(o))
                {
                    // `v` has this edge too, and is compared in its turn.
                    odd = Some(u);
                }
            });
        }
        if let Some(node) = odd {
            return Err(NotBipartite { node });
        }
    }
    Ok(side)
}

/// The edges of a matching, as parallel vectors: each edge as stored, with
/// its row, in the order of the rows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Matching {
    pub src: Vec<u32>,
    pub dst: Vec<u32>,
    pub edge: Vec<u32>,
}

/// Not matched, or not reached.
const NONE: u32 = u32::MAX;

/// A matching of the most edges in a bipartite graph, reading the edges
/// `mask` keeps as undirected: no two of its edges share an end. Of the rows
/// that join a matched pair, either way, the first stands for it. An error if
/// the graph is not bipartite, as [`bipartite_sets`].
pub fn max_matching(topo: &Topology, mask: Option<&EdgeMask>) -> Result<Matching, NotBipartite> {
    let side = bipartite_sets(topo, mask)?;
    Ok(max_matching_between(topo, mask, &side))
}

/// [`max_matching`] of a graph whose sides are known: `side` is 0 or 1 for
/// each node, and every edge `mask` keeps joins a node of side 0 and one of
/// side 1.
pub fn max_matching_between(topo: &Topology, mask: Option<&EdgeMask>, side: &[u8]) -> Matching {
    let n = topo.n_nodes();
    // From here on nodes are their original ids, as the lists have them.
    let lists = NeighborLists::build(topo, mask, None, Direction::Both);
    let left: Vec<u32> = (0..n as u32)
        .filter(|&o| side[topo.node_of_original(o) as usize] == 0 && !lists.neighbors(o).is_empty())
        .collect();
    let mut mate = vec![NONE; n];
    // A start: each node takes the first free neighbour it has.
    for &u in &left {
        if let Some(&v) = lists
            .neighbors(u)
            .iter()
            .find(|&&v| mate[v as usize] == NONE)
        {
            mate[u as usize] = v;
            mate[v as usize] = u;
        }
    }
    let mut level = vec![NONE; n];
    let mut next = vec![0usize; n];
    let mut queue = Vec::new();
    let mut path = Vec::new();
    loop {
        // Side 0 by its distance from the free nodes along alternating
        // paths, up to the first distance with a free neighbour.
        queue.clear();
        for &u in &left {
            next[u as usize] = 0;
            level[u as usize] = NONE;
            if mate[u as usize] == NONE {
                level[u as usize] = 0;
                queue.push(u);
            }
        }
        let mut last = NONE;
        let mut at = 0;
        while at < queue.len() {
            let u = queue[at];
            at += 1;
            let depth = level[u as usize];
            if depth >= last {
                break;
            }
            for &v in lists.neighbors(u) {
                let w = mate[v as usize];
                if w == NONE {
                    // Later nodes of this level add nothing deeper.
                    last = depth;
                } else if level[w as usize] == NONE {
                    level[w as usize] = depth + 1;
                    queue.push(w);
                }
            }
        }
        if last == NONE {
            break;
        }
        // Disjoint augmenting paths down the levels. `next` is how far each
        // node has been through its neighbours, so each edge is tried once.
        for &start in &left {
            if mate[start as usize] != NONE {
                continue;
            }
            path.clear();
            path.push(start);
            while let Some(&u) = path.last() {
                let Some(&v) = lists.neighbors(u).get(next[u as usize]) else {
                    path.pop();
                    continue;
                };
                next[u as usize] += 1;
                let w = mate[v as usize];
                if w == NONE {
                    // Each node of the path takes the neighbour it last
                    // tried, which the one after it gives up.
                    for &x in path.iter().rev() {
                        let y = lists.neighbors(x)[next[x as usize] - 1];
                        mate[x as usize] = y;
                        mate[y as usize] = x;
                    }
                    break;
                }
                // Shortest paths only: none deeper than `last`.
                if level[w as usize] <= last && level[w as usize] == level[u as usize] + 1 {
                    path.push(w);
                }
            }
        }
    }
    // Each pair by the first row that joins it.
    let mut found: Vec<(u32, u32, u32)> = Vec::new();
    for &o in &left {
        if mate[o as usize] == NONE {
            continue;
        }
        let u = topo.node_of_original(o);
        let other = topo.node_of_original(mate[o as usize]);
        let mut first = (NONE, u, other);
        let mut meet = |v: u32, e: u32, src: u32, dst: u32| {
            if v == other && e < first.0 && mask.is_none_or(|m| m.keep(e)) {
                first = (e, src, dst);
            }
        };
        topo.out().for_each_neighbor_row(u, |v, e| meet(v, e, u, v));
        topo.incoming()
            .for_each_neighbor_row(u, |v, e| meet(v, e, v, u));
        found.push(first);
    }
    found.sort_unstable();
    Matching {
        src: found.iter().map(|r| r.1).collect(),
        dst: found.iter().map(|r| r.2).collect(),
        edge: found.iter().map(|r| r.0).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::topology::NodeOrder;
    use std::collections::BTreeSet;

    fn random(mut x: u64) -> impl FnMut(u32) -> u32 {
        move |k| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x % u64::from(k)) as u32
        }
    }

    /// Random rows between the even and the odd nodes of `n`, either way
    /// round and some repeated, and a mask over them.
    fn two_mode(n: u32, m: u32, seed: u64) -> (Vec<u32>, Vec<u32>, EdgeMask) {
        let mut next = random(0x9E37_79B9_7F4A_7C15 ^ (seed * 7919));
        let (mut src, mut dst, mut keep) = (vec![], vec![], vec![]);
        for _ in 0..m {
            let (a, b) = (2 * next(n / 2), 2 * next(n / 2) + 1);
            let (a, b) = if next(2) == 0 { (a, b) } else { (b, a) };
            src.push(a);
            dst.push(b);
            keep.push(next(4) != 0);
        }
        (src, dst, EdgeMask::from_bools(&keep))
    }

    /// Kuhn's algorithm: the size of a maximum matching.
    fn kuhn(n: usize, edges: &[(u32, u32)]) -> usize {
        fn free(u: u32, adj: &[Vec<u32>], seen: &mut [bool], mate: &mut [Option<u32>]) -> bool {
            for &v in &adj[u as usize] {
                if !std::mem::replace(&mut seen[v as usize], true)
                    && mate[v as usize].is_none_or(|w| free(w, adj, seen, mate))
                {
                    mate[v as usize] = Some(u);
                    return true;
                }
            }
            false
        }
        let mut adj = vec![Vec::new(); n];
        for &(a, b) in edges {
            let (even, odd) = if a % 2 == 0 { (a, b) } else { (b, a) };
            adj[even as usize].push(odd);
        }
        let mut mate = vec![None; n];
        (0..n as u32)
            .filter(|&u| free(u, &adj, &mut vec![false; n], &mut mate))
            .count()
    }

    #[test]
    fn matching_is_valid_and_maximum() {
        for seed in 0..60u64 {
            let n = 40 + 2 * (seed as u32 % 9);
            let m = n / 2 + (seed as u32 * 5) % (2 * n);
            let (src, dst, mask) = two_mode(n, m, seed);
            let plain = Topology::build(n as usize, src.clone(), dst.clone());
            let relabelled =
                Topology::build_ordered(n as usize, src.clone(), dst.clone(), NodeOrder::InDegree);
            for mask in [None, Some(&mask)] {
                let kept: Vec<(u32, u32)> = (0..src.len())
                    .filter(|&e| mask.is_none_or(|m| m.keep(e as u32)))
                    .map(|e| (src[e], dst[e]))
                    .collect();
                let found = max_matching(&plain, mask).unwrap();
                assert_eq!(found.edge.len(), kuhn(n as usize, &kept), "seed {seed}");
                let mut ends = BTreeSet::new();
                for i in 0..found.edge.len() {
                    let e = found.edge[i] as usize;
                    assert_eq!((found.src[i], found.dst[i]), (src[e], dst[e]));
                    assert!(mask.is_none_or(|m| m.keep(e as u32)));
                    assert!(ends.insert(src[e]) && ends.insert(dst[e]), "seed {seed}");
                }
                // Rows ascend, and a relabel changes nothing.
                assert!(found.edge.windows(2).all(|w| w[0] < w[1]));
                assert_eq!(max_matching(&relabelled, mask).unwrap().edge, found.edge);
            }
        }
    }

    /// The greedy start leaves the last node of side 0 free, and only one
    /// augmenting path, through every node, matches it.
    #[test]
    fn matching_follows_a_long_path() {
        let k = 20_000u32;
        let right = |j: u32| k + 1 + j;
        let (mut src, mut dst) = (vec![], vec![]);
        for i in 0..k {
            src.extend([i, i]);
            dst.extend([right(i), right(i + 1)]);
        }
        src.push(k);
        dst.push(right(0));
        let t = Topology::build(2 * k as usize + 2, src, dst);
        let found = max_matching(&t, None).unwrap();
        assert_eq!(found.edge.len(), k as usize + 1);
        assert_eq!(found.dst[0], right(1));
    }

    #[test]
    fn sides_split_every_edge_and_start_at_0() {
        let (src, dst, mask) = two_mode(60, 50, 3);
        let t = Topology::build(61, src.clone(), dst.clone());
        for mask in [None, Some(&mask)] {
            let side = bipartite_sets(&t, mask).unwrap();
            for e in 0..src.len() {
                if mask.is_none_or(|m| m.keep(e as u32)) {
                    assert_ne!(side[src[e] as usize], side[dst[e] as usize]);
                }
            }
            let component = crate::algo::connected_components_weak(&t, mask);
            let mut seen = BTreeSet::new();
            for v in 0..61 {
                if seen.insert(component[v]) {
                    assert_eq!(side[v], 0, "{v}");
                }
            }
        }
    }

    /// Whether a simple cycle of odd length passes through `v`.
    fn on_odd_cycle(v: u32, adj: &[BTreeSet<u32>]) -> bool {
        fn walk(u: u32, v: u32, len: usize, adj: &[BTreeSet<u32>], on: &mut [bool]) -> bool {
            on[u as usize] = true;
            let found = adj[u as usize].iter().any(|&w| match w == v {
                true => len.is_multiple_of(2),
                false => !on[w as usize] && walk(w, v, len + 1, adj, on),
            });
            on[u as usize] = false;
            found
        }
        walk(v, v, 0, adj, &mut vec![false; adj.len()])
    }

    #[test]
    fn an_odd_cycle_is_an_error_that_names_a_node_on_one() {
        let (mut refused, mut split) = (0, 0);
        for seed in 1..400u64 {
            let mut next = random(seed * 0x1234_5677);
            let n = 9u32;
            let (mut src, mut dst) = (vec![], vec![]);
            for _ in 0..4 + next(7) {
                src.push(next(n));
                dst.push(next(n));
            }
            let mut adj = vec![BTreeSet::new(); n as usize];
            for (&a, &b) in src.iter().zip(&dst) {
                adj[a as usize].insert(b);
                adj[b as usize].insert(a);
            }
            let odd = (0..n).any(|v| on_odd_cycle(v, &adj));
            let plain = Topology::build(n as usize, src.clone(), dst.clone());
            let relabelled = Topology::build_ordered(n as usize, src, dst, NodeOrder::InDegree);
            match bipartite_sets(&plain, None) {
                Ok(side) => {
                    split += 1;
                    assert!(!odd, "seed {seed}");
                    let other = bipartite_sets(&relabelled, None).unwrap();
                    for v in 0..n {
                        let r = relabelled.node_of_original(v);
                        assert_eq!(side[v as usize], other[r as usize]);
                    }
                }
                Err(e) => {
                    refused += 1;
                    assert!(on_odd_cycle(e.node, &adj), "seed {seed}");
                    assert_eq!(max_matching(&plain, None), Err(e));
                    let other = bipartite_sets(&relabelled, None).unwrap_err();
                    assert_eq!(relabelled.original_id(other.node), e.node);
                }
            }
        }
        assert!(refused > 50 && split > 50, "{refused} {split}");
    }

    #[test]
    fn projection_matches_the_definitions() {
        let n = 50u32;
        let mut next = random(77);
        // Lower half to upper half, so a direction is a side.
        let (mut src, mut dst, mut keep) = (vec![], vec![], vec![]);
        for _ in 0..160 {
            src.push(next(n / 2));
            dst.push(n / 2 + next(n / 2));
            keep.push(next(4) != 0);
        }
        let mask = EdgeMask::from_bools(&keep);
        let plain = Topology::build(n as usize, src.clone(), dst.clone());
        let relabelled =
            Topology::build_ordered(n as usize, src.clone(), dst.clone(), NodeOrder::InDegree);
        for direction in [Direction::Out, Direction::In] {
            for mask in [None, Some(&mask)] {
                let mut nb = vec![BTreeSet::new(); n as usize];
                for e in 0..src.len() {
                    if mask.is_none_or(|m| m.keep(e as u32)) {
                        nb[src[e] as usize].insert(dst[e]);
                        nb[dst[e] as usize].insert(src[e]);
                    }
                }
                let one_side = match direction {
                    Direction::Out => 0..n / 2,
                    _ => n / 2..n,
                };
                for metric in ProjectionMetric::NAMES {
                    let metric = ProjectionMetric::parse(metric).unwrap();
                    for (least, cutoff) in [(1, None), (2, None), (1, Some(6))] {
                        let mut want = Vec::new();
                        for a in one_side.clone() {
                            for b in a + 1..one_side.end {
                                let (na, nb_) = (&nb[a as usize], &nb[b as usize]);
                                let both: Vec<u32> = na.intersection(nb_).copied().collect();
                                let d = |z: &u32| nb[*z as usize].len();
                                if both.len() < least
                                    || !both.iter().any(|z| cutoff.is_none_or(|c| d(z) <= c))
                                {
                                    continue;
                                }
                                let k = both.len() as f64;
                                let weight = match metric {
                                    ProjectionMetric::Count => k,
                                    ProjectionMetric::Jaccard => k / na.union(nb_).count() as f64,
                                    ProjectionMetric::Overlap => k / na.len().min(nb_.len()) as f64,
                                    ProjectionMetric::Newman => {
                                        both.iter().map(|z| 1.0 / (d(z) as f64 - 1.0)).sum()
                                    }
                                };
                                want.push((a, b, weight, both.len() as u32));
                            }
                        }
                        for t in [&plain, &relabelled] {
                            let p = bipartite_projection(
                                t,
                                mask,
                                metric,
                                least as u32,
                                cutoff.map(|c| c as u32),
                                direction,
                            );
                            let got: Vec<_> = (0..p.src.len())
                                .map(|i| {
                                    let id = |v: u32| t.original_id(v);
                                    (id(p.src[i]), id(p.dst[i]), p.weight[i], p.shared[i])
                                })
                                .collect();
                            assert_eq!(got, want, "{metric:?} {direction:?} {least} {cutoff:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn empty_and_edgeless_graphs() {
        for n in [0usize, 3] {
            let t = Topology::build(n, vec![], vec![]);
            assert_eq!(bipartite_sets(&t, None), Ok(vec![0; n]));
            assert_eq!(max_matching(&t, None), Ok(Matching::default()));
            let metric = ProjectionMetric::Count;
            let p = bipartite_projection(&t, None, metric, 1, None, Direction::Out);
            assert_eq!(p, Projection::default());
        }
    }
}
