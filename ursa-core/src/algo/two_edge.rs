//! The bridges of the simple undirected view, found in parallel: which nodes
//! stay together whichever one edge is taken out.
//!
//! The depth-first search of [`super::biconnected`] finds them too, but it runs
//! on one thread and reads every edge, which on a graph of billions of them is
//! most of the time of a kernel that asks for no more than this. Here two
//! spanning forests say it, and most edges are never read:
//!
//! - `A` is a spanning forest of the graph, `B` one of the graph without the
//!   edges of `A`. Two nodes in one tree of `B` are in one tree of `A` too, so
//!   there are two paths between them that share no edge: no bridge parts them.
//! - An edge between two trees of `B` is an edge of `A`: any other would have
//!   joined the two. So with each tree of `B` drawn together to one node, the
//!   edges left are at most those of `A`, and the bridges of what is left are the
//!   bridges of the graph (Nagamochi and Ibaraki's sparse certificate, 1992, for
//!   two edges).
//!
//! What is left is mostly the nodes of degree 1 and small trees, and the
//! depth-first search over that is short.
//!
//! Each forest is made by a union-find shared between the threads
//! ([`SharedSets`]), as [`super::connected_components_weak`] is, and first with
//! two edges of each node only, which on most graphs joins nearly all of the
//! largest component: after that only the nodes outside it are read whole
//! (Sutton et al., "Optimizing Parallel Graph Connectivity Computation via
//! Subgraph Sampling", 2018). Which edges the forests have depends on the
//! threads; the bridges do not.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use super::biconnected::lowpoint_over;
use super::components::SharedSets;
use crate::blocks::Blocks;
use crate::parallel::*;
use crate::topology::UndirectedCsr;

/// How many edges of each node are joined before the largest tree is looked for.
const SAMPLED: usize = 2;

/// The nodes in groups that no single edge holds together: the two ends of an
/// edge are in one group unless the edge is a bridge.
pub(super) struct TwoEdge {
    group: Vec<u32>,
}

impl TwoEdge {
    /// Over a resolved undirected adjacency (sorted, deduplicated, no
    /// self-loops).
    pub(super) fn of(adj: &UndirectedCsr) -> TwoEdge {
        let ties = {
            let (_, edges) = forest(adj, None);
            lists(adj.offsets.len() - 1, &edges)
        };
        let (sets, _) = forest(adj, Some(&ties));
        let mut group: Vec<u32> = (0..adj.offsets.len() as u32 - 1)
            .into_par_iter()
            .map(|v| sets.root(v))
            .collect();
        drop(sets);

        // The edges between two groups, each once, by the groups' numbers.
        let blocks = Blocks::of_offsets(&ties.offsets);
        let between: Vec<Vec<(u32, u32)>> = blocks.map(|nodes| {
            let mut found = Vec::new();
            for u in nodes.map(|u| u as u32) {
                let a = group[u as usize];
                let others = ties.neighbors(u).iter().filter(|w| **w > u);
                let others = others.map(|&w| group[w as usize]).filter(|&b| a != b);
                found.extend(others.map(|b| (a.min(b), a.max(b))));
            }
            found
        });
        drop(ties);
        let mut between = between.concat();
        if between.is_empty() {
            return TwoEdge { group };
        }
        between.sort_unstable();
        let mut names: Vec<u32> = between.iter().flat_map(|&(a, b)| [a, b]).collect();
        names.sort_unstable();
        names.dedup();
        let number = |a: u32| names.binary_search(&a).expect("one of them") as u32;
        for (a, b) in &mut between {
            (*a, *b) = (number(*a), number(*b));
        }
        let (src, dst): (Vec<u32>, Vec<u32>) = between.iter().copied().unzip();
        let search = lowpoint_over(&UndirectedCsr::from_edges(names.len(), &src, &dst));
        // Joined by two edges, or by one that is on a cycle: one group.
        let sets = SharedSets::new(names.len());
        for same in between.chunk_by(|a, b| a == b) {
            let (a, b) = same[0];
            if same.len() > 1 || !search.is_only_way(a, b) {
                sets.join_by(a, b, |_| {});
            }
        }
        // The new name of each group that has an edge to another.
        let renamed: Vec<u32> = (0..names.len() as u32)
            .map(|i| names[sets.root(i) as usize])
            .collect();
        group.par_iter_mut().for_each(|g| {
            if let Ok(i) = names.binary_search(g) {
                *g = renamed[i];
            }
        });
        TwoEdge { group }
    }

    /// Whether the edge between the neighbours `a` and `b` is the only way from
    /// one to the other: a bridge.
    pub(super) fn is_only_way(&self, a: u32, b: u32) -> bool {
        self.group[a as usize] != self.group[b as usize]
    }
}

