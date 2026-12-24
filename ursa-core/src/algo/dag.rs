//! Directed acyclic graphs: a topological order with its layers, one cycle
//! when there is no such order, and the longest path (NetworkX's
//! `topological_sort`, `topological_generations`, `find_cycle` and
//! `dag_longest_path`).
//!
//! **Order and layers** are Kahn's algorithm, a layer at a time: layer 0 is
//! the nodes no edge enters, and taking a layer away with its edges leaves
//! the next. A node is freed by the last of its predecessors, so its layer is
//! one more than the largest among them. Within a layer nodes go by the
//! graph's node order (the original id, see [`Topology::original_id`]), so
//! the order is the same on every run and under a locality relabel (#172).
//! The nodes never freed are those on a cycle or after one.
//!
//! **A cycle** is found among the nodes never freed. Each has a predecessor
//! that is never freed either, so walking back from any of them must repeat a
//! node, and what lies between the two visits is a cycle. The one returned is
//! the shortest through that cycle's first node in node order: a breadth-first
//! search, so the witness is short enough to read.
//!
//! **The longest path** relaxes each node's edges in topological order. By the
//! number of edges it is read off the layers.
//!
//! A self-loop is a cycle of one edge. Parallel edges are separate edges: they
//! change no order, a cycle takes the first row of them, and a longest path the
//! heaviest. All serial, in time proportional to the nodes and edges.

use crate::topology::{Direction, EdgeMask, Topology};

/// A topological order, as parallel vectors: the `i`-th node in the order is
/// `node[i]`, in layer `layer[i]`. Layers do not decrease.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TopologicalOrder {
    pub node: Vec<u32>,
    /// 0 for a node no edge enters, else one more than the largest layer
    /// among the node's predecessors.
    pub layer: Vec<u32>,
}

/// The graph has a cycle, so no topological order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cyclic {
    /// A node on a cycle: the first of [`find_cycle`]'s.
    pub node: u32,
}

/// The edges of one cycle in order, as parallel vectors: `edge[i]` runs from
/// `src[i]` to `dst[i]`, which is `src[i + 1]`, and the last `dst` is the
/// first `src`. Empty when there is no cycle.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cycle {
    pub src: Vec<u32>,
    pub dst: Vec<u32>,
    pub edge: Vec<u32>,
}

/// A longest path: its nodes in order, and the total weight of the path to
/// each (0 for the first). Empty when the graph has no edges.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LongestPath {
    pub node: Vec<u32>,
    pub cost: Vec<f64>,
}

/// Every node in an order where each edge `mask` keeps runs from an earlier
/// node to a later one (`In`: from a later one to an earlier one), with its
/// layer; an error if the graph has a cycle. `dir` is `Out` or `In`: an
/// undirected edge has no order.
pub fn topological_sort(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    dir: Direction,
) -> Result<TopologicalOrder, Cyclic> {
    assert_ne!(dir, Direction::Both, "a topological order needs directions");
    let n = topo.n_nodes();
    // How many of a node's incoming edges are from nodes not yet placed.
    let mut waiting = vec![0u32; n];
    for u in 0..n as u32 {
        topo.for_each_neighbor(u, dir, mask, |v| waiting[v as usize] += 1);
    }
    let mut order = TopologicalOrder::default();
    let mut current: Vec<u32> = (0..n as u32)
        .filter(|&v| waiting[v as usize] == 0)
        .collect();
    let mut layer = 0u32;
    while !current.is_empty() {
        current.sort_unstable_by_key(|&v| topo.original_id(v));
        let mut next = Vec::new();
        for &u in &current {
            topo.for_each_neighbor(u, dir, mask, |v| {
                waiting[v as usize] -= 1;
                if waiting[v as usize] == 0 {
                    next.push(v);
                }
            });
        }
        order.layer.resize(order.node.len() + current.len(), layer);
        order.node.append(&mut current);
        current = next;
        layer += 1;
    }
    if order.node.len() < n {
        let cycle = find_cycle(topo, mask, None);
        return Err(Cyclic { node: cycle.src[0] });
    }
    Ok(order)
}

