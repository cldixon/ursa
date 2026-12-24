//! Articulation points, bridges and biconnected components: one lowpoint
//! depth-first search over the simple undirected view.
//!
//! This is Hopcroft and Tarjan's search (1973), the one NetworkX's
//! `articulation_points` and `bridges` and igraph's `articulation_points` and
//! `bridges` run. Each node gets its discovery time `disc` and its *lowpoint*
//! `low`: the earliest discovery time reachable from its DFS subtree by tree
//! edges down and at most one back edge up. For a tree edge `p -> c`:
//!
//! - `low[c] >= disc[p]`: nothing below `c` reaches above `p`, so removing
//!   `p` cuts `c`'s subtree off from the rest. A non-root `p` with such a
//!   child is an articulation point; a root is one when it has two or more
//!   children.
//! - `low[c] > disc[p]`: nothing below `c` reaches `p` itself either, so the
//!   edge `p - c` is the only way across: a bridge of the simple view.
//!
//! The *blocks* (biconnected components) fall out of the same test: the tree
//! edge into a `c` with `low[c] >= disc[p]` is the first of a block, any other
//! tree edge `p -> c` is in the block of the edge into `p`, and a back edge is
//! in the block of the tree edge into its lower end. So one number per node,
//! the block of the edge to its parent, labels every edge
//! ([`biconnected_components_from`]), with no stack of edges.
//!
//! The search is iterative, an explicit stack of `(node, next slot)` frames:
//! a long path is as deep as it is long, and a recursive search would
//! overflow the native stack on any graph of real size. It runs serially from
//! each unvisited node in node order, in `O(n + m)` over the undirected view
//! ([`undirected_view`]). Which DFS tree it builds depends on that order, but
//! what it reports does not: the articulation points, the bridges and the
//! pieces a removal leaves are properties of the graph, so the results are
//! the same on any thread count and under any relabelling of the nodes.
//!
//! **Which graph.** The view reads every edge row both ways, drops self-loops
//! (a self-loop never connects anything) and collapses rows that join the
//! same pair. That is all an articulation point depends on. A bridge also
//! depends on how many edges join its pair, as a pair joined twice is not cut
//! by losing one ([`bridges_from`] counts them). One search serves the three
//! functions ([`Lowpoint`]), and the evaluator keeps it for whichever is asked
//! next.

use super::edge_betweenness::kept_ends;
use super::triangle::undirected_view;
use crate::topology::{EdgeMask, Topology, UndirectedCsr};

/// No node: an unvisited node's discovery time, a root's parent.
const NONE: u32 = u32::MAX;

/// What the lowpoint search leaves behind: enough for [`articulation_points_from`],
/// [`bridges_from`] and [`biconnected_components_from`], with the search's own per-node arrays dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lowpoint {
    /// Each node's parent in the DFS forest; [`u32::MAX`] for a root.
    parent: Vec<u32>,
    /// Whether the tree edge from each node up to its parent is a bridge of
    /// the simple view (`low > disc[parent]`). False for a root.
    cut_edge: Vec<bool>,
    /// How many pieces each node's component falls into without it.
    pieces: Vec<u32>,
    /// How many nodes of each node's component, besides itself, are left
    /// outside the largest of those pieces.
    stranded: Vec<u32>,
    /// The block of the tree edge from each node up to its parent, named by
    /// the node its first tree edge enters; [`u32::MAX`] for a root.
    block: Vec<u32>,
}

impl Lowpoint {
    /// Whether the edge between the neighbours `a` and `b` is a bridge of the
    /// simple view: the only way from one to the other, however many rows
    /// join them.
    pub(super) fn is_only_way(&self, a: u32, b: u32) -> bool {
        let below = |c: u32, p: u32| self.cut_edge[c as usize] && self.parent[c as usize] == p;
        below(a, b) || below(b, a)
    }
}

