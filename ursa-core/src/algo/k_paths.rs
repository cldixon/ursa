//! Several shortest paths between two nodes (URSA-184): the `k` least-cost
//! simple paths ([`k_shortest_paths`], NetworkX's `shortest_simple_paths`)
//! and every path of the least cost ([`all_shortest_paths`]).
//!
//! **A path is a sequence of nodes**, none repeated: parallel edges are one
//! step, at the least of their weights. Its cost is the sum of its weights
//! in `f64` from the source on, or without weights its number of edges, so
//! two paths are of equal cost when those sums are equal.
//!
//! **Order.** Paths come by cost; of equal cost the one of fewest edges
//! first; then in the graph's node order (original ids, see
//! [`Topology::original_id`]), compared node by node from the source. The
//! searches are serial and break every tie by that rule, so the paths are
//! the same on any thread count and under a locality relabel (#172).
//!
//! **k paths** are found by Yen's algorithm with Lawler's refinement: once a
//! path is taken, the paths not yet returned that shared its class are split
//! by where they leave it, one class per node of the path, and one search
//! finds the best path of each. The classes share no path, so none is found
//! twice. A search leaves nodes out through its own scratch, not through an
//! [`EdgeMask`], which would cost a pass over every edge per search; `mask`
//! is the caller's view and is only read.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};

use super::bfs::TotalF64;
use crate::topology::{Direction, EdgeMask, Topology};

/// One path from the source to the target.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SimplePath {
    /// Its nodes in order, the source and the target included.
    pub node: Vec<u32>,
    /// The cost from the source to each: 0 first, the path's cost last.
    pub cost: Vec<f64>,
}

/// What [`all_shortest_paths`] found.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShortestPaths {
    /// The paths, at most the limit given, in the module's order.
    pub paths: Vec<SimplePath>,
    /// Whether there are more than `paths`.
    pub truncated: bool,
    /// How many there are in all. `None` when that is not known: past
    /// `u64::MAX`, or truncated where edges of weight 0 on the paths make
    /// counting as hard as listing.
    pub total: Option<u64>,
}

/// The view searched: the edges followed and what they cost.
struct View<'a> {
    topo: &'a Topology,
    mask: Option<&'a EdgeMask>,
    weights: Option<&'a [f64]>,
    dir: Direction,
}

impl View<'_> {
    fn new<'a>(
        topo: &'a Topology,
        mask: Option<&'a EdgeMask>,
        weights: Option<&'a [f64]>,
        dir: Direction,
    ) -> View<'a> {
        if let Some(w) = weights {
            assert_eq!(
                w.len(),
                topo.n_edges(),
                "weights length must equal the edge count"
            );
        }
        View {
            topo,
            mask,
            weights,
            dir,
        }
    }

    /// Every step from `u`, with its cost.
    fn steps(&self, u: u32, mut f: impl FnMut(u32, f64)) {
        match self.weights {
            Some(w) => self
                .topo
                .for_each_weighted_neighbor(u, w, self.dir, self.mask, f),
            None => self
                .topo
                .for_each_neighbor(u, self.dir, self.mask, |v| f(v, 1.0)),
        }
    }

    fn order(&self, nodes: &[u32]) -> Vec<u32> {
        nodes.iter().map(|&v| self.topo.original_id(v)).collect()
    }

    /// Whether both are nodes, and not the same one.
    fn joins(&self, source: u32, target: u32) -> bool {
        let n = self.topo.n_nodes();
        (source as usize) < n && (target as usize) < n && source != target
    }
}

/// The scratch of the searches, one entry per node, cleared after each by
/// the nodes it touched. Zero is the clean state, so the pages no search
/// reaches are never written.
struct Search {
    /// Each node's predecessor plus one, 0 while not reached. A node left
    /// out, and the node a search starts at, is its own.
    parent: Vec<u32>,
    dist: Vec<f64>,
    hops: Vec<u32>,
    settled: Vec<bool>,
    touched: Vec<u32>,
}

impl Search {
    fn new(n: usize) -> Search {
        Search {
            parent: vec![0; n],
            dist: vec![0.0; n],
            hops: vec![0; n],
            settled: vec![false; n],
            touched: Vec::new(),
        }
    }