/// One cycle of the edges `mask` keeps, following them as stored; empty when
/// there is none. With a `source`, only a cycle `source` reaches: the shortest
/// through `source` itself if it is on one. See the module docs for which
/// cycle it is.
pub fn find_cycle(topo: &Topology, mask: Option<&EdgeMask>, source: Option<u32>) -> Cycle {
    let n = topo.n_nodes();
    // The nodes to look among: all, or those the source reaches.
    let mut within = vec![source.is_none(); n];
    if let Some(s) = source {
        if s as usize >= n {
            return Cycle::default();
        }
        let through = shortest_cycle_through(topo, mask, s);
        if !through.edge.is_empty() {
            return through;
        }
        within[s as usize] = true;
        let mut stack = vec![s];
        while let Some(u) = stack.pop() {
            topo.for_each_neighbor(u, Direction::Out, mask, |v| {
                if !within[v as usize] {
                    within[v as usize] = true;
                    stack.push(v);
                }
            });
        }
    }
    // Kahn's algorithm; what it never frees is on a cycle or after one. A
    // node `within` has all its successors `within`.
    let mut waiting = vec![0u32; n];
    for u in (0..n as u32).filter(|&u| within[u as usize]) {
        topo.for_each_neighbor(u, Direction::Out, mask, |v| waiting[v as usize] += 1);
    }
    let mut free: Vec<u32> = (0..n as u32)
        .filter(|&v| within[v as usize] && waiting[v as usize] == 0)
        .collect();
    while let Some(u) = free.pop() {
        within[u as usize] = false;
        topo.for_each_neighbor(u, Direction::Out, mask, |v| {
            waiting[v as usize] -= 1;
            if waiting[v as usize] == 0 {
                free.push(v);
            }
        });
    }
    let first = |nodes: &mut dyn Iterator<Item = u32>| nodes.min_by_key(|&v| topo.original_id(v));
    let Some(start) = first(&mut (0..n as u32).filter(|&v| within[v as usize])) else {
        return Cycle::default();
    };
    // Each node left has a predecessor left: the first in node order.
    let mut before = vec![u32::MAX; n];
    for u in (0..n as u32).filter(|&u| within[u as usize]) {
        topo.for_each_neighbor(u, Direction::Out, mask, |v| {
            let b = &mut before[v as usize];
            if *b == u32::MAX || topo.original_id(u) < topo.original_id(*b) {
                *b = u;
            }
        });
    }
    // Back from `start` until a node repeats: that node is on a cycle.
    let mut seen = vec![false; n];
    let mut v = start;
    while !seen[v as usize] {
        seen[v as usize] = true;
        v = before[v as usize];
    }
    let mut on_cycle = vec![v];
    let mut u = before[v as usize];
    while u != v {
        on_cycle.push(u);
        u = before[u as usize];
    }
    let from = first(&mut on_cycle.into_iter()).expect("a cycle has a node");
    shortest_cycle_through(topo, mask, from)
}

