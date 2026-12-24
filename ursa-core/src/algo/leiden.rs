//! Leiden community detection (Traag, Waltman and van Eck 2019): Louvain
//! with a refinement phase, so that every community is connected (URSA-182).
//!
//! [`super::louvain`] moves whole communities once it has merged them, so a
//! node that held one together can leave and strand the rest in two pieces
//! under one label. Leiden repeats three phases until nothing merges:
//!
//! 1. **Local moving** ([`move_nodes`]). As Louvain's: each node joins the
//!    neighbouring community of most gain, or an empty one.
//! 2. **Refinement** ([`refine`]). Inside each community, start again from
//!    single nodes and merge each into a well-connected part it has an edge
//!    to. A part is connected by construction.
//! 3. **Aggregation.** The *parts* collapse to super-nodes, over Louvain's
//!    working graph, and the next level starts with the parts of a community
//!    together, free to separate.
//!
//! The run is then repeated from its own result ([`MAX_ROUNDS`]), which only
//! ever raises the objective.
//!
//! A run that ends because nothing merged has one part per community, so its
//! communities are connected. One that ends early (a stalled refinement, or
//! [`MAX_SWEEPS`]) promises no such thing, so [`connected_parts`] splits what
//! is left in pieces: separating two groups with no edge between them never
//! lowers either objective.
//!
//! The refinement takes the part of most gain, as leidenalg does, where the
//! paper draws one at random. Edges are undirected, as in Louvain. Serial,
//! and deterministic for a seed.

use std::collections::VecDeque;

use crate::prefetch::prefetch;
use crate::topology::{EdgeMask, Topology};

use super::linked::Linked;
use super::louvain::{
    by_weights, first_appearance, renumber, Graph, Weight, Weights, MAX_SWEEPS, PREFETCH,
    SWEEP_GAIN_THRESHOLD,
};
use super::rng::{shuffled_order, DEFAULT_SEED};

/// What [`leiden`] maximizes. Both score a community by the weight inside it
/// less what its size would lead one to expect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum LeidenObjective {
    /// Modularity: the expectation is `resolution * K^2 / 4m`, with `K` the
    /// community's weighted degree and `m` the graph's edge weight.
    Modularity,
    /// The constant Potts model: `resolution * n (n - 1) / 2` for `n` nodes,
    /// so `resolution` is the edge density a community must exceed, whatever
    /// the size of the graph around it.
    Cpm,
}

/// The most times the algorithm runs, each from the last one's result, as
/// igraph and leidenalg do by default. The second run can gain a lot (0.1 of
/// modularity on random graphs with local structure, 400k edges), later ones
/// under 0.001 between them, for the cost of a run each. It stops sooner when
/// a run gains less than [`SWEEP_GAIN_THRESHOLD`].
const MAX_ROUNDS: u64 = 2;

/// The least gain that counts as one, as in Louvain's local moving.
const EPS: f64 = 1e-12;

/// Community label per node (contiguous `0..k`, by first appearance in node
/// order), every community connected. A node without edges is a community of
/// its own. `weights` are per edge row, non-negative (`None`: 1 each); `mask`
/// restricts the graph to the edges it keeps. Deterministic given `seed` (a
/// fixed one when `None`).
pub fn leiden(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    objective: LeidenObjective,
    resolution: f64,
    seed: Option<u64>,
) -> Vec<u32> {
    if let Some(w) = weights {
        assert_eq!(w.len(), topo.n_edges(), "one weight per edge");
    }
    let singletons = || (0..topo.n_nodes() as u32).collect();
    if topo.n_edges() == 0 {
        return singletons();
    }
    let linked = Linked::of(topo, mask);
    if linked.len() == 0 {
        return singletons();
    }
    let linked = (linked.n_isolated() > 0).then_some(linked);
    let base = Graph::from_topology(topo, weights, mask, linked.as_ref());
    // The two objectives differ only in what a node weighs in the
    // expectation, and in its scale.
    let (mass, scale) = match objective {
        LeidenObjective::Modularity => (base.k.clone(), resolution / base.m2),
        LeidenObjective::Cpm => (vec![1.0; base.n()], resolution),
    };
    let mut labels: Vec<u32> = (0..base.n() as u32).collect();
    if base.m2 > 0.0 {
        let seed = seed.unwrap_or(DEFAULT_SEED);
        for round in 0..MAX_ROUNDS {
            let (next, gain) = run(&base, &mass, scale, seed.wrapping_add(round), labels);
            labels = next;
            if gain * 2.0 / base.m2 < SWEEP_GAIN_THRESHOLD {
                break;
            }
        }
    }
    let labels = connected_parts(&base, &labels);
    match &linked {
        None => labels,
        Some(l) => first_appearance(l, &labels),
    }
}

