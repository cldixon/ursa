//! Greedy graph colouring and a maximal independent set.
//!
//! A colouring gives each node a number, its colour, such that no edge joins
//! two nodes of one colour. The fewest colours a graph needs is hard to find
//! (NP-hard), so these are the usual heuristics: take the nodes one at a time
//! and give each the smallest colour none of its neighbours has. A node with
//! `d` neighbours never gets a colour above `d`, so at most one colour more
//! than the largest degree is used; how many fewer depends on the order
//! ([`ColoringStrategy`]).
//!
//! An independent set is a set of nodes no two of which are neighbours, and a
//! maximal one can take no further node. Taking the nodes in any order, each
//! unless a neighbour was taken, gives one.
//!
//! **Which edges.** Both read the simple undirected view
//! ([`undirected_view`]): parallel and reciprocal rows are one edge. A
//! self-loop is dropped: with one, no colouring would exist.
//!
//! **Determinism.** Every step depends on the ones before it, so the kernels
//! are serial, over a view built in parallel. Every tie goes to the node with
//! the lower original id ([`Topology::original_id`]), so the result does not
//! depend on the thread count or on how an index numbers the nodes. NetworkX
//! breaks ties the same way for `largest_first` and DSATUR, so on a graph
//! whose nodes were added in this order the colours are its own.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashSet};

use super::rng::shuffled_order;
use super::triangle::undirected_view;
use crate::topology::{EdgeMask, Topology, UndirectedCsr};

/// The order nodes are coloured in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColoringStrategy {
    /// By decreasing degree (Welsh and Powell 1967). `O(n + m)`.
    LargestFirst,
    /// The reverse of the order that removes the nodes one at a time, always
    /// one of least degree among those left (Matula and Beck 1983). Each node
    /// then has at most as many coloured neighbours as the largest core
    /// number, so at most one colour more than that is used.
    /// `O((n + m) log n)`.
    SmallestLast,
    /// Next, the node whose neighbours have the most distinct colours so far
    /// (its saturation), then the one of highest degree (Brélaz 1979). Exact
    /// on a bipartite graph. `O((n + m) log n)`.
    Dsatur,
}

/// The nodes by degree, ascending or descending, ties by original id: a
/// counting sort.
fn by_degree(topo: &Topology, adj: &UndirectedCsr, descending: bool) -> Vec<u32> {
    let n = topo.n_nodes();
    let degree = |v: u32| adj.degree(v);
    let max = (0..n as u32).map(degree).max().unwrap_or(0);
    let place = |v: u32| match descending {
        true => max - degree(v),
        false => degree(v),
    };
    let mut next = vec![0u32; max + 2];
    for v in 0..n as u32 {
        next[place(v) + 1] += 1;
    }
    for d in 0..=max {
        next[d + 1] += next[d];
    }
    let mut order = vec![0u32; n];
    for o in 0..n as u32 {
        let v = topo.node_of_original(o);
        let at = &mut next[place(v)];
        order[*at as usize] = v;
        *at += 1;
    }
    order
}

/// The nodes in the order that always removes one of least degree among those
/// left, ties by original id.
///
/// This is not the order `core_number`'s peeling (`super::kcore`) removes them
/// in, which would keep the bound on the colours but use more of them: it does
/// not lower a degree below the core number being peeled, so within a core it
/// takes the nodes in no useful order, and a dense bipartite graph can get
/// many colours there where this gives it 2.
fn smallest_removed_first(topo: &Topology, adj: &UndirectedCsr) -> Vec<u32> {
    let n = topo.n_nodes();
    let mut degree: Vec<u32> = (0..n as u32).map(|v| adj.degree(v) as u32).collect();
    const REMOVED: u32 = u32::MAX;
    let max = degree.iter().copied().max().unwrap_or(0) as usize;
    // `queue[d]`: the original ids of the nodes that have had degree `d`. A
    // node is in one heap per degree it has had, and only its entry in the
    // last counts, as in [`dsatur`]. There is a queue only for the degrees up
    // to a bound, as the least degree never passes the largest core number,
    // and most degrees most nodes have are far above that: those are not
    // queued. The bound goes up by a quarter when the nodes under it run out,
    // which takes a look at every node.
    let mut queue: Vec<BinaryHeap<Reverse<u32>>> = Vec::new();
    let mut removed = Vec::with_capacity(n);
    let mut least = 0usize;
    while removed.len() < n {
        if least == queue.len() {
            let to = (least + 1 + least / 4).min(max + 1);
            let mut more = vec![Vec::new(); to - least];
            for o in 0..n as u32 {
                let d = degree[topo.node_of_original(o) as usize] as usize;
                if (least..to).contains(&d) {
                    more[d - least].push(Reverse(o));
                }
            }
            queue.extend(more.into_iter().map(BinaryHeap::from));
        }
        let Some(Reverse(o)) = queue[least].pop() else {
            least += 1;
            continue;
        };
        let v = topo.node_of_original(o);
        if degree[v as usize] as usize != least {
            continue;
        }
        degree[v as usize] = REMOVED;
        removed.push(v);
        for &u in adj.neighbors(v) {
            let d = &mut degree[u as usize];
            if *d != REMOVED {
                *d -= 1;
                if let Some(queue) = queue.get_mut(*d as usize) {
                    queue.push(Reverse(topo.original_id(u)));
                    least = least.min(*d as usize);
                }
            }
        }
    }
    removed
}