/// The cycle of fewest edges from `s` back to it; of several, the one a
/// breadth-first search in node order meets first. Empty if there is none.
fn shortest_cycle_through(topo: &Topology, mask: Option<&EdgeMask>, s: u32) -> Cycle {
    // parent[v] is v's predecessor plus one, 0 while v is unreached. `s` is
    // left unreached, so the search ends by reaching it.
    let mut parent = vec![0u32; topo.n_nodes()];
    let mut frontier = vec![s];
    while !frontier.is_empty() && parent[s as usize] == 0 {
        let mut next = Vec::new();
        for &u in &frontier {
            topo.for_each_neighbor(u, Direction::Out, mask, |v| {
                if parent[v as usize] == 0 {
                    parent[v as usize] = u + 1;
                    next.push(v);
                }
            });
        }
        next.sort_unstable_by_key(|&v| topo.original_id(v));
        frontier = next;
    }
    let mut cycle = Cycle::default();
    if parent[s as usize] == 0 {
        return cycle;
    }
    let mut v = s;
    loop {
        let u = parent[v as usize] - 1;
        // The first of the rows from u to v.
        let mut row = u32::MAX;
        topo.out().for_each_neighbor_row(u, |x, e| {
            if x == v && mask.is_none_or(|m| m.keep(e)) {
                row = row.min(e);
            }
        });
        cycle.src.push(u);
        cycle.dst.push(v);
        cycle.edge.push(row);
        v = u;
        if v == s {
            break;
        }
    }
    cycle.src.reverse();
    cycle.dst.reverse();
    cycle.edge.reverse();
    cycle
}

/// The longest path to a node found so far, its three numbers side by side: an
/// edge reads them all, at a random node.
#[derive(Clone, Copy)]
struct Longest {
    cost: f64,
    hops: u32,
    /// The node before, or `u32::MAX`.
    parent: u32,
}

impl Longest {
    const NONE: Longest = Longest {
        cost: 0.0,
        hops: 0,
        parent: u32::MAX,
    };
}

/// The path of greatest total weight along `dir` (`Out` or `In`), over the
/// edges `mask` keeps; an error if the graph has a cycle.
///
/// `weights` is one non-negative weight per edge row (the caller validates
/// them), or `None` for the number of edges. Of several longest paths it is
/// one of the most edges, ending at the node first in node order; at each
/// node back from there the predecessor is chosen by the same rule. Weights
/// are summed in `f64` from the path's start.
pub fn longest_path(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    weights: Option<&[f64]>,
    dir: Direction,
) -> Result<LongestPath, Cyclic> {
    if let Some(w) = weights {
        assert_eq!(
            w.len(),
            topo.n_edges(),
            "weights length must equal the edge count"
        );
    }
    let n = topo.n_nodes();
    let order = topological_sort(topo, mask, dir)?;
    let Some(weights) = weights else {
        return Ok(most_edges(topo, mask, dir, &order));
    };
    let mut best = vec![Longest::NONE; n];
    for &u in &order.node {
        let from = best[u as usize];
        let (cu, hu) = (from.cost, from.hops + 1);
        let relax = |v: u32, w: f64| {
            let to = &mut best[v as usize];
            let c = cu + w;
            let longer = c > to.cost || (c == to.cost && hu > to.hops);
            let tied =
                c == to.cost && hu == to.hops && topo.original_id(u) < topo.original_id(to.parent);
            if longer || tied {
                *to = Longest {
                    cost: c,
                    hops: hu,
                    parent: u,
                };
            }
        };
        topo.for_each_weighted_neighbor(u, weights, dir, mask, relax);
    }
    let end = (0..n as u32).max_by(|&a, &b| {
        let (x, y) = (&best[a as usize], &best[b as usize]);
        x.cost
            .total_cmp(&y.cost)
            .then(x.hops.cmp(&y.hops))
            .then(topo.original_id(b).cmp(&topo.original_id(a)))
    });
    let mut path = LongestPath::default();
    let Some(mut v) = end.filter(|&v| best[v as usize].hops > 0) else {
        return Ok(path);
    };
    while v != u32::MAX {
        path.node.push(v);
        path.cost.push(best[v as usize].cost);
        v = best[v as usize].parent;
    }
    path.node.reverse();
    path.cost.reverse();
    Ok(path)
}