/// One run over `base` from the communities `labels` (contiguous): the new
/// communities (contiguous) and what they gain, in edge weight.
fn run(base: &Graph, mass: &[f64], scale: f64, seed: u64, labels: Vec<u32>) -> (Vec<u32>, f64) {
    let mut gain = 0.0;
    // The working graph once it is aggregated, its nodes' masses, the
    // community each starts the level in, and each base node's place in it.
    let mut graph: Option<Graph> = None;
    let mut mass = mass.to_vec();
    let mut start = labels;
    let mut place: Vec<u32> = (0..base.n() as u32).collect();
    let comm = loop {
        let g = graph.as_ref().unwrap_or(base);
        let (comm, c, gained) =
            by_weights!(&g.weights, ws => move_nodes(g, ws, &mass, scale, seed, start));
        gain += gained;
        if c == g.n() {
            break comm;
        }
        let (part, parts) = by_weights!(&g.weights, ws => {
            refine(g, ws, &mass, scale, seed, &comm, c)
        });
        if parts == g.n() {
            break comm;
        }
        let mut part_mass = vec![0.0; parts];
        start = vec![0; parts];
        for (u, &p) in part.iter().enumerate() {
            part_mass[p as usize] += mass[u];
            start[p as usize] = comm[u];
        }
        mass = part_mass;
        for p in &mut place {
            *p = part[*p as usize];
        }
        graph = Some(match graph.take() {
            Some(g) => g.aggregate_owned(&part, parts),
            None => base.aggregate(&part, parts),
        });
    };
    let labels: Vec<u32> = place.iter().map(|&p| comm[p as usize]).collect();
    (renumber(&labels), gain)
}

/// The weight from one node into each group of its neighbours, dense over
/// group ids, with the groups met.
struct Tally {
    weight: Vec<f64>,
    seen: Vec<bool>,
    met: Vec<u32>,
}

impl Tally {
    fn new(n: usize) -> Tally {
        Tally {
            weight: vec![0.0; n],
            seen: vec![false; n],
            met: Vec::new(),
        }
    }

    #[inline]
    fn add(&mut self, group: u32, w: f64) {
        if !std::mem::replace(&mut self.seen[group as usize], true) {
            self.met.push(group);
        }
        self.weight[group as usize] += w;
    }

    fn clear(&mut self) {
        for &g in &self.met {
            self.weight[g as usize] = 0.0;
            self.seen[g as usize] = false;
        }
        self.met.clear();
    }
}