/// Gives each node of `order` the smallest colour no neighbour coloured
/// before it has.
fn greedy(adj: &UndirectedCsr, n: usize, order: impl Iterator<Item = u32>) -> Vec<u32> {
    const NONE: u32 = u32::MAX;
    let mut color = vec![NONE; n];
    // `taken[c]`: the last node that found colour `c` on a neighbour. It
    // grows to one place past the colours in use, which is always free.
    let mut taken = vec![NONE];
    for v in order {
        for &u in adj.neighbors(v) {
            let c = color[u as usize];
            if c != NONE {
                taken[c as usize] = v;
            }
        }
        let free = taken.iter().position(|&by| by != v).expect("a free colour");
        color[v as usize] = free as u32;
        if free + 1 == taken.len() {
            taken.push(NONE);
        }
    }
    color
}

/// The colours the neighbours of each node have, as they are coloured.
///
/// A node of degree `d` has a bit for each colour up to `d` (rounded up to a
/// whole word), among which one is always free. A neighbour's colour can be
/// higher, a leaf's on the hub of a dense part: those go to one hash set, as
/// they count towards the saturation but are never the smallest free colour.
struct Seen {
    /// Where each node's words begin.
    start: Vec<u64>,
    words: Vec<u64>,
    high: HashSet<(u32, u32)>,
}

impl Seen {
    fn new(adj: &UndirectedCsr, n: usize) -> Seen {
        let mut start = Vec::with_capacity(n + 1);
        let mut at = 0u64;
        start.push(at);
        for v in 0..n as u32 {
            at += adj.degree(v) as u64 / 64 + 1;
            start.push(at);
        }
        Seen {
            start,
            words: vec![0; at as usize],
            high: HashSet::new(),
        }
    }

    /// Notes that a neighbour of `v` has colour `c`; whether it is the first.
    fn insert(&mut self, v: u32, c: u32) -> bool {
        let (lo, hi) = (self.start[v as usize], self.start[v as usize + 1]);
        let word = lo + u64::from(c / 64);
        if word >= hi {
            return self.high.insert((v, c));
        }
        let (word, bit) = (&mut self.words[word as usize], 1u64 << (c % 64));
        let new = *word & bit == 0;
        *word |= bit;
        new
    }

    /// The smallest colour no neighbour of `v` has.
    fn free(&self, v: u32) -> u32 {
        let words = self.start[v as usize] as usize..self.start[v as usize + 1] as usize;
        let (i, word) = self.words[words]
            .iter()
            .enumerate()
            .find(|(_, w)| **w != u64::MAX)
            .expect("fewer neighbours than bits");
        i as u32 * 64 + word.trailing_ones()
    }
}

/// DSATUR over `adj`, the nodes of equal saturation taken in `order`.
fn dsatur(adj: &UndirectedCsr, order: &[u32]) -> Vec<u32> {
    const NONE: u32 = u32::MAX;
    let n = order.len();
    let mut rank = vec![0u32; n];
    for (r, &v) in order.iter().enumerate() {
        rank[v as usize] = r as u32;
    }
    let mut color = vec![NONE; n];
    let mut saturation = vec![0u32; n];
    let mut seen = Seen::new(adj, n);
    // `queue[s]`: the ranks of the nodes that have reached saturation `s`. A
    // node is in one heap per saturation it has had, and only its entry in
    // the last counts; the others are dropped when they come up. So there is
    // at most one entry per node and per edge end.
    let mut queue = vec![BinaryHeap::from_iter((0..n as u32).map(Reverse))];
    let mut top = 0usize;
    // Counted, so as to stop without taking out the entries that do not count.
    let mut left = n;
    while left > 0 {
        let Some(Reverse(r)) = queue[top].pop() else {
            top -= 1;
            continue;
        };
        let v = order[r as usize];
        if color[v as usize] != NONE || saturation[v as usize] as usize != top {
            continue;
        }
        let c = seen.free(v);
        color[v as usize] = c;
        left -= 1;
        for &u in adj.neighbors(v) {
            if color[u as usize] == NONE && seen.insert(u, c) {
                let s = &mut saturation[u as usize];
                *s += 1;
                let s = *s as usize;
                if s == queue.len() {
                    queue.push(BinaryHeap::new());
                }
                queue[s].push(Reverse(rank[u as usize]));
                top = top.max(s);
            }
        }
    }
    color
}