    fn clear(&mut self) {
        for v in self.touched.drain(..) {
            self.parent[v as usize] = 0;
            self.settled[v as usize] = false;
        }
    }

    /// Leave `v` out: it reads as settled already.
    fn close(&mut self, v: u32) {
        self.parent[v as usize] = v + 1;
        self.settled[v as usize] = true;
        self.touched.push(v);
    }

    /// The best path of one class: those that start with `prefix` (at the
    /// costs `cost`), and then go to a node not in `banned`. Appended to the
    /// prefix; `None` if there is none, or none of cost at most `bound`.
    fn best(
        &mut self,
        view: &View,
        prefix: &[u32],
        cost: &[f64],
        banned: &[u32],
        target: u32,
        bound: f64,
    ) -> Option<SimplePath> {
        let (&spur, before) = prefix.split_last().expect("a prefix has the source");
        for &v in before {
            self.close(v);
        }
        let start = *cost.last().expect("a cost per node");
        let found = match view.weights {
            None => self.breadth_first(view, spur, start, banned, target, bound),
            Some(_) => self.dijkstra(view, spur, start, banned, target, bound),
        };
        let path = found.then(|| {
            let (mut node, mut costs) = (Vec::new(), Vec::new());
            let mut v = target;
            while v != spur {
                node.push(v);
                costs.push(self.dist[v as usize]);
                v = self.parent[v as usize] - 1;
            }
            let joined = |head: &[u32]| head.iter().chain(node.iter().rev()).copied().collect();
            SimplePath {
                node: joined(prefix),
                cost: cost.iter().chain(costs.iter().rev()).copied().collect(),
            }
        });
        self.clear();
        path
    }

    /// The unweighted search. A node's new neighbours join the next level in
    /// node order, so each level is in the order of its nodes' paths, and
    /// the first node to reach another is the one the rule chooses.
    fn breadth_first(
        &mut self,
        view: &View,
        spur: u32,
        start: f64,
        banned: &[u32],
        target: u32,
        bound: f64,
    ) -> bool {
        self.close(spur);
        let mut frontier = vec![spur];
        let mut next = Vec::new();
        let mut level = start;
        while !frontier.is_empty() && level < bound {
            level += 1.0;
            next.clear();
            for &u in &frontier {
                let first = next.len();
                view.steps(u, |v, _| {
                    if self.parent[v as usize] == 0 && !(u == spur && banned.contains(&v)) {
                        self.parent[v as usize] = u + 1;
                        self.dist[v as usize] = level;
                        self.touched.push(v);
                        next.push(v);
                    }
                });
                if self.parent[target as usize] != 0 {
                    return true;
                }
                next[first..].sort_unstable_by_key(|&v| view.topo.original_id(v));
            }
            std::mem::swap(&mut frontier, &mut next);
        }
        false
    }

    /// The weighted search: Dijkstra on (distance, edges), as
    /// [`super::distances`]' and for its reasons. Of two predecessors that
    /// give a node the same key, both settled, the one whose own path comes
    /// first.
    fn dijkstra(
        &mut self,
        view: &View,
        spur: u32,
        start: f64,
        banned: &[u32],
        target: u32,
        bound: f64,
    ) -> bool {
        let topo = view.topo;
        self.parent[spur as usize] = spur + 1;
        self.dist[spur as usize] = start;
        self.hops[spur as usize] = 0;
        self.touched.push(spur);
        let mut heap = BinaryHeap::new();
        heap.push(Reverse((TotalF64(start), 0u32, topo.original_id(spur))));
        while let Some(Reverse((TotalF64(du), hu, o))) = heap.pop() {
            let u = topo.node_of_original(o);
            if self.settled[u as usize] {
                continue; // stale heap entry
            }
            if u == target {
                return true;
            }
            self.settled[u as usize] = true;
            view.steps(u, |v, w| {
                let i = v as usize;
                if self.settled[i] || (u == spur && banned.contains(&v)) {
                    return;
                }
                let (nd, nh) = (du + w, hu + 1);
                // An infinite cost is no path, as for `shortest_path`.
                if nd > bound || nd == f64::INFINITY {
                    return;
                }
                if self.parent[i] == 0 {
                    self.touched.push(v);
                } else {
                    let known = (self.dist[i], self.hops[i]);
                    let better = nd < known.0 || (nd == known.0 && nh < known.1);
                    if !better {
                        let p = self.parent[i] - 1;
                        if (nd, nh) == known && self.comes_first(topo, u, p) {
                            // The same key, so the heap entry stands.
                            self.parent[i] = u + 1;
                        }
                        return;
                    }
                }
                self.dist[i] = nd;
                self.hops[i] = nh;
                self.parent[i] = u + 1;
                heap.push(Reverse((TotalF64(nd), nh, topo.original_id(v))));
            });
        }
        false
    }