/// Local moving from the communities `comm` (contiguous): the new
/// communities (contiguous), their number, and the gain in edge weight.
///
/// Louvain's queue and stops (see `louvain::one_level`), with two
/// differences: it starts from a partition, not from single nodes, and a node
/// better off alone moves to an empty community.
pub(super) fn move_nodes<W: Weight>(
    graph: &Graph,
    ws: &[W],
    mass: &[f64],
    scale: f64,
    seed: u64,
    mut comm: Vec<u32>,
) -> (Vec<u32>, usize, f64) {
    let n = graph.n();
    let mut total = vec![0.0f64; n];
    let mut size = vec![0u32; n];
    for (&c, &m) in comm.iter().zip(mass) {
        total[c as usize] += m;
        size[c as usize] += 1;
    }
    let mut empty: Vec<u32> = (0..n as u32).filter(|&c| size[c as usize] == 0).collect();
    let mut queue: VecDeque<u32> = shuffled_order(n, seed).into();
    let mut queued = vec![true; n];
    let mut into = Tally::new(n);
    // The communities a move to could beat staying, with their gains.
    let mut better: Vec<(u32, f64)> = Vec::new();

    let sweep = n + ws.len();
    let (mut work, mut next_check) = (0usize, sweep);
    let (mut gained, mut since_check) = (0.0f64, 0.0f64);
    while let Some(u) = queue.pop_front() {
        queued[u as usize] = false;
        let (from, mu) = (comm[u as usize], mass[u as usize]);
        let (nbrs, wts) = graph.neighbors(ws, u);
        for (i, (&v, &w)) in nbrs.iter().zip(wts).enumerate() {
            if let Some(&ahead) = nbrs.get(i + PREFETCH) {
                prefetch(&comm, ahead as usize);
            }
            into.add(comm[v as usize], w.get());
        }
        // Without u in it, what staying is worth; then the best move, in
        // ascending community id, so that a tie goes to the smallest.
        total[from as usize] -= mu;
        size[from as usize] -= 1;
        let worth = |c: u32| into.weight[c as usize] - scale * mu * total[c as usize];
        let stay = worth(from);
        let (mut to, mut best) = (from, stay);
        let bar = stay + EPS;
        for &c in &into.met {
            let gain = worth(c);
            if c != from && gain > bar {
                better.push((c, gain));
            }
        }
        better.sort_unstable_by_key(|&(c, _)| c);
        for (c, gain) in better.drain(..) {
            if gain > best + EPS {
                (to, best) = (c, gain);
            }
        }
        into.clear();
        // Alone, a node is worth 0.
        if size[from as usize] > 0 && best < -EPS {
            to = empty.pop().expect("a community of two leaves one empty");
            best = 0.0;
        } else if to != from && size[from as usize] == 0 {
            empty.push(from);
        }
        total[to as usize] += mu;
        size[to as usize] += 1;
        if to != from {
            comm[u as usize] = to;
            since_check += best - stay;
            for &v in nbrs {
                if comm[v as usize] != to && !std::mem::replace(&mut queued[v as usize], true) {
                    queue.push_back(v);
                }
            }
        }
        work += nbrs.len() + 1;
        if work >= next_check {
            gained += since_check;
            if since_check * 2.0 / graph.m2 < SWEEP_GAIN_THRESHOLD || work >= sweep * MAX_SWEEPS {
                since_check = 0.0;
                break;
            }
            since_check = 0.0;
            next_check = work + sweep;
        }
    }
    gained += since_check;
    let c = size.iter().filter(|&&s| s > 0).count();
    (renumber(&comm), c, gained)
}