/// Per-node articulation points, as [`articulation_points`] returns them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArticulationPoints {
    /// Whether removing the node leaves its connected component in more
    /// than one piece: NetworkX's `articulation_points`.
    pub is_cut: Vec<bool>,
    /// How many pieces the node's component falls into when it is removed:
    /// 0 for a node with no edge, 1 for a node whose removal disconnects
    /// nothing, more for an articulation point. It is also the number of
    /// biconnected components (blocks, a bridge counting as one) the node is
    /// in.
    pub pieces: Vec<u32>,
    /// How many other nodes of its component lose touch with the largest
    /// piece left when the node is removed: the component's size, less the
    /// node itself, less that largest piece. 0 unless the node is an
    /// articulation point.
    pub stranded: Vec<u32>,
}

/// The bridges of a graph, as parallel vectors in edge order: one entry per
/// bridge (an unordered pair), named by the first of the edge rows joining
/// the pair.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bridges {
    /// The dense node the edge row leaves.
    pub src: Vec<u32>,
    /// The dense node the edge row enters.
    pub dst: Vec<u32>,
    /// The edge row: the smallest edge id among the rows that join the pair
    /// ([`crate::topology::Adjacency::edge_ids`]). Ascending.
    pub edge: Vec<u32>,
}

impl Bridges {
    /// How many bridges.
    pub fn len(&self) -> usize {
        self.edge.len()
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.edge.is_empty()
    }
}

/// The edges of a graph with the biconnected component of each, as parallel
/// vectors in edge order: every edge row, a self-loop's too.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BiconnectedComponents {
    /// The dense node the edge row leaves.
    pub src: Vec<u32>,
    /// The dense node the edge row enters.
    pub dst: Vec<u32>,
    /// The edge row ([`crate::topology::Adjacency::edge_ids`]). Ascending.
    pub edge: Vec<u32>,
    /// The row's block, `None` for a self-loop. The blocks are numbered from
    /// 0 in the order of their first rows.
    pub component: Vec<Option<u32>>,
}

/// The lowpoint search over the edges `mask` keeps (`None`: every row), read
/// as undirected (see the module docs).
pub fn lowpoint(topo: &Topology, mask: Option<&EdgeMask>) -> Lowpoint {
    lowpoint_over(undirected_view(topo, mask).get())
}

/// The lowpoint search over a resolved undirected adjacency (sorted,
/// deduplicated, no self-loops).
pub fn lowpoint_over(adj: &UndirectedCsr) -> Lowpoint {
    search(adj, None).0
}

/// How much weight each node strands (URSA-163): the total of `weight` over
/// the nodes [`ArticulationPoints::stranded`] counts, those of its component
/// left outside the largest piece when it is removed. Of pieces of equal
/// size, the heaviest is the largest, so the weight stranded is the least
/// those sizes allow. 0 for a node that is not an articulation point. Over
/// the edges `mask` keeps, read as undirected; `weight` has one entry per
/// node.
///
/// The sums are taken in the search's order, so they can differ in the last
/// bits from a sum in another order.
pub fn stranded_weight(topo: &Topology, mask: Option<&EdgeMask>, weight: &[f64]) -> Vec<f64> {
    assert_eq!(weight.len(), topo.n_nodes(), "one weight per node");
    search(undirected_view(topo, mask).get(), Some(weight))
        .1
        .expect("weighed")
}