    /// Whether the path found to `a` comes before the one to `b` in node
    /// order; both are settled, at the same number of edges. They are
    /// compared where they first part, the last place they differ walking
    /// back.
    fn comes_first(&self, topo: &Topology, mut a: u32, mut b: u32) -> bool {
        let mut first = false;
        while a != b {
            first = topo.original_id(a) < topo.original_id(b);
            a = self.parent[a as usize] - 1;
            b = self.parent[b as usize] - 1;
        }
        first
    }
}

/// A path's place in the module's order.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Rank {
    cost: TotalF64,
    edges: usize,
    nodes: Vec<u32>,
}

impl Rank {
    fn of(view: &View, path: &SimplePath) -> Rank {
        Rank {
            cost: TotalF64(*path.cost.last().expect("a path has a cost")),
            edges: path.node.len(),
            nodes: view.order(&path.node),
        }
    }
}

/// The best path of a class: the paths that agree with it up to position
/// `leaves`, and from there go to a node not in `banned`.
struct Candidate {
    path: SimplePath,
    leaves: usize,
    banned: Vec<u32>,
}

/// The `k` least-cost simple paths from `source` to `target` along `dir`,
/// over the edges `mask` keeps, in the module's order; fewer if there are
/// fewer. None from a node to itself, or from or to an index out of range.
///
/// `weights` is one non-negative weight per edge row (the caller validates
/// them), or `None` for the number of edges.
pub fn k_shortest_paths(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    weights: Option<&[f64]>,
    source: u32,
    target: u32,
    k: usize,
    dir: Direction,
) -> Vec<SimplePath> {
    let view = View::new(topo, mask, weights, dir);
    let mut found: Vec<SimplePath> = Vec::new();
    if k == 0 || !view.joins(source, target) {
        return found;
    }
    let mut search = Search::new(topo.n_nodes());
    // The best path of every class not yet split, at most as many as are
    // still wanted: one that ranks after those can never be returned.
    let mut waiting: BTreeMap<Rank, Candidate> = BTreeMap::new();
    let first = search.best(&view, &[source], &[0.0], &[], target, f64::INFINITY);
    if let Some(path) = first {
        waiting.insert(
            Rank::of(&view, &path),
            Candidate {
                path,
                leaves: 0,
                banned: Vec::new(),
            },
        );
    }
    while let Some((_, taken)) = waiting.pop_first() {
        let Candidate {
            path,
            leaves,
            mut banned,
        } = taken;
        let wanted = k - found.len() - 1;
        if wanted == 0 {
            found.push(path);
            break;
        }
        // The rest of its class, by the node at which they leave it.
        for i in leaves..path.node.len() - 1 {
            banned.push(path.node[i + 1]);
            let bound = match waiting.last_key_value() {
                Some((worst, _)) if waiting.len() >= wanted => worst.cost.0,
                _ => f64::INFINITY,
            };
            let (prefix, cost) = (&path.node[..=i], &path.cost[..=i]);
            if let Some(next) = search.best(&view, prefix, cost, &banned, target, bound) {
                waiting.insert(
                    Rank::of(&view, &next),
                    Candidate {
                        path: next,
                        leaves: i,
                        banned: std::mem::take(&mut banned),
                    },
                );
                if waiting.len() > wanted {
                    waiting.pop_last();
                }
            }
            banned.clear();
        }
        found.push(path);
    }
    found
}