/// The parts of the communities `comm` (`0..c`): a part per node
/// (contiguous), and their number.
///
/// Every node starts as a part of its own. In a seeded order, each that is
/// still alone and well connected to the rest of its community joins the
/// well-connected part of it that gains most, if any gains. A set `s` of a
/// community `S` is well connected when its weight to the rest of `S` is at
/// least what the objective expects between the two. A node only joins a part
/// it has an edge of some weight to, and never leaves one, so a part is
/// connected.
fn refine<W: Weight>(
    graph: &Graph,
    ws: &[W],
    mass: &[f64],
    scale: f64,
    seed: u64,
    comm: &[u32],
    c: usize,
) -> (Vec<u32>, usize) {
    let n = graph.n();
    let mut comm_mass = vec![0.0f64; c];
    for (&c, &m) in comm.iter().zip(mass) {
        comm_mass[c as usize] += m;
    }
    let mut part: Vec<u32> = (0..n as u32).collect();
    let mut size = vec![1u32; n];
    let mut part_mass = mass.to_vec();
    // Each part's weight to the rest of its community.
    let mut out: Vec<f64> = (0..n as u32)
        .map(|u| {
            let (nbrs, wts) = graph.neighbors(ws, u);
            nbrs.iter()
                .zip(wts)
                .filter(|(&v, _)| comm[v as usize] == comm[u as usize])
                .map(|(_, w)| w.get())
                .sum()
        })
        .collect();
    let mut into = Tally::new(n);
    for u in shuffled_order(n, seed) {
        // A node's part is alone until another joins it.
        let (ui, own) = (u as usize, part[u as usize]);
        if size[own as usize] != 1 {
            continue;
        }
        let all = comm_mass[comm[ui] as usize];
        let connected = |out: f64, mass: f64| out > 0.0 && out + EPS >= scale * mass * (all - mass);
        if !connected(out[ui], mass[ui]) {
            continue;
        }
        let (nbrs, wts) = graph.neighbors(ws, u);
        for (&v, &w) in nbrs.iter().zip(wts) {
            if comm[v as usize] == comm[ui] {
                into.add(part[v as usize], w.get());
            }
        }
        into.met.sort_unstable();
        let (mut to, mut best) = (own, 0.0f64);
        for &p in &into.met {
            let gain = into.weight[p as usize] - scale * mass[ui] * part_mass[p as usize];
            if gain > best + EPS && connected(out[p as usize], part_mass[p as usize]) {
                (to, best) = (p, gain);
            }
        }
        if to != own {
            let (own, to) = (own as usize, to as usize);
            out[to] += out[own] - 2.0 * into.weight[to];
            part_mass[to] += mass[ui];
            size[to] += 1;
            size[own] = 0;
            part[ui] = to as u32;
        }
        into.clear();
    }
    let parts = size.iter().filter(|&&s| s > 0).count();
    (renumber(&part), parts)
}

/// The connected pieces of the communities `labels`, numbered by first
/// appearance in node order: the communities themselves when each is
/// connected.
fn connected_parts(graph: &Graph, labels: &[u32]) -> Vec<u32> {
    by_weights!(&graph.weights, ws => {
        let mut piece = vec![u32::MAX; labels.len()];
        let mut next = 0u32;
        let mut stack = Vec::new();
        for s in 0..labels.len() {
            if piece[s] != u32::MAX {
                continue;
            }
            piece[s] = next;
            stack.push(s as u32);
            while let Some(u) = stack.pop() {
                for &v in graph.neighbors(ws, u).0 {
                    let v = v as usize;
                    if piece[v] == u32::MAX && labels[v] == labels[s] {
                        piece[v] = next;
                        stack.push(v as u32);
                    }
                }
            }
            next += 1;
        }
        piece
    })
}

#[cfg(test)]
mod tests {
    use super::super::{community_totals, louvain, louvain_weighted};
    use super::*;
    use LeidenObjective::{Cpm, Modularity};

    /// A seeded stream of numbers below a bound (an LCG's high bits).
    fn stream(mut x: u64) -> impl FnMut(u32) -> u32 {
        move |below| {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((x >> 33) % u64::from(below)) as u32
        }
    }

    /// `groups` groups of `size` nodes, `inside` random edges in each and
    /// `across` between any two nodes, the weights 1 to 5 in fifths.
    fn planted(
        groups: u32,
        size: u32,
        inside: u32,
        across: u32,
        seed: u64,
    ) -> (Topology, Vec<f64>) {
        let mut next = stream(seed);
        let (mut src, mut dst) = (Vec::new(), Vec::new());
        for g in 0..groups {
            for _ in 0..inside {
                src.push(g * size + next(size));
                dst.push(g * size + next(size));
            }
        }
        for _ in 0..across {
            src.push(next(groups * size));
            dst.push(next(groups * size));
        }
        let w = src.iter().map(|_| f64::from(5 + next(21)) / 5.0).collect();
        (Topology::build((groups * size) as usize, src, dst), w)
    }