/// A spanning forest of `adj` without the edges `except`, which are given as an
/// adjacency too: its trees and, unless there are such, its edges.
fn forest(adj: &UndirectedCsr, except: Option<&UndirectedCsr>) -> (SharedSets, Vec<(u32, u32)>) {
    /// No edge.
    const NONE: u64 = u64::MAX;
    let n = adj.offsets.len() - 1;
    let sets = SharedSets::new(n);
    // Per node put under another one, the edge that did.
    let by: Vec<AtomicU64> = match except {
        None => (0..n)
            .into_par_iter()
            .map(|_| AtomicU64::new(NONE))
            .collect(),
        Some(_) => Vec::new(),
    };
    let join_first = |u: u32, most: usize| {
        let mut out = except.map_or(&[][..], |e| e.neighbors(u)).iter().peekable();
        let kept = adj.neighbors(u).iter().filter(|w| {
            while out.next_if(|x| x < w).is_some() {}
            out.peek() != Some(w)
        });
        let mut top = u;
        for &w in kept.take(most) {
            top = sets.join_by(top, w, |root| {
                if let Some(by) = by.get(root as usize) {
                    by.store(u64::from(u) << 32 | u64::from(w), Relaxed);
                }
            });
        }
    };
    (0..n as u32)
        .into_par_iter()
        .for_each(|u| join_first(u, SAMPLED));

    // The tree that most of some nodes are in.
    let mut seen: HashMap<u32, usize> = HashMap::new();
    for u in (0..n).step_by((n / 1024).max(1)) {
        *seen.entry(sets.root(u as u32)).or_default() += 1;
    }
    let largest = seen.into_iter().max_by_key(|s| (s.1, s.0)).map(|s| s.0);
    // An edge with an end outside it is read from there.
    Blocks::of_offsets(&adj.offsets).for_each(|nodes| {
        for u in nodes.map(|u| u as u32) {
            if adj.degree(u) > SAMPLED && Some(sets.root(u)) != largest.map(|l| sets.root(l)) {
                join_first(u, usize::MAX);
            }
        }
    });
    let edges: Vec<u64> = by.into_par_iter().map(AtomicU64::into_inner).collect();
    let edges = edges.into_iter().filter(|e| *e != NONE);
    (sets, edges.map(|e| ((e >> 32) as u32, e as u32)).collect())
}

/// The adjacency of `n` nodes with `edges`, no two of them the same.
fn lists(n: usize, edges: &[(u32, u32)]) -> UndirectedCsr {
    let next: Vec<AtomicU64> = (0..=n).map(|_| AtomicU64::new(0)).collect();
    edges.par_iter().for_each(|&(u, w)| {
        next[u as usize].fetch_add(1, Relaxed);
        next[w as usize].fetch_add(1, Relaxed);
    });
    let mut offsets = Vec::with_capacity(n + 1);
    let mut before = 0;
    for next in &next {
        offsets.push(before);
        before += next.swap(before, Relaxed);
    }
    let targets: Vec<AtomicU32> = (0..before).map(|_| AtomicU32::new(0)).collect();
    edges.par_iter().for_each(|&(u, w)| {
        for (u, w) in [(u, w), (w, u)] {
            let at = next[u as usize].fetch_add(1, Relaxed);
            targets[at as usize].store(w, Relaxed);
        }
    });
    drop(next);
    let mut targets: Vec<u32> = targets.into_iter().map(AtomicU32::into_inner).collect();
    let mut parts = Vec::new();
    let mut left = &mut targets[..];
    let blocks = Blocks::of_offsets(&offsets);
    for nodes in blocks.ranges() {
        let part;
        (part, left) = left.split_at_mut((offsets[nodes.end] - offsets[nodes.start]) as usize);
        parts.push((nodes, part));
    }
    crate::blocks::for_each_task(parts, |(nodes, part)| {
        let first = offsets[nodes.start];
        for u in nodes {
            part[(offsets[u] - first) as usize..(offsets[u + 1] - first) as usize].sort_unstable();
        }
    });
    UndirectedCsr { offsets, targets }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::algo::triangle::undirected_view;
    use crate::topology::Topology;

    /// The bridges are those of the depth-first search.
    fn assert_bridges(t: &Topology) -> usize {
        let view = undirected_view(t, None);
        let adj = view.get();
        let (groups, search) = (TwoEdge::of(adj), lowpoint_over(adj));
        let mut bridges = 0;
        for u in 0..t.n_nodes() as u32 {
            for &w in adj.neighbors(u) {
                let want = search.is_only_way(u, w);
                assert_eq!(groups.is_only_way(u, w), want, "{u} - {w}");
                bridges += usize::from(want);
            }
        }
        bridges / 2
    }

    #[test]
    fn the_bridges_are_those_of_the_search() {
        for (t, _) in crate::topology::tests::undirected_cases() {
            assert_bridges(&t);
        }
        // Random graphs, from forests to mostly one piece.
        let mut state = 7u64;
        let mut bridges = 0;
        for i in 0..300u32 {
            let (n, m) = (2 + i * 5, (i * 5) as usize * (1 + i as usize % 7) / 3);
            let mut end = |_| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1);
                (state >> 33) as u32 % n
            };
            let src: Vec<u32> = (0..m).map(&mut end).collect();
            let dst = (0..m).map(end).collect();
            bridges += assert_bridges(&Topology::build(n as usize, src, dst));
        }
        assert!(bridges > 1000, "{bridges} bridges");
        // Cycles joined by paths, and two joined at a node.
        let (mut src, mut dst) = (Vec::new(), Vec::new());
        for c in 0..50u32 {
            for i in 0..7 {
                src.push(c * 10 + i);
                dst.push(c * 10 + (i + 1) % 7);
            }
            src.extend([c * 10, c * 10 + 7, c * 10 + 8]);
            dst.extend([c * 10 + 7, c * 10 + 8, c * 10 + 13]);
        }
        assert_eq!(assert_bridges(&Topology::build(600, src, dst)), 150);
    }

    #[test]
    fn no_edges() {
        for n in [0, 3] {
            assert_eq!(assert_bridges(&Topology::build(n, vec![], vec![])), 0);
        }
    }
}