/// The lowpoint search, and with `weight` each node's stranded weight.
fn search(adj: &UndirectedCsr, weight: Option<&[f64]>) -> (Lowpoint, Option<Vec<f64>>) {
    let n = adj.offsets.len().saturating_sub(1);
    let weighed = weight.is_some();
    let w = |v: usize| weight.map_or(0.0, |w| w[v]);
    // The weights beside the sizes: each subtree's, the separated
    // subtrees', and the largest separated subtree's.
    let wn = if weighed { n } else { 0 };
    let mut size_w = vec![0.0f64; wn];
    let mut cut_off_w = vec![0.0f64; wn];
    let mut largest_w = vec![0.0f64; wn];
    // `disc` doubles as the visited mark.
    let mut disc = vec![NONE; n];
    let mut low = vec![0u32; n];
    let mut parent = vec![NONE; n];
    let mut cut_edge = vec![false; n];
    // The size of each node's DFS subtree.
    let mut size = vec![0u32; n];
    // Over the children each node separates (`low[c] >= disc[v]`): how many,
    // their subtrees' total size, and the largest. The first two become
    // `pieces` and `stranded` in place once the node's component is done.
    let mut separated = vec![0u32; n];
    let mut cut_off = vec![0u32; n];
    let mut largest = vec![0u32; n];
    // The nodes in discovery order: a component's are a contiguous run.
    let mut order: Vec<u32> = Vec::with_capacity(n);
    let mut block = vec![NONE; n];
    // The DFS stack: a node and the next slot of its neighbour list to read.
    let mut stack: Vec<(u32, usize)> = Vec::new();
    let mut time = 0u32;

    for root in 0..n as u32 {
        if disc[root as usize] != NONE {
            continue;
        }
        let first = order.len();
        // Stamp `v` discovered and push its frame.
        macro_rules! discover {
            ($v:expr) => {{
                let v: u32 = $v;
                disc[v as usize] = time;
                low[v as usize] = time;
                size[v as usize] = 1;
                if weighed {
                    size_w[v as usize] = w(v as usize);
                }
                time += 1;
                order.push(v);
                stack.push((v, adj.offsets[v as usize] as usize));
            }};
        }
        discover!(root);
        while let Some(top) = stack.last_mut() {
            let (v, slot) = (top.0, top.1);
            if slot < adj.offsets[v as usize + 1] as usize {
                top.1 += 1;
                let w = adj.targets[slot];
                if disc[w as usize] == NONE {
                    parent[w as usize] = v;
                    discover!(w);
                } else if w != parent[v as usize] {
                    // A back edge (or the far end of one already seen from
                    // below, which lowers nothing). The view is simple, so
                    // the one entry for the parent is the tree edge itself.
                    low[v as usize] = low[v as usize].min(disc[w as usize]);
                }
                continue;
            }
            // Every neighbour of `v` is read: fold it into its parent.
            stack.pop();
            let p = parent[v as usize];
            if p == NONE {
                continue;
            }
            let (v, p) = (v as usize, p as usize);
            low[p] = low[p].min(low[v]);
            size[p] += size[v];
            if weighed {
                size_w[p] += size_w[v];
            }
            if low[v] >= disc[p] {
                separated[p] += 1;
                cut_off[p] += size[v];
                if weighed {
                    cut_off_w[p] += size_w[v];
                    // The largest piece: the most nodes, then the most
                    // weight.
                    if (size[v], size_w[v]) > (largest[p], largest_w[p]) {
                        largest_w[p] = size_w[v];
                    }
                }
                largest[p] = largest[p].max(size[v]);
            }
            cut_edge[v] = low[v] > disc[p];
        }
        // The component is done: its size is the root's subtree.
        let component = size[root as usize];
        let component_w = if weighed { size_w[root as usize] } else { 0.0 };
        for &v in &order[first..] {
            let v = v as usize;
            let is_root = parent[v] == NONE;
            if !is_root {
                // Discovery order: the parent's block is known.
                let p = parent[v] as usize;
                block[v] = match low[v] >= disc[p] {
                    true => v as u32,
                    false => block[p],
                };
            }
            // A non-root keeps one more piece, the one holding its parent:
            // everything of the component not in a separated subtree.
            let rest = if is_root {
                0
            } else {
                component - 1 - cut_off[v]
            };
            if weighed {
                let rest_w = if is_root {
                    0.0
                } else {
                    component_w - w(v) - cut_off_w[v]
                };
                // What the largest piece leaves out of the component, less v.
                let kept_w = match (largest[v], largest_w[v]) > (rest, rest_w) {
                    true => largest_w[v],
                    false => rest_w,
                };
                let pieces = separated[v] + u32::from(!is_root);
                // Not an articulation point: nothing is stranded.
                cut_off_w[v] = match pieces > 1 {
                    true => cut_off_w[v] + rest_w - kept_w,
                    false => 0.0,
                };
            }
            separated[v] += u32::from(!is_root);
            let biggest = largest[v].max(rest);
            // `cut_off` becomes `stranded`: what the largest piece leaves out.
            cut_off[v] = component - 1 - biggest;
        }
    }
    let lowpoint = Lowpoint {
        parent,
        cut_edge,
        pieces: separated,
        stranded: cut_off,
        block,
    };
    (lowpoint, weighed.then_some(cut_off_w))
}