/// [`longest_path`] by the number of edges, which is a node's layer: a path
/// back from the first node of the last layer, to the first node of each
/// layer that has an edge to the one after it. Nothing is kept per node.
fn most_edges(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    dir: Direction,
    order: &TopologicalOrder,
) -> LongestPath {
    let mut path = LongestPath::default();
    let last = order.layer.last().map_or(0, |&l| l);
    if last == 0 {
        return path;
    }
    let from = |layer: u32| order.layer.partition_point(|&l| l < layer);
    let mut v = order.node[from(last)];
    path.node.push(v);
    for layer in (0..last).rev() {
        let nodes = &order.node[from(layer)..from(layer + 1)];
        let leads = |u: u32| {
            let mut found = false;
            topo.for_each_neighbor(u, dir, mask, |x| found |= x == v);
            found
        };
        v = *nodes
            .iter()
            .find(|&&u| leads(u))
            .expect("a node has a predecessor a layer before it");
        path.node.push(v);
    }
    path.node.reverse();
    path.cost = (0..=last).map(f64::from).collect();
    path
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NodeOrder;

    // 5 -> 0, 5 -> 2, 0 -> 3, 2 -> 3, 3 -> 1, 5 -> 1 twice; 4 on no edge.
    fn dag() -> Topology {
        Topology::build(6, vec![5, 5, 0, 2, 3, 5, 5], vec![0, 2, 3, 3, 1, 1, 1])
    }

    #[test]
    fn order_goes_by_layer_then_node() {
        // nx.topological_generations: [4, 5], [0, 2], [3], [1].
        let order = topological_sort(&dag(), None, Direction::Out).unwrap();
        assert_eq!(order.node, vec![4, 5, 0, 2, 3, 1]);
        assert_eq!(order.layer, vec![0, 0, 1, 1, 2, 3]);
        // On G.reverse(): [1, 4], [3], [0, 2], [5].
        let order = topological_sort(&dag(), None, Direction::In).unwrap();
        assert_eq!(order.node, vec![1, 4, 3, 0, 2, 5]);
        assert_eq!(order.layer, vec![0, 0, 1, 2, 2, 3]);
        let none = Topology::build(0, vec![], vec![]);
        assert_eq!(
            topological_sort(&none, None, Direction::Out).unwrap(),
            TopologicalOrder::default()
        );
    }

    #[test]
    fn a_cycle_is_one_and_short() {
        assert_eq!(find_cycle(&dag(), None, None), Cycle::default());
        // 0 -> 1 -> 2 -> 3 -> 1, and a shortcut 2 -> 1; rows 4 and 5 are
        // both 2 -> 1. 3 -> 4 leads off the cycles.
        let t = Topology::build(5, vec![0, 1, 2, 3, 2, 2, 3], vec![1, 2, 3, 1, 1, 1, 4]);
        let c = find_cycle(&t, None, None);
        assert_eq!((c.src, c.dst, c.edge), (vec![1, 2], vec![2, 1], vec![1, 4]));
        assert_eq!(
            topological_sort(&t, None, Direction::Out),
            Err(Cyclic { node: 1 })
        );
        assert_eq!(
            longest_path(&t, None, None, Direction::In),
            Err(Cyclic { node: 1 })
        );
        // 3 is on the longer one only; 4 reaches none.
        let c = find_cycle(&t, None, Some(3));
        assert_eq!((c.src, c.edge), (vec![3, 1, 2], vec![3, 1, 2]));
        assert_eq!(find_cycle(&t, None, Some(0)).src, vec![1, 2]);
        assert_eq!(find_cycle(&t, None, Some(4)), Cycle::default());
        assert_eq!(find_cycle(&t, None, Some(9)), Cycle::default());
        // Without both shortcuts, the long one; without 3 -> 1 too, none.
        let m = EdgeMask::from_bools(&[true, true, true, true, false, false, true]);
        assert_eq!(find_cycle(&t, Some(&m), None).src, vec![1, 2, 3]);
        let m = EdgeMask::from_bools(&[true, true, true, false, false, false, true]);
        assert_eq!(find_cycle(&t, Some(&m), None), Cycle::default());
        assert!(topological_sort(&t, Some(&m), Direction::Out).is_ok());
    }

    #[test]
    fn a_self_loop_is_a_cycle() {
        let t = Topology::build(3, vec![0, 2], vec![1, 2]);
        let c = find_cycle(&t, None, None);
        assert_eq!((c.src, c.dst, c.edge), (vec![2], vec![2], vec![1]));
        assert_eq!(find_cycle(&t, None, Some(0)), Cycle::default());
    }

    #[test]
    fn longest_paths() {
        let path = |w: Option<&[f64]>, dir| {
            let p = longest_path(&dag(), None, w, dir).unwrap();
            (p.node, p.cost)
        };
        // Through 0 or 2: 0 is first in node order.
        assert_eq!(
            path(None, Direction::Out),
            (vec![5, 0, 3, 1], vec![0.0, 1.0, 2.0, 3.0])
        );
        assert_eq!(path(None, Direction::In).0, vec![1, 3, 0, 5]);
        // The heavier of two parallel rows wins on its own.
        let w = [1.0, 1.0, 1.0, 1.0, 1.0, 0.5, 9.0];
        assert_eq!(path(Some(&w), Direction::Out), (vec![5, 1], vec![0.0, 9.0]));
        // All of weight 0, the most edges.
        assert_eq!(path(Some(&[0.0; 7]), Direction::Out).0, vec![5, 0, 3, 1]);
        // No edges, no path.
        let none = EdgeMask::from_bools(&[false; 7]);
        assert_eq!(
            longest_path(&dag(), Some(&none), None, Direction::Out).unwrap(),
            LongestPath::default()
        );
    }

    /// A locality relabel (#172) changes no answer, read through the
    /// original ids.
    #[test]
    fn a_relabel_changes_nothing() {
        let n = 60u32;
        let (mut src, mut dst) = (Vec::new(), Vec::new());
        for i in 0..n {
            for step in [1, 4, 9] {
                if i + step < n {
                    // Ids that do not follow the order.
                    src.push((i * 7) % n);
                    dst.push(((i + step) * 7) % n);
                }
            }
            if i % 7 != 0 {
                src.push(0);
                dst.push((i * 7) % n);
            }
        }
        let w: Vec<f64> = (0..src.len()).map(|e| f64::from(e as u32 % 3)).collect();
        let check = |src: &[u32], dst: &[u32], w: &[f64]| {
            let plain = Topology::build(n as usize, src.to_vec(), dst.to_vec());
            let moved = Topology::build_ordered(
                n as usize,
                src.to_vec(),
                dst.to_vec(),
                NodeOrder::InDegree,
            );
            assert!(moved.original_ids().is_some(), "the graph is relabelled");
            let back =
                |v: Vec<u32>| -> Vec<u32> { v.into_iter().map(|v| moved.original_id(v)).collect() };
            for dir in [Direction::Out, Direction::In] {
                let order = |t| topological_sort(t, None, dir).map(|o| (o.node, o.layer));
                assert_eq!(
                    order(&plain).ok(),
                    order(&moved).ok().map(|(v, l)| (back(v), l))
                );
                for w in [None, Some(w)] {
                    let path = |t| longest_path(t, None, w, dir).map(|p| (p.node, p.cost));
                    assert_eq!(
                        path(&plain).ok(),
                        path(&moved).ok().map(|(v, c)| (back(v), c))
                    );
                }
            }
            let (a, b) = (
                find_cycle(&plain, None, None),
                find_cycle(&moved, None, None),
            );
            assert_eq!((a.src, a.edge.clone()), (back(b.src), b.edge));
            a.edge.len()
        };
        assert_eq!(check(&src, &dst, &w), 0);
        src.push((50 * 7) % n);
        dst.push((20 * 7) % n);
        let mut w = w;
        w.push(1.0);
        assert!(check(&src, &dst, &w) > 1);
    }
}