/// A colour per node of `topo` over the edges `mask` keeps (`None`: every
/// row), numbered from 0 without gaps; dense-indexed. No edge joins two nodes
/// of one colour. A node with no edge has colour 0.
pub fn coloring(topo: &Topology, mask: Option<&EdgeMask>, strategy: ColoringStrategy) -> Vec<u32> {
    let n = topo.n_nodes();
    let view = undirected_view(topo, mask);
    let adj = view.get();
    match strategy {
        ColoringStrategy::LargestFirst => greedy(adj, n, by_degree(topo, adj, true).into_iter()),
        ColoringStrategy::SmallestLast => {
            greedy(adj, n, smallest_removed_first(topo, adj).into_iter().rev())
        }
        ColoringStrategy::Dsatur => dsatur(adj, &by_degree(topo, adj, true)),
    }
}

/// Whether each node of `topo`, over the edges `mask` keeps, is in one
/// maximal independent set; dense-indexed. The nodes are taken by increasing
/// degree, or with a `seed` in a random order, and each joins unless a
/// neighbour has. A node with no edge is always in the set.
pub fn independent_set(topo: &Topology, mask: Option<&EdgeMask>, seed: Option<u64>) -> Vec<bool> {
    let n = topo.n_nodes();
    let view = undirected_view(topo, mask);
    let adj = view.get();
    let order = match seed {
        None => by_degree(topo, adj, false),
        Some(seed) => shuffled_order(n, seed)
            .into_iter()
            .map(|o| topo.node_of_original(o))
            .collect(),
    };
    let mut chosen = vec![false; n];
    let mut blocked = vec![false; n];
    for v in order {
        if !blocked[v as usize] {
            chosen[v as usize] = true;
            for &u in adj.neighbors(v) {
                blocked[u as usize] = true;
            }
        }
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::super::rng::splitmix64_at;
    use super::*;
    use crate::algo::core_number;
    use crate::topology::NodeOrder;
    use ColoringStrategy::*;

    /// `m` random rows over `n` nodes, half of them within the first
    /// `dense`; self-loops and repeats included.
    fn random_edges(n: u32, dense: u32, m: usize, seed: u64) -> (Vec<u32>, Vec<u32>) {
        let mut rng = splitmix64_at(seed, 0);
        (0..m)
            .map(|i| {
                let bound = u64::from(if i % 2 == 0 { n } else { dense });
                (rng.below_u64(bound) as u32, rng.below_u64(bound) as u32)
            })
            .unzip()
    }

    fn graphs() -> impl Iterator<Item = Topology> {
        (0..30u64).map(|seed| {
            let n = 1 + (seed as u32 * 17) % 120;
            let (src, dst) = random_edges(n, n.div_ceil(4), (seed as usize * 37) % 900, seed);
            Topology::build(n as usize, src, dst)
        })
    }

    fn check_coloring(topo: &Topology, mask: Option<&EdgeMask>, color: &[u32]) {
        let view = undirected_view(topo, mask);
        assert_eq!(color.len(), topo.n_nodes());
        for v in 0..topo.n_nodes() as u32 {
            let near: HashSet<u32> = view
                .get()
                .neighbors(v)
                .iter()
                .map(|&u| color[u as usize])
                .collect();
            assert!(!near.contains(&color[v as usize]), "node {v}");
            // Greedy: every smaller colour is on a neighbour.
            assert!((0..color[v as usize]).all(|c| near.contains(&c)));
        }
    }

    fn check_set(topo: &Topology, mask: Option<&EdgeMask>, set: &[bool]) {
        let view = undirected_view(topo, mask);
        for v in 0..topo.n_nodes() as u32 {
            let near = view.get().neighbors(v).iter().any(|&u| set[u as usize]);
            assert_eq!(set[v as usize], !near, "node {v}");
        }
    }

    /// DSATUR by its definition, every node looked at in every step.
    fn dsatur_by_definition(topo: &Topology) -> Vec<u32> {
        let adj = topo.undirected();
        let n = topo.n_nodes();
        let mut color = vec![u32::MAX; n];
        for _ in 0..n {
            let near = |v: u32| -> HashSet<u32> {
                let colors = adj.neighbors(v).iter().map(|&u| color[u as usize]);
                colors.filter(|&c| c != u32::MAX).collect()
            };
            let v = (0..n as u32)
                .filter(|&v| color[v as usize] == u32::MAX)
                .max_by_key(|&v| (near(v).len(), adj.degree(v), Reverse(v)))
                .unwrap();
            let taken = near(v);
            color[v as usize] = (0..).find(|c| !taken.contains(c)).unwrap();
        }
        color
    }

    #[test]
    fn colorings_are_proper_and_within_their_bounds() {
        for t in graphs() {
            let core = core_number(&t, None).into_iter().max().unwrap_or(0);
            for strategy in [LargestFirst, SmallestLast, Dsatur] {
                let color = coloring(&t, None, strategy);
                check_coloring(&t, None, &color);
                if strategy == SmallestLast {
                    assert!(color.iter().all(|&c| c <= core));
                }
            }
            assert_eq!(coloring(&t, None, Dsatur), dsatur_by_definition(&t));
        }
    }

    /// smallest_last's order by its definition.
    #[test]
    fn the_smallest_degree_goes_first() {
        for t in graphs() {
            let adj = t.undirected();
            let mut left: Vec<u32> = (0..t.n_nodes() as u32).collect();
            for v in smallest_removed_first(&t, adj) {
                let degree = |v: u32| {
                    adj.neighbors(v)
                        .iter()
                        .filter(|&u| left.contains(u))
                        .count()
                };
                let least = left.iter().copied().min_by_key(|&v| (degree(v), v));
                assert_eq!(least, Some(v));
                left.retain(|&u| u != v);
            }
            assert!(left.is_empty());
        }
    }

    /// Colours past a node's own words: two cliques of 80, and nodes joined
    /// to a pair of members, one from each.
    #[test]
    fn dsatur_counts_colors_above_the_degree() {
        let (mut src, mut dst) = (Vec::new(), Vec::new());
        for base in [0, 80] {
            for i in 0..80 {
                for j in 0..i {
                    src.push(base + i);
                    dst.push(base + j);
                }
            }
        }
        for i in 0..80 {
            src.extend([160 + i, 160 + i]);
            dst.extend([i, 80 + (i * 7) % 80]);
        }
        let t = Topology::build(240, src, dst);
        let color = coloring(&t, None, Dsatur);
        assert_eq!(color, dsatur_by_definition(&t));
        assert_eq!(color.iter().max(), Some(&79));
    }

    #[test]
    fn independent_sets_are_maximal() {
        for t in graphs() {
            for seed in [None, Some(0), Some(1), Some(42)] {
                check_set(&t, None, &independent_set(&t, None, seed));
            }
        }
    }

    /// The numbering of a relabelled index does not show in the result.
    #[test]
    fn a_relabelled_graph_gives_the_same() {
        for seed in 1..12u64 {
            let (src, dst) = random_edges(90, 20, 400, seed);
            let plain = Topology::build(90, src.clone(), dst.clone());
            let t = Topology::build_ordered(90, src, dst, NodeOrder::InDegree);
            assert!(t.original_ids().is_some());
            for strategy in [LargestFirst, SmallestLast, Dsatur] {
                let (want, got) = (
                    coloring(&plain, None, strategy),
                    coloring(&t, None, strategy),
                );
                for v in 0..90u32 {
                    assert_eq!(got[v as usize], want[t.original_id(v) as usize]);
                }
            }
            for set_seed in [None, Some(seed)] {
                let want = independent_set(&plain, None, set_seed);
                let got = independent_set(&t, None, set_seed);
                for v in 0..90u32 {
                    assert_eq!(got[v as usize], want[t.original_id(v) as usize]);
                }
            }
        }
    }

    #[test]
    fn the_mask_drops_rows() {
        // A triangle without its third row is a path.
        let t = Topology::build(3, vec![0, 1, 2], vec![1, 2, 0]);
        let mask = EdgeMask::from_bools(&[true, true, false]);
        for strategy in [LargestFirst, SmallestLast, Dsatur] {
            assert_eq!(coloring(&t, None, strategy).iter().max(), Some(&2));
            let color = coloring(&t, Some(&mask), strategy);
            check_coloring(&t, Some(&mask), &color);
            assert_eq!(color.iter().max(), Some(&1));
        }
        let set = independent_set(&t, Some(&mask), None);
        assert_eq!(set, [true, false, true]);
    }

    #[test]
    fn empty() {
        let none = Topology::build(0, vec![], vec![]);
        let alone = Topology::build(2, vec![0], vec![0]);
        for strategy in [LargestFirst, SmallestLast, Dsatur] {
            assert!(coloring(&none, None, strategy).is_empty());
            assert_eq!(coloring(&alone, None, strategy), [0, 0]);
        }
        assert!(independent_set(&none, None, None).is_empty());
        assert_eq!(independent_set(&alone, None, Some(3)), [true, true]);
    }
}