/// Every path of least cost from `source` to `target` along `dir`, over the
/// edges `mask` keeps, in the module's order, up to `max_paths` of them:
/// their number can be exponential in the graph's size. Past the limit,
/// those returned are the first in node order alone. None from a node to
/// itself, or from or to an index out of range.
///
/// `weights` is as for [`k_shortest_paths`]. One search finds the distances
/// and one pass back over the nodes it settled finds those on a shortest
/// path; listing then never leaves them.
pub fn all_shortest_paths(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    weights: Option<&[f64]>,
    source: u32,
    target: u32,
    max_paths: usize,
    dir: Direction,
) -> ShortestPaths {
    let view = View::new(topo, mask, weights, dir);
    let none = ShortestPaths {
        total: Some(0),
        ..ShortestPaths::default()
    };
    if !view.joins(source, target) {
        return none;
    }
    let n = topo.n_nodes();
    let Some((dist, settled)) = settle(&view, source, target) else {
        return none;
    };
    let tight = |u: u32, v: u32, w: f64| {
        let (from, to) = (dist[u as usize], dist[v as usize]);
        u != v && to < f64::INFINITY && from + w == to
    };

    // The nodes on a shortest path, numbered from 1 (0: not on one), and
    // the steps from each that stay on one. A step goes to a node settled
    // later, but for one of weight 0, which may go either way: with any,
    // the pass runs until it finds no more.
    let mut place = vec![0u32; n];
    let mut on_path: Vec<u32> = vec![target];
    place[target as usize] = 1;
    let mut level = false;
    loop {
        let before = on_path.len();
        for &u in settled.iter().rev() {
            if place[u as usize] != 0 {
                continue;
            }
            let mut reaches = false;
            view.steps(u, |v, w| {
                if tight(u, v, w) {
                    reaches |= place[v as usize] != 0;
                    level |= dist[u as usize] == dist[v as usize];
                }
            });
            if reaches {
                on_path.push(u);
                place[u as usize] = on_path.len() as u32;
            }
        }
        if !level || on_path.len() == before {
            break;
        }
    }
    let steps: Vec<Vec<u32>> = on_path
        .iter()
        .map(|&u| {
            let mut to = Vec::new();
            if u != target {
                view.steps(u, |v, w| {
                    if place[v as usize] != 0 && tight(u, v, w) {
                        to.push(v);
                    }
                });
                to.sort_unstable_by_key(|&v| topo.original_id(v));
                to.dedup();
            }
            to
        })
        .collect();
    let at = |v: u32| place[v as usize] as usize - 1;
    // Whether a step of no cost is on one of them: then the steps can go in
    // a circle, and a walk along them can close itself in.
    let level = on_path.iter().zip(&steps).any(|(&u, to)| {
        to.iter()
            .any(|&v| dist[u as usize].total_cmp(&dist[v as usize]).is_eq())
    });

    // `on_path` has every node after the ones it steps to.
    let total = (!level)
        .then(|| {
            let mut count = vec![Some(1u64); on_path.len()];
            for (i, to) in steps.iter().enumerate().skip(1) {
                count[i] = to
                    .iter()
                    .try_fold(0u64, |sum, &v| sum.checked_add(count[at(v)]?));
            }
            count[at(source)]
        })
        .flatten();

    let mut walk = Walk {
        steps: &steps,
        place: &place,
        target,
        on: vec![false; on_path.len()],
        seen: vec![0; on_path.len()],
        round: 0,
    };
    let mut paths = Vec::new();
    let mut truncated = false;
    // Depth first: the path so far, and each node's next step to try.
    let mut path = vec![source];
    let mut tried = vec![0usize];
    walk.on[at(source)] = true;
    while let Some(&u) = path.last() {
        let next = tried.last_mut().expect("a place per node of the path");
        let step = steps[at(u)].get(*next).copied();
        *next += 1;
        match step {
            Some(v) if v == target => {
                if paths.len() == max_paths {
                    truncated = true;
                    break;
                }
                let node: Vec<u32> = path.iter().copied().chain([v]).collect();
                let cost = node.iter().map(|&v| dist[v as usize]).collect();
                paths.push(SimplePath { node, cost });
            }
            Some(v) => {
                if !level || (!walk.on[at(v)] && walk.reaches(v)) {
                    walk.on[at(v)] = true;
                    path.push(v);
                    tried.push(0);
                }
            }
            None => {
                walk.on[at(u)] = false;
                path.pop();
                tried.pop();
            }
        }
    }
    // One cost, so fewest edges first; the sort keeps node order.
    paths.sort_by_key(|p| p.node.len());
    ShortestPaths {
        total: match truncated {
            false => Some(paths.len() as u64),
            true => total,
        },
        paths,
        truncated,
    }
}