    fn count(labels: &[u32]) -> usize {
        labels.iter().max().map_or(0, |&m| m as usize + 1)
    }

    fn q(t: &Topology, w: Option<&[f64]>, labels: &[u32], resolution: f64) -> f64 {
        community_totals(t, w, None, labels, count(labels))
            .modularity(resolution)
            .unwrap()
    }

    /// The communities in more than one piece, by label propagation over the
    /// rows (not `connected_parts`, which the kernel itself uses).
    fn disconnected(t: &Topology, labels: &[u32]) -> usize {
        let mut root: Vec<u32> = (0..labels.len() as u32).collect();
        loop {
            let mut changed = false;
            for u in 0..labels.len() as u32 {
                t.out().for_each_neighbor(u, |v| {
                    let (a, b) = (root[u as usize], root[v as usize]);
                    if labels[u as usize] == labels[v as usize] && a != b {
                        root[u as usize] = a.min(b);
                        root[v as usize] = a.min(b);
                        changed = true;
                    }
                });
            }
            if !changed {
                break;
            }
        }
        let mut pieces = vec![0usize; count(labels)];
        for (u, &r) in root.iter().enumerate() {
            pieces[labels[u] as usize] += usize::from(r as usize == u);
        }
        pieces.iter().filter(|&&p| p > 1).count()
    }