/// The articulation points of `topo` over the edges `mask` keeps, read as
/// undirected: one entry per node (see [`ArticulationPoints`]).
pub fn articulation_points(topo: &Topology, mask: Option<&EdgeMask>) -> ArticulationPoints {
    articulation_points_from(&lowpoint(topo, mask))
}

/// The articulation points read off a finished search.
pub fn articulation_points_from(search: &Lowpoint) -> ArticulationPoints {
    ArticulationPoints {
        is_cut: search.pieces.iter().map(|&p| p > 1).collect(),
        pieces: search.pieces.clone(),
        stranded: search.stranded.clone(),
    }
}

/// The bridges of `topo` over the edges `mask` keeps, read as undirected
/// (see [`Bridges`] and [`bridges_from`]).
pub fn bridges(topo: &Topology, mask: Option<&EdgeMask>) -> Bridges {
    bridges_from(topo, mask, &lowpoint(topo, mask))
}

/// The bridges read off a finished search over the same `topo` and `mask`.
///
/// A tree edge the search marks is a bridge of the simple view. It is a
/// bridge of the graph only if one edge joins the pair. The rows `u -> v`
/// and `v -> u` are the one road read both ways, so the pair's edges are as
/// many as its rows in the direction that has more: two rows `u -> v` are
/// two edges, and losing one leaves the other. This is NetworkX's
/// `bridges` over `nx.MultiDiGraph(rows).to_undirected()`, and on a graph
/// with no repeated row, over `nx.Graph(G)`. Each bridge is named by the
/// first row (the smallest edge id) joining its pair, in that row's
/// direction; the bridges come in edge order.
///
/// One pass over the out-adjacency counts the rows of the marked pairs, so
/// the cost is `O(m)` whatever the degrees.
pub fn bridges_from(topo: &Topology, mask: Option<&EdgeMask>, search: &Lowpoint) -> Bridges {
    let n = topo.n_nodes();
    let Lowpoint {
        parent, cut_edge, ..
    } = search;
    // Per child of a marked tree edge: the rows parent -> child and child ->
    // parent (saturating: past 2 only "more than one" matters), and the
    // first row.
    let mut down = vec![0u8; n];
    let mut up = vec![0u8; n];
    let mut first = vec![NONE; n];
    // Whether that first row runs parent -> child.
    let mut first_down = vec![false; n];
    // Serial: one read of each row, the same on any thread count. A parallel
    // form would share the nodes in blocks and take each pair's minimum row.
    let out = topo.out();
    for a in 0..n as u32 {
        out.for_each_neighbor_row(a, |b, e| {
            if a == b || !mask.is_none_or(|m| m.keep(e)) {
                return;
            }
            let (child, is_down) = if cut_edge[b as usize] && parent[b as usize] == a {
                (b as usize, true)
            } else if cut_edge[a as usize] && parent[a as usize] == b {
                (a as usize, false)
            } else {
                return;
            };
            let count = if is_down { &mut down } else { &mut up };
            count[child] = count[child].saturating_add(1);
            if e < first[child] {
                first[child] = e;
                first_down[child] = is_down;
            }
        });
    }
    let mut found: Vec<(u32, u32, u32)> = Vec::new();
    for v in 0..n {
        if !cut_edge[v] || down[v].max(up[v]) > 1 {
            continue;
        }
        let (e, p) = (first[v], parent[v]);
        found.push(match first_down[v] {
            true => (e, p, v as u32),
            false => (e, v as u32, p),
        });
    }
    found.sort_unstable();
    let mut bridges = Bridges::default();
    for (e, s, d) in found {
        bridges.edge.push(e);
        bridges.src.push(s);
        bridges.dst.push(d);
    }
    bridges
}

/// The biconnected components of `topo` over the edges `mask` keeps, read as
/// undirected (see [`biconnected_components_from`]).
pub fn biconnected_components(topo: &Topology, mask: Option<&EdgeMask>) -> BiconnectedComponents {
    biconnected_components_from(topo, mask, &lowpoint(topo, mask))
}