/// The distance from `source` of every node no farther than `target`
/// (infinite where not known), and the nodes settled, nearest first;
/// `None` if `target` is not reached.
fn settle(view: &View, source: u32, target: u32) -> Option<(Vec<f64>, Vec<u32>)> {
    let topo = view.topo;
    let mut dist = vec![f64::INFINITY; topo.n_nodes()];
    dist[source as usize] = 0.0;
    if view.weights.is_none() {
        // A level at a time, the target's level left whole or not: its
        // nodes are on no path to it.
        let mut settled = vec![source];
        let mut i = 0;
        while i < settled.len() && dist[target as usize] == f64::INFINITY {
            let u = settled[i];
            let level = dist[u as usize] + 1.0;
            view.steps(u, |v, _| {
                if dist[v as usize] == f64::INFINITY {
                    dist[v as usize] = level;
                    settled.push(v);
                }
            });
            i += 1;
        }
        let end = dist[target as usize];
        // Every node a step nearer is found: the level is complete before
        // any node of it is expanded.
        settled.retain(|&v| dist[v as usize] < end);
        return (end < f64::INFINITY).then_some((dist, settled));
    }
    let mut done = vec![false; topo.n_nodes()];
    let mut settled = Vec::new();
    let mut heap = BinaryHeap::new();
    heap.push(Reverse((TotalF64(0.0), topo.original_id(source))));
    while let Some(Reverse((TotalF64(du), o))) = heap.pop() {
        // Nodes as far as the target too: steps of weight 0 may lead from
        // them to it.
        if du > dist[target as usize] {
            break;
        }
        let u = topo.node_of_original(o);
        if done[u as usize] {
            continue; // stale heap entry
        }
        done[u as usize] = true;
        settled.push(u);
        view.steps(u, |v, w| {
            let nd = du + w;
            if nd < dist[v as usize] {
                dist[v as usize] = nd;
                heap.push(Reverse((TotalF64(nd), topo.original_id(v))));
            }
        });
    }
    (dist[target as usize] < f64::INFINITY).then_some((dist, settled))
}

/// The walk along the shortest paths' steps: the nodes on the path so far,
/// and the check that a step does not close it in, needed only with steps
/// of weight 0. With it every step taken leads to a path, so the time per
/// path is bounded.
struct Walk<'a> {
    steps: &'a [Vec<u32>],
    place: &'a [u32],
    target: u32,
    on: Vec<bool>,
    seen: Vec<u64>,
    round: u64,
}