    #[test]
    fn connected_and_no_worse_than_louvain() {
        for seed in 0..12u64 {
            // From clear groups to a sparse random graph with hardly any.
            for (inside, across) in [(200, 300), (60, 900), (0, 2500)] {
                let (t, w) = planted(40, 50, inside, across, seed);
                for resolution in [0.5, 1.0, 2.5] {
                    for w in [None, Some(w.as_slice())] {
                        let ours = leiden(&t, w, None, Modularity, resolution, Some(seed));
                        assert_eq!(disconnected(&t, &ours), 0);
                        let theirs = match w {
                            None => louvain(&t, None, resolution, Some(seed), false),
                            Some(w) => louvain_weighted(&t, w, None, resolution, Some(seed), false),
                        };
                        let (a, b) = (q(&t, w, &ours, resolution), q(&t, w, &theirs, resolution));
                        assert!(
                            a >= b - 1e-3,
                            "{a} < {b} ({inside}, {across}, {resolution})"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn connects_what_louvain_leaves_in_two_pieces() {
        // A tree, found by search. Louvain ends with 4-8 and 9-10 as one
        // community, though only nodes 2 and 3, of another, join them.
        let src = vec![0, 0, 2, 3, 0, 3, 1, 4, 2, 9, 3, 6, 11];
        let dst = vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13];
        let w = [3., 2., 4., 2., 4., 4., 2., 2., 1., 1., 1., 4., 2.];
        let t = Topology::build(14, src, dst);
        let theirs = louvain_weighted(&t, &w, None, 1.0, Some(7), false);
        assert_eq!(disconnected(&t, &theirs), 1);
        for seed in 0..20 {
            let ours = leiden(&t, Some(&w), None, Modularity, 1.0, Some(seed));
            assert_eq!(disconnected(&t, &ours), 0);
            assert!(q(&t, Some(&w), &ours, 1.0) > q(&t, Some(&w), &theirs, 1.0));
        }
    }

    #[test]
    fn labels_are_by_first_appearance_and_isolated_nodes_are_alone() {
        // Two triangles, nodes 0 and 4 on no edge, 8 with a self-loop only.
        let src = vec![1, 2, 3, 5, 6, 7, 8];
        let dst = vec![2, 3, 1, 6, 7, 5, 8];
        let t = Topology::build(9, src, dst);
        for seed in 0..5 {
            assert_eq!(
                leiden(&t, None, None, Modularity, 1.0, Some(seed)),
                [0, 1, 1, 1, 2, 3, 3, 3, 4]
            );
        }
        let none = Topology::build(3, vec![], vec![]);
        assert_eq!(leiden(&none, None, None, Modularity, 1.0, None), [0, 1, 2]);
        let empty = Topology::build(0, vec![], vec![]);
        assert!(leiden(&empty, None, None, Modularity, 1.0, None).is_empty());
        // No weight at all: nothing to gain.
        let zero = [0.0; 7];
        let alone: Vec<u32> = (0..9).collect();
        for objective in [Modularity, Cpm] {
            assert_eq!(leiden(&t, Some(&zero), None, objective, 1.0, None), alone);
        }
    }

    #[cfg(feature = "rayon")]
    #[test]
    fn the_same_on_any_thread_count() {
        // Weights whose sums depend on their order, and enough edges for the
        // working graph to be built in chunks.
        let (t, w) = planted(20, 100, 5000, 20_000, 9);
        let w: Vec<f64> = w.iter().map(|x| x.sqrt() / 3.0).collect();
        let labels = |threads: usize| {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap();
            pool.install(|| leiden(&t, Some(&w), None, Modularity, 1.0, Some(5)))
        };
        let one = labels(1);
        assert_eq!((labels(3), labels(8)), (one.clone(), one));
    }

    #[test]
    fn a_mask_leaves_edges_out() {
        let (t, w) = planted(8, 20, 60, 60, 3);
        let keep: Vec<bool> = (0..t.n_edges()).map(|e| e % 3 != 0).collect();
        let mask = EdgeMask::from_bools(&keep);
        let kept: Vec<usize> = (0..t.n_edges()).filter(|e| e % 3 != 0).collect();
        let (mut src, mut dst) = (vec![0; t.n_edges()], vec![0; t.n_edges()]);
        for u in 0..t.n_nodes() as u32 {
            t.out().for_each_neighbor_row(u, |v, e| {
                (src[e as usize], dst[e as usize]) = (u, v);
            });
        }
        let pick = |v: &[u32]| kept.iter().map(|&e| v[e]).collect::<Vec<_>>();
        let sub = Topology::build(t.n_nodes(), pick(&src), pick(&dst));
        let sub_w: Vec<f64> = kept.iter().map(|&e| w[e]).collect();
        assert_eq!(
            leiden(&t, Some(&w), Some(&mask), Modularity, 1.0, Some(1)),
            leiden(&sub, Some(&sub_w), None, Modularity, 1.0, Some(1)),
        );
    }

    #[test]
    fn cpm_finds_cliques_whatever_the_size_of_the_graph() {
        // A ring of 60 cliques of 5: modularity merges neighbours (its
        // resolution limit), CPM at density 0.5 does not.
        let (mut src, mut dst) = (Vec::new(), Vec::new());
        for g in 0..60u32 {
            for a in 0..5 {
                for b in 0..a {
                    src.push(g * 5 + a);
                    dst.push(g * 5 + b);
                }
            }
            src.push(g * 5);
            dst.push((g + 1) % 60 * 5 + 1);
        }
        let t = Topology::build(300, src, dst);
        let cliques: Vec<u32> = (0..300).map(|v| v / 5).collect();
        assert_eq!(leiden(&t, None, None, Cpm, 0.5, Some(1)), cliques);
        assert!(count(&leiden(&t, None, None, Modularity, 1.0, Some(1))) < 60);
    }

    #[test]
    fn a_disconnected_community_is_split() {
        let t = Topology::build(5, vec![0, 1, 3], vec![1, 2, 4]);
        let g = Graph::from_topology(&t, None, None, None);
        assert_eq!(connected_parts(&g, &[0, 0, 0, 0, 0]), [0, 0, 0, 1, 1]);
        assert_eq!(connected_parts(&g, &[0, 1, 0, 1, 1]), [0, 1, 2, 3, 3]);
    }
}