/// The biconnected components read off a finished search over the same `topo`
/// and `mask`: the block of every kept edge row.
///
/// Two edges are in one block when a cycle that repeats no node runs through
/// both; an edge on no cycle, a bridge of the simple view, is a block of its
/// own. All the rows that join one pair, whichever way they run, are in one
/// block. A self-loop joins no two nodes and is in none. The numbers follow
/// the rows, so they depend on neither the search nor the numbering of the
/// nodes.
pub fn biconnected_components_from(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    search: &Lowpoint,
) -> BiconnectedComponents {
    let Lowpoint { parent, block, .. } = search;
    // The number of each block, by the node that names it.
    let mut number = vec![NONE; topo.n_nodes()];
    let mut next = 0;
    let mut out = BiconnectedComponents::default();
    for (e, (u, v)) in kept_ends(topo, mask).into_iter().enumerate() {
        if u == NONE {
            continue;
        }
        out.src.push(u);
        out.dst.push(v);
        out.edge.push(e as u32);
        if u == v {
            out.component.push(None);
            continue;
        }
        // One end is below the other in the search's tree, and the edge is in
        // the lower end's block. The upper end is in that block too, or is
        // its top: the parent of the node that names it.
        let (bu, bv) = (block[u as usize], block[v as usize]);
        let b = match bv != NONE && (bu == bv || parent[bv as usize] == u) {
            true => bv,
            false => bu,
        };
        let number = &mut number[b as usize];
        if *number == NONE {
            *number = next;
            next += 1;
        }
        out.component.push(Some(*number));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// Component labels of the simple undirected view of `rows` over `n`
    /// nodes, leaving out node `skip` and the rows `cut` says to.
    fn components(
        n: usize,
        rows: &[(u32, u32)],
        skip: Option<u32>,
        cut: impl Fn(usize) -> bool,
    ) -> Vec<Option<usize>> {
        let mut nb = vec![Vec::new(); n];
        for (i, &(a, b)) in rows.iter().enumerate() {
            if a != b && !cut(i) && skip != Some(a) && skip != Some(b) {
                nb[a as usize].push(b);
                nb[b as usize].push(a);
            }
        }
        let mut label = vec![None; n];
        let mut next = 0;
        for s in 0..n {
            if label[s].is_some() || skip == Some(s as u32) {
                continue;
            }
            label[s] = Some(next);
            let mut todo = vec![s];
            while let Some(u) = todo.pop() {
                for &w in &nb[u] {
                    if label[w as usize].is_none() {
                        label[w as usize] = Some(next);
                        todo.push(w as usize);
                    }
                }
            }
            next += 1;
        }
        label
    }

    /// Articulation points by the definition: remove each node and count
    /// the pieces its component falls into.
    fn brute_points(n: usize, rows: &[(u32, u32)]) -> ArticulationPoints {
        let whole = components(n, rows, None, |_| false);
        let mut out = ArticulationPoints {
            is_cut: vec![false; n],
            pieces: vec![0; n],
            stranded: vec![0; n],
        };
        for v in 0..n {
            let without = components(n, rows, Some(v as u32), |_| false);
            let mut sizes: BTreeMap<usize, u32> = BTreeMap::new();
            for u in 0..n {
                if u != v && whole[u] == whole[v] {
                    *sizes.entry(without[u].unwrap()).or_default() += 1;
                }
            }
            let total: u32 = sizes.values().sum();
            let largest = sizes.values().copied().max().unwrap_or(0);
            out.pieces[v] = sizes.len() as u32;
            out.is_cut[v] = sizes.len() > 1;
            out.stranded[v] = total - largest;
        }
        out
    }

    /// Bridges by the definition: an unordered pair is a bridge if one edge
    /// joins it (its rows in the direction with more) and removing its rows
    /// splits its component. Named by its first row.
    fn brute_bridges(n: usize, rows: &[(u32, u32)]) -> Bridges {
        let whole = components(n, rows, None, |_| false);
        let mut pairs: BTreeMap<(u32, u32), Vec<usize>> = BTreeMap::new();
        for (i, &(a, b)) in rows.iter().enumerate() {
            if a != b {
                pairs.entry((a.min(b), a.max(b))).or_default().push(i);
            }
        }
        let mut found = Vec::new();
        for ((a, b), ids) in pairs {
            let fwd = ids.iter().filter(|&&i| rows[i].0 == a).count();
            if fwd.max(ids.len() - fwd) > 1 {
                continue;
            }
            let without = components(n, rows, None, |i| ids.contains(&i));
            if without[a as usize] != without[b as usize] {
                assert_eq!(whole[a as usize], whole[b as usize]);
                let e = ids[0];
                found.push((e as u32, rows[e].0, rows[e].1));
            }
        }
        found.sort_unstable();
        let mut out = Bridges::default();
        for (e, s, d) in found {
            out.edge.push(e);
            out.src.push(s);
            out.dst.push(d);
        }
        out
    }

    fn graph(n: usize, rows: &[(u32, u32)]) -> Topology {
        let (src, dst) = rows.iter().copied().unzip();
        Topology::build(n, src, dst)
    }

    fn random_rows(n: u32, m: usize, seed: u64) -> Vec<(u32, u32)> {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut next = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        (0..m)
            .map(|_| ((next() % n as u64) as u32, (next() % n as u64) as u32))
            .collect()
    }

    /// Blocks by the definition, on the simple view: two edges that share a
    /// node `v` are in one block when their other ends stay connected without
    /// `v`, closed transitively. Numbered by the first row.
    fn brute_blocks(n: usize, rows: &[(u32, u32)]) -> Vec<Option<u32>> {
        let mut group: Vec<usize> = (0..rows.len()).collect();
        for v in 0..n as u32 {
            let without = components(n, rows, Some(v), |_| false);
            let at: Vec<(usize, u32)> = (rows.iter().enumerate())
                .filter(|(_, r)| r.0 != r.1 && (r.0 == v || r.1 == v))
                .map(|(i, r)| (i, r.0 + r.1 - v))
                .collect();
            for &(i, a) in &at {
                for &(j, b) in &at {
                    if without[a as usize] == without[b as usize] && group[i] != group[j] {
                        let (from, to) = (group[i], group[j]);
                        group
                            .iter_mut()
                            .filter(|g| **g == from)
                            .for_each(|g| *g = to);
                    }
                }
            }
        }
        let mut number = BTreeMap::new();
        (rows.iter().zip(&group))
            .map(|(r, g)| {
                let next = number.len() as u32;
                (r.0 != r.1).then(|| *number.entry(*g).or_insert(next))
            })
            .collect()
    }

    #[test]
    fn blocks_match_the_definition() {
        for case in 0..300u64 {
            let n = 1 + (case % 12) as u32;
            let rows = random_rows(n, (case % 23) as usize, case + 5);
            let t = graph(n as usize, &rows);
            let got = biconnected_components(&t, None);
            assert_eq!(got.component, brute_blocks(n as usize, &rows), "{rows:?}");
            let ends: Vec<_> = got
                .src
                .iter()
                .copied()
                .zip(got.dst.iter().copied())
                .collect();
            assert_eq!(ends, rows);
            // A locality relabel changes no number.
            let (src, dst) = rows.iter().copied().unzip();
            let moved = Topology::build_ordered(n as usize, src, dst, crate::NodeOrder::InDegree);
            assert_eq!(
                biconnected_components(&moved, None).component,
                got.component
            );
            // A mask is the graph of the rows it keeps.
            let keep: Vec<bool> = (0..rows.len()).map(|i| i % 3 != 0).collect();
            let kept: Vec<_> = (rows.iter().zip(&keep))
                .filter(|r| *r.1)
                .map(|r| *r.0)
                .collect();
            let masked = biconnected_components(&t, Some(&EdgeMask::from_bools(&keep)));
            assert_eq!(masked.component, brute_blocks(n as usize, &kept));
            assert!(masked.edge.iter().all(|&e| keep[e as usize]));
        }
    }

    /// Deep graphs: a path is one block per edge, closed it is one block.
    #[test]
    fn blocks_of_a_long_path_and_cycle() {
        let n = 300_000u32;
        let mut rows: Vec<_> = (0..n - 1).map(|v| (v, v + 1)).collect();
        let blocks = biconnected_components(&graph(n as usize, &rows), None);
        assert!((0..n - 1).all(|e| blocks.component[e as usize] == Some(e)));
        rows.push((n - 1, 0));
        let blocks = biconnected_components(&graph(n as usize, &rows), None);
        assert!(blocks.component.iter().all(|&c| c == Some(0)));
    }

    #[test]
    fn matches_the_definition_on_random_multigraphs() {
        // Sparse random multigraphs, with self-loops, parallel and
        // reciprocal rows and isolated nodes: mostly trees and cycles, so
        // with many points and bridges to find.
        for seed in 1..200u64 {
            let n = 2 + (seed as u32 * 7) % 30;
            let m = (seed as usize * 5) % (2 * n as usize);
            let rows = random_rows(n, m, seed);
            let topo = graph(n as usize + 2, &rows);
            assert_eq!(
                articulation_points(&topo, None),
                brute_points(n as usize + 2, &rows),
                "seed {seed}: {rows:?}"
            );
            assert_eq!(
                bridges(&topo, None),
                brute_bridges(n as usize + 2, &rows),
                "seed {seed}: {rows:?}"
            );
        }
    }

    #[test]
    fn honours_the_mask() {
        for seed in 1..60u64 {
            let n = 3 + (seed as u32 * 5) % 20;
            let rows = random_rows(n, 2 * n as usize, seed);
            let keep: Vec<bool> = (0..rows.len())
                .map(|i| !(i as u64 * seed).is_multiple_of(3))
                .collect();
            let kept: Vec<(u32, u32)> = rows
                .iter()
                .zip(&keep)
                .map(|(&r, &k)| if k { r } else { (0, 0) })
                .collect();
            let topo = graph(n as usize, &rows);
            let mask = EdgeMask::from_bools(&keep);
            assert_eq!(
                articulation_points(&topo, Some(&mask)),
                brute_points(n as usize, &kept),
                "seed {seed}"
            );
            // A masked-out row stands in as a self-loop, keeping its id.
            assert_eq!(
                bridges(&topo, Some(&mask)),
                brute_bridges(n as usize, &kept),
                "seed {seed}"
            );
        }
    }

    #[test]
    fn a_path_a_cycle_and_a_star() {
        // The path 0-1-2-3: every inner node splits it, every edge is a
        // bridge.
        let t = graph(4, &[(0, 1), (1, 2), (2, 3)]);
        let ap = articulation_points(&t, None);
        assert_eq!(ap.is_cut, [false, true, true, false]);
        assert_eq!(ap.pieces, [1, 2, 2, 1]);
        assert_eq!(ap.stranded, [0, 1, 1, 0]);
        assert_eq!(bridges(&t, None).edge, [0, 1, 2]);
        // The cycle 0-1-2-3-0: nothing.
        let t = graph(4, &[(0, 1), (1, 2), (2, 3), (3, 0)]);
        assert_eq!(articulation_points(&t, None).is_cut, [false; 4]);
        assert!(bridges(&t, None).is_empty());
        // A star, centre 2, stored inward: 0 -> 2, 1 -> 2, 3 -> 2.
        let t = graph(4, &[(0, 2), (1, 2), (3, 2)]);
        let ap = articulation_points(&t, None);
        assert_eq!(ap.is_cut, [false, false, true, false]);
        assert_eq!(ap.pieces, [1, 1, 3, 1]);
        assert_eq!(ap.stranded, [0, 0, 2, 0]);
        let b = bridges(&t, None);
        assert_eq!(
            (b.src, b.dst, b.edge),
            (vec![0, 1, 3], vec![2, 2, 2], vec![0, 1, 2])
        );
    }

    #[test]
    fn parallel_rows_are_two_edges_and_reciprocal_rows_one() {
        // 0 -> 1 twice: two edges, no bridge. 1 -> 2 and 2 -> 1: one road
        // both ways, a bridge, named by its first row (2) in its direction.
        // 2 -> 2: a self-loop, never a bridge.
        let t = graph(3, &[(0, 1), (0, 1), (1, 2), (2, 1), (2, 2)]);
        let b = bridges(&t, None);
        assert_eq!((b.src, b.dst, b.edge), (vec![1], vec![2], vec![2]));
        // Node 1 still separates 0 from 2.
        assert_eq!(articulation_points(&t, None).is_cut, [false, true, false]);
        // The first row of a pair can run child -> parent.
        let t = graph(2, &[(1, 0), (0, 1)]);
        let b = bridges(&t, None);
        assert_eq!((b.src, b.dst, b.edge), (vec![1], vec![0], vec![0]));
    }

    #[test]
    fn no_nodes_no_edges() {
        let t = graph(0, &[]);
        assert!(articulation_points(&t, None).is_cut.is_empty());
        assert!(bridges(&t, None).is_empty());
        let t = graph(3, &[]);
        let ap = articulation_points(&t, None);
        assert_eq!(ap.pieces, [0, 0, 0]);
        assert!(bridges(&t, None).is_empty());
    }

    #[test]
    fn a_deep_path_does_not_overflow_the_stack() {
        // A recursive search would be a million frames deep here.
        let n = 1_000_000u32;
        let src: Vec<u32> = (0..n - 1).collect();
        let dst: Vec<u32> = (1..n).collect();
        let t = Topology::build(n as usize, src, dst);
        let search = lowpoint(&t, None);
        let ap = articulation_points_from(&search);
        assert_eq!(ap.is_cut.iter().filter(|&&c| c).count(), n as usize - 2);
        // Cutting at node k leaves k nodes on one side, n - 1 - k on the
        // other: the smaller side is stranded.
        assert_eq!(ap.stranded[1], 1);
        assert_eq!(ap.stranded[(n / 2) as usize], n / 2 - 1);
        assert_eq!(bridges_from(&t, None, &search).len(), n as usize - 1);
    }

    /// The weight each node strands, against removing it and weighing the
    /// pieces its component falls into: every piece but the largest (most
    /// nodes, then most weight).
    #[test]
    fn stranded_weight_is_the_pieces_but_the_largest() {
        let mut rng = 777u64;
        let mut next = || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };
        for round in 0..200 {
            let n = 3 + (next() % 9) as usize;
            let m = (next() % (2 * n as u64)) as usize;
            let (mut src, mut dst) = (vec![], vec![]);
            for _ in 0..m {
                src.push((next() % n as u64) as u32);
                dst.push((next() % n as u64) as u32);
            }
            // Small integers, with ties, so sums are exact.
            let weight: Vec<f64> = (0..n).map(|_| (next() % 4) as f64).collect();
            let t = Topology::build(n, src.clone(), dst.clone());
            let got = stranded_weight(&t, None, &weight);
            let points = articulation_points(&t, None);
            let component = |skip: Option<usize>| -> Vec<usize> {
                let mut label = vec![usize::MAX; n];
                for start in 0..n {
                    if Some(start) == skip || label[start] != usize::MAX {
                        continue;
                    }
                    label[start] = start;
                    let mut stack = vec![start];
                    while let Some(u) = stack.pop() {
                        for i in 0..m {
                            let (a, b) = (src[i] as usize, dst[i] as usize);
                            for (x, y) in [(a, b), (b, a)] {
                                if x == u && Some(y) != skip && label[y] == usize::MAX {
                                    label[y] = start;
                                    stack.push(y);
                                }
                            }
                        }
                    }
                }
                label
            };
            let whole = component(None);
            for v in 0..n {
                let without = component(Some(v));
                // The pieces of v's component without v: (size, weight).
                let mut pieces: std::collections::BTreeMap<usize, (u32, f64)> = Default::default();
                for u in 0..n {
                    if u != v && whole[u] == whole[v] {
                        let p = pieces.entry(without[u]).or_insert((0, 0.0));
                        p.0 += 1;
                        p.1 += weight[u];
                    }
                }
                let mut sizes: Vec<(u32, f64)> = pieces.into_values().collect();
                sizes.sort_by(|a, b| a.partial_cmp(b).unwrap());
                let want = match sizes.len() > 1 {
                    true => sizes[..sizes.len() - 1].iter().map(|p| p.1).sum(),
                    false => 0.0,
                };
                assert_eq!(got[v], want, "round {round} node {v}");
                assert_eq!(
                    points.pieces[v] as usize,
                    sizes.len(),
                    "round {round} node {v}"
                );
            }
        }
    }
}