impl Walk<'_> {
    /// Whether `v` reaches the target without a node of the path so far.
    fn reaches(&mut self, v: u32) -> bool {
        self.round += 1;
        let at = |v: u32| self.place[v as usize] as usize - 1;
        let mut stack = vec![v];
        self.seen[at(v)] = self.round;
        while let Some(u) = stack.pop() {
            for &v in &self.steps[at(u)] {
                if v == self.target {
                    return true;
                }
                if !self.on[at(v)] && self.seen[at(v)] != self.round {
                    self.seen[at(v)] = self.round;
                    stack.push(v);
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NodeOrder;

    type Rows = Vec<(f64, Vec<u32>)>;

    fn rows(paths: &[SimplePath]) -> Rows {
        paths
            .iter()
            .map(|p| (*p.cost.last().unwrap(), p.node.clone()))
            .collect()
    }

    /// Every simple path, by trying them all, in the module's order.
    fn brute(view: &View, source: u32, target: u32) -> Rows {
        fn go(view: &View, target: u32, node: &mut Vec<u32>, cost: f64, out: &mut Rows) {
            let u = *node.last().unwrap();
            if u == target {
                out.push((cost, node.clone()));
                return;
            }
            let mut best = std::collections::BTreeMap::new();
            view.steps(u, |v, w| {
                let known = best.entry(v).or_insert(w);
                *known = known.min(w);
            });
            for (v, w) in best {
                if !node.contains(&v) {
                    node.push(v);
                    go(view, target, node, cost + w, out);
                    node.pop();
                }
            }
        }
        let mut out = Vec::new();
        go(view, target, &mut vec![source], 0.0, &mut out);
        out.sort_by(|(a, p), (b, q)| {
            a.total_cmp(b)
                .then(p.len().cmp(&q.len()))
                .then(view.order(p).cmp(&view.order(q)))
        });
        out
    }

    /// Both functions against every simple path, on small random graphs with
    /// parallel edges, self-loops, a mask, zero and tied weights, and
    /// relabelled.
    #[test]
    fn matches_every_simple_path() {
        let mut state = 7u64;
        let mut random = |n: u64| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) % n
        };
        let mut several = 0;
        for case in 0..300 {
            let n = 4 + random(4) as u32;
            let m = 6 + random(12) as usize;
            let mut ends = || {
                (0..m)
                    .map(|_| random(u64::from(n)) as u32)
                    .collect::<Vec<_>>()
            };
            let (src, dst) = (ends(), ends());
            let weights: Vec<f64> = (0..m).map(|_| random(4) as f64 / 2.0).collect();
            let keep: Vec<bool> = (0..m).map(|_| random(8) != 0).collect();
            let order = match case % 2 {
                0 => NodeOrder::AsGiven,
                _ => NodeOrder::InDegree,
            };
            let topo = Topology::build_ordered(n as usize, src, dst, order);
            let mask = EdgeMask::from_bools(&keep);
            for dir in [Direction::Out, Direction::In, Direction::Both] {
                for w in [None, Some(weights.as_slice())] {
                    for mask in [None, Some(&mask)] {
                        let view = View::new(&topo, mask, w, dir);
                        let every = brute(&view, 0, 1);
                        for k in [1, 2, 5, 1000] {
                            let got = k_shortest_paths(&topo, mask, w, 0, 1, k, dir);
                            assert_eq!(rows(&got), every[..k.min(every.len())], "{case} {k}");
                        }
                        let least = every.first().map_or(0.0, |p| p.0);
                        let ties = every.iter().take_while(|p| p.0 == least).count();
                        let all = all_shortest_paths(&topo, mask, w, 0, 1, 1000, dir);
                        assert_eq!(rows(&all.paths), every[..ties], "{case}");
                        assert_eq!((all.truncated, all.total), (false, Some(ties as u64)));
                        if ties > 1 {
                            several += 1;
                            let one = all_shortest_paths(&topo, mask, w, 0, 1, 1, dir);
                            assert_eq!((one.paths.len(), one.truncated), (1, true));
                            assert!(one.total.is_none_or(|t| t == ties as u64));
                            assert!(one.total.is_some() || w.is_some());
                        }
                    }
                }
            }
        }
        assert!(several > 100, "{several}");
    }

    #[test]
    fn counts_more_paths_than_it_lists() {
        // 70 diamonds in a row: 2^70 paths, and 2^20 over the last 20.
        let (mut src, mut dst) = (Vec::new(), Vec::new());
        for i in 0..70u32 {
            let a = 3 * i;
            src.extend([a, a, a + 1, a + 2]);
            dst.extend([a + 1, a + 2, a + 3, a + 3]);
        }
        let topo = Topology::build(211, src, dst);
        let from = |s| all_shortest_paths(&topo, None, None, s, 210, 3, Direction::Out);
        let some = from(150);
        assert_eq!((some.paths.len(), some.total), (3, Some(1 << 20)));
        assert_eq!((from(0).truncated, from(0).total), (true, None));
        let k = k_shortest_paths(&topo, None, None, 150, 210, 3, Direction::Out);
        assert_eq!(k, some.paths);
    }

    #[test]
    fn no_path_no_rows() {
        let topo = Topology::build(4, vec![0, 1], vec![1, 2]);
        for (s, t) in [(0, 3), (2, 0), (1, 1), (0, 9), (9, 0)] {
            assert!(k_shortest_paths(&topo, None, None, s, t, 3, Direction::Out).is_empty());
            let all = all_shortest_paths(&topo, None, None, s, t, 3, Direction::Out);
            assert_eq!((all.paths.len(), all.total), (0, Some(0)));
        }
        // A step of infinite weight is none.
        let w = [1.0, f64::INFINITY];
        assert!(k_shortest_paths(&topo, None, Some(&w), 0, 2, 3, Direction::Out).is_empty());
        let all = all_shortest_paths(&topo, None, Some(&w), 0, 2, 3, Direction::Out);
        assert_eq!((all.paths.len(), all.total), (0, Some(0)));
    }
}
