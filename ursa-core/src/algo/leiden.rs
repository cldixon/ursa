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
//! ever raises the objective. Each run goes on until nothing merges, though
//! some levels gain nothing: two communities may only be able to merge, or to
//! trade parts, once their parts are few and large (up to 0.17 of modularity,
//! after two levels that gained none). Every way tried to end a run, or a
//! level's local moving, early at a small gain lost modularity on some kind of
//! graph, up to 0.002 (URSA-202).
//!
//! A run that ends because nothing merged has one part per community, so its
//! communities are connected. One whose refinement stalled (no node joined
//! another, though communities have several) promises no such thing, so then
//! [`pieces`] splits what is left in pieces: separating two groups with no
//! edge between them never lowers either objective.
//!
//! The refinement takes the part of most gain, as leidenalg does, where the
//! paper draws one at random. Edges are undirected, as in Louvain.
//! Deterministic for a seed, on any thread count: local moving is serial, and
//! the refinement, the split and the aggregation run in parallel over
//! communities that do not depend on each other. (Louvain's parallel local
//! moving was no faster than its serial one on 4 threads, at 10M and at 40M
//! edges, so there is none here: URSA-202.)

use std::collections::VecDeque;
use std::ops::Range;

use crate::parallel::*;
use crate::prefetch::prefetch;
use crate::topology::{EdgeMask, Topology};

use super::linked::Linked;
use super::louvain::{
    by_weights, first_appearance, node_blocks, renumber, split_at_bounds, Graph, Weight, Weights,
    MAX_SWEEPS, PREFETCH, SWEEP_GAIN_THRESHOLD,
};
use super::rng::{shuffled_order, DEFAULT_SEED};
use super::trace::{self, Stopwatch};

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
    let clock = Stopwatch::start();
    let base = Graph::from_topology(topo, weights, mask, linked.as_ref());
    trace::say(|| {
        format!(
            "leiden: working graph of {} nodes built in {:.3} s",
            base.n(),
            clock.secs()
        )
    });
    // The two objectives differ only in what a node weighs in the
    // expectation, and in its scale.
    let (mass, scale) = match objective {
        LeidenObjective::Modularity => (base.k.clone(), resolution / base.m2),
        LeidenObjective::Cpm => (vec![1.0; base.n()], resolution),
    };
    let mut labels: Vec<u32> = (0..base.n() as u32).collect();
    let mut stalled = false;
    if base.m2 > 0.0 {
        let seed = seed.unwrap_or(DEFAULT_SEED);
        for round in 0..MAX_ROUNDS {
            let clock = Stopwatch::start();
            let (next, gain, stuck) = run(&base, &mass, scale, seed.wrapping_add(round), labels);
            stalled = stuck;
            labels = next;
            trace::say(|| {
                format!(
                    "leiden: run {round} gained {:.6} in {:.3} s",
                    gain * 2.0 / base.m2,
                    clock.secs()
                )
            });
            if gain * 2.0 / base.m2 < SWEEP_GAIN_THRESHOLD {
                break;
            }
        }
    }
    if stalled {
        let clock = Stopwatch::start();
        let groups = Groups::of(&labels, labels.iter().max().map_or(0, |&c| c as usize + 1));
        labels = by_weights!(&base.weights, ws => pieces(&base, ws, &labels, &groups)).0;
        trace::say(|| format!("leiden: split into pieces in {:.3} s", clock.secs()));
    }
    match &linked {
        None => labels,
        Some(l) => first_appearance(l, &labels),
    }
}

/// One run over `base` from the communities `labels` (contiguous): the new
/// communities (contiguous), what they gain, in edge weight, and whether the
/// run ended on a stalled refinement, so that they may be in pieces.
fn run(
    base: &Graph,
    mass: &[f64],
    scale: f64,
    seed: u64,
    labels: Vec<u32>,
) -> (Vec<u32>, f64, bool) {
    let mut gain = 0.0;
    // The working graph once it is aggregated, its nodes' masses, the
    // community each starts the level in, and each base node's place in it.
    let mut graph: Option<Graph> = None;
    let mut mass = mass.to_vec();
    let mut start = labels;
    let mut place: Vec<u32> = (0..base.n() as u32).collect();
    let (comm, stalled) = loop {
        let g = graph.as_ref().unwrap_or(base);
        let clock = Stopwatch::start();
        let (comm, c, gained) =
            by_weights!(&g.weights, ws => move_nodes(g, ws, &mass, scale, seed, start));
        gain += gained;
        trace::say(|| {
            format!(
                "leiden level: {} nodes, {} edges; local moving {:.3} s; {c} communities, \
                 gained {:.6}",
                g.n(),
                g.targets.len() / 2,
                clock.secs(),
                gained * 2.0 / g.m2
            )
        });
        if c == g.n() {
            break (comm, false);
        }
        let clock = Stopwatch::start();
        let groups = Groups::of(&comm, c);
        let (part, parts) = by_weights!(&g.weights, ws => {
            refine(g, ws, &mass, scale, seed, &comm, &groups)
        });
        if parts == g.n() {
            break (comm, true);
        }
        let refining = clock.secs();
        let clock = Stopwatch::start();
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
        drop(groups);
        graph = Some(match graph.take() {
            Some(g) => g.aggregate_owned(&part, parts),
            None => base.aggregate(&part, parts),
        });
        trace::say(|| {
            format!(
                "leiden level: refinement {refining:.3} s, {parts} parts; aggregation {:.3} s",
                clock.secs()
            )
        });
    };
    let labels: Vec<u32> = place.iter().map(|&p| comm[p as usize]).collect();
    (renumber(&labels), gain, stalled)
}

/// A community in local moving: its mass, and the weight into it from the node
/// being visited. Side by side, as every visit reads both of each community
/// it meets, so a community costs one cache miss.
#[derive(Clone, Copy)]
struct Cell {
    /// [`UNMET`] until the visited node has an edge into the community.
    into: f64,
    total: f64,
}

/// No weight yet: weights are never negative.
const UNMET: f64 = -1.0;

/// Add `w` to `into`, the weight into `group`, listing the group when first
/// met.
#[inline(always)]
fn tally(into: &mut f64, met: &mut Vec<u32>, group: u32, w: f64) {
    if *into < 0.0 {
        *into = w;
        met.push(group);
    } else {
        *into += w;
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
    let alone = Cell {
        into: UNMET,
        total: 0.0,
    };
    let mut cells = vec![alone; n];
    let mut size = vec![0u32; n];
    for (&c, &m) in comm.iter().zip(mass) {
        cells[c as usize].total += m;
        size[c as usize] += 1;
    }
    let mut empty: Vec<u32> = (0..n as u32).filter(|&c| size[c as usize] == 0).collect();
    let mut queue: VecDeque<u32> = shuffled_order(n, seed).into();
    let mut queued = vec![true; n];
    // The communities the visited node has an edge into.
    let mut met: Vec<u32> = Vec::new();
    // The communities a move to could beat staying, with their gains.
    let mut better: Vec<(u32, f64)> = Vec::new();

    let sweep = n + ws.len();
    let (mut work, mut next_check) = (0usize, sweep);
    let (mut gained, mut since_check) = (0.0f64, 0.0f64);
    while let Some(u) = queue.pop_front() {
        queued[u as usize] = false;
        // The order is random, so ask for the next nodes' places early: for
        // the next one's adjacency, and for what finds the one after's.
        if let Some(&next) = queue.get(1) {
            prefetch(&graph.offsets, next as usize);
            prefetch(&comm, next as usize);
            prefetch(mass, next as usize);
        }
        if let Some(&next) = queue.front() {
            let at = graph.offsets[next as usize];
            if at < ws.len() {
                prefetch(&graph.targets, at);
                prefetch(ws, at);
            }
        }
        let (from, mu) = (comm[u as usize], mass[u as usize]);
        let (nbrs, wts) = graph.neighbors(ws, u);
        for (i, (&v, &w)) in nbrs.iter().zip(wts).enumerate() {
            if let Some(&ahead) = nbrs.get(i + PREFETCH) {
                prefetch(&comm, ahead as usize);
            }
            if let Some(&ahead) = nbrs.get(i + PREFETCH / 2) {
                prefetch(&cells, comm[ahead as usize] as usize);
            }
            let c = comm[v as usize];
            tally(&mut cells[c as usize].into, &mut met, c, w.get());
        }
        // Without u in it, what staying is worth; then the best move, in
        // ascending community id, so that a tie goes to the smallest.
        cells[from as usize].total -= mu;
        size[from as usize] -= 1;
        let worth = |cell: Cell| cell.into.max(0.0) - scale * mu * cell.total;
        let stay = worth(cells[from as usize]);
        let (mut to, mut best) = (from, stay);
        let bar = stay + EPS;
        for c in met.drain(..) {
            let gain = worth(cells[c as usize]);
            cells[c as usize].into = UNMET;
            if c != from && gain > bar {
                better.push((c, gain));
            }
        }
        if better.len() > 1 {
            better.sort_unstable_by_key(|&(c, _)| c);
        }
        for (c, gain) in better.drain(..) {
            if gain > best + EPS {
                (to, best) = (c, gain);
            }
        }
        // Alone, a node is worth 0.
        if size[from as usize] > 0 && best < -EPS {
            to = empty.pop().expect("a community of two leaves one empty");
            best = 0.0;
        } else if to != from && size[from as usize] == 0 {
            empty.push(from);
        }
        cells[to as usize].total += mu;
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
///
/// A part never leaves its community, so the communities are refined in
/// parallel, each on its own and in the same order whatever the thread count.
fn refine<W: Weight>(
    graph: &Graph,
    ws: &[W],
    mass: &[f64],
    scale: f64,
    seed: u64,
    comm: &[u32],
    groups: &Groups,
) -> (Vec<u32>, usize) {
    // The places of each community's members in the order they are visited.
    let mut next = groups.start.clone();
    let mut visits = vec![0u32; comm.len()];
    for u in shuffled_order(comm.len(), seed) {
        let next = &mut next[comm[u as usize] as usize];
        visits[*next] = groups.place[u as usize];
        *next += 1;
    }
    drop(next);
    groups.divide(comm, |scratch: &mut Refining, id, own, founder| {
        let of = Community {
            id,
            members: &groups.members[own.clone()],
            visits: &visits[own],
            comm,
            place: &groups.place,
        };
        scratch.refine(graph, ws, mass, scale, of, founder)
    })
}

/// The communities of a level, each one's members side by side.
struct Groups {
    /// Community `c` has `members[start[c]..start[c + 1]]`, ascending.
    start: Vec<usize>,
    members: Vec<u32>,
    /// Each node's place among the members of its own.
    place: Vec<u32>,
}

impl Groups {
    /// Of the communities `comm` (`0..c`).
    fn of(comm: &[u32], c: usize) -> Groups {
        let mut start = vec![0usize; c + 1];
        for &cu in comm {
            start[cu as usize + 1] += 1;
        }
        for i in 0..c {
            start[i + 1] += start[i];
        }
        let mut met = vec![0u32; c];
        let (mut members, mut place) = (vec![0u32; comm.len()], vec![0u32; comm.len()]);
        for (u, &cu) in comm.iter().enumerate() {
            let at = &mut met[cu as usize];
            members[start[cu as usize] + *at as usize] = u as u32;
            place[u] = *at;
            *at += 1;
        }
        Groups {
            start,
            members,
            place,
        }
    }

    /// Divide every community into parts, in parallel: `divide` is given a
    /// community, its range of `members`, and for each of them the place of the
    /// member that founded its part to fill in, and returns how many parts there
    /// are. The part of each node (contiguous), and their number.
    fn divide<S: Default + Send>(
        &self,
        comm: &[u32],
        divide: impl Fn(&mut S, u32, Range<usize>, &mut [u32]) -> usize + Sync,
    ) -> (Vec<u32>, usize) {
        let bounds = node_blocks(&self.start, 8 * current_num_threads());
        let blocks: Vec<(usize, usize)> = bounds.windows(2).map(|b| (b[0], b[1])).collect();
        let cuts: Vec<usize> = bounds.iter().map(|&b| self.start[b]).collect();
        let mut founder = vec![0u32; comm.len()];
        let parts: Vec<usize> = split_at_bounds(&mut founder, &cuts)
            .into_par_iter()
            .zip(blocks.par_iter())
            .map_init(S::default, |scratch, (mut founder, &(lo, hi))| {
                let mut parts = 0;
                for c in lo..hi {
                    let own = self.start[c]..self.start[c + 1];
                    let (mine, rest) = founder.split_at_mut(own.len());
                    founder = rest;
                    parts += match mine {
                        [one] => {
                            *one = 0;
                            1
                        }
                        _ => divide(scratch, c as u32, own, mine),
                    };
                }
                parts
            })
            .collect();
        let part: Vec<u32> = (0..comm.len())
            .into_par_iter()
            .map(|u| {
                let first = self.start[comm[u] as usize];
                self.members[first + founder[first + self.place[u] as usize] as usize]
            })
            .collect();
        (renumber(&part), parts.into_iter().sum())
    }
}

/// The connected pieces of the communities `comm`: a piece per node
/// (contiguous, by first appearance), and their number. The communities
/// themselves when each is connected.
fn pieces<W: Weight>(graph: &Graph, ws: &[W], comm: &[u32], groups: &Groups) -> (Vec<u32>, usize) {
    groups.divide(comm, |stack: &mut Vec<u32>, id, own, founder| {
        const NONE: u32 = u32::MAX;
        let members = &groups.members[own];
        founder.fill(NONE);
        let mut found = 0;
        for s in 0..members.len() {
            if founder[s] != NONE {
                continue;
            }
            found += 1;
            founder[s] = s as u32;
            stack.push(members[s]);
            while let Some(u) = stack.pop() {
                let nbrs = graph.neighbors(ws, u).0;
                for (i, &v) in nbrs.iter().enumerate() {
                    if let Some(&ahead) = nbrs.get(i + PREFETCH) {
                        prefetch(comm, ahead as usize);
                    }
                    if comm[v as usize] == id {
                        let at = &mut founder[groups.place[v as usize] as usize];
                        if *at == NONE {
                            *at = s as u32;
                            stack.push(v);
                        }
                    }
                }
            }
        }
        found
    })
}

/// One community for [`Refining::refine`]: its nodes, ascending, and the order
/// to visit them in, as places among them.
struct Community<'a> {
    id: u32,
    members: &'a [u32],
    visits: &'a [u32],
    /// Every node's community, and its place among the members of that.
    comm: &'a [u32],
    place: &'a [u32],
}

/// A part of the community being refined, under its founder's place.
#[derive(Clone, Copy)]
struct Part {
    /// The weight from the visited node, as in [`Cell`].
    into: f64,
    mass: f64,
    /// The weight to the rest of the community.
    out: f64,
    size: u32,
}

/// A worker's scratch for [`refine`].
#[derive(Default)]
struct Refining {
    parts: Vec<Part>,
    met: Vec<u32>,
}

impl Refining {
    /// Refine one community: `founder` becomes each member's part, and the
    /// result is how many there are.
    fn refine<W: Weight>(
        &mut self,
        graph: &Graph,
        ws: &[W],
        mass: &[f64],
        scale: f64,
        of: Community,
        founder: &mut [u32],
    ) -> usize {
        let Refining { parts, met } = self;
        let Community { comm, place, .. } = of;
        let inside = |u: u32| {
            let (nbrs, wts) = graph.neighbors(ws, u);
            nbrs.iter()
                .zip(wts)
                .enumerate()
                .filter_map(move |(i, (&v, &w))| {
                    if let Some(&ahead) = nbrs.get(i + PREFETCH) {
                        prefetch(comm, ahead as usize);
                    }
                    (comm[v as usize] == of.id).then_some((v, w.get()))
                })
        };
        let mut all = 0.0;
        parts.clear();
        for (i, &u) in of.members.iter().enumerate() {
            founder[i] = i as u32;
            all += mass[u as usize];
            parts.push(Part {
                into: UNMET,
                mass: mass[u as usize],
                out: inside(u).map(|(_, w)| w).sum(),
                size: 1,
            });
        }
        let connected = |p: &Part| p.out > 0.0 && p.out + EPS >= scale * p.mass * (all - p.mass);
        let mut left = of.members.len();
        for &own in of.visits {
            // A node's part is alone until another joins it.
            let me = parts[own as usize];
            if founder[own as usize] != own || me.size != 1 || !connected(&me) {
                continue;
            }
            for (v, w) in inside(of.members[own as usize]) {
                let p = founder[place[v as usize] as usize];
                tally(&mut parts[p as usize].into, met, p, w);
            }
            met.sort_unstable();
            let (mut to, mut best) = (own, 0.0f64);
            for &p in met.iter() {
                let part = &parts[p as usize];
                let gain = part.into - scale * me.mass * part.mass;
                if gain > best + EPS && connected(part) {
                    (to, best) = (p, gain);
                }
            }
            if to != own {
                let part = &mut parts[to as usize];
                part.out += me.out - 2.0 * part.into;
                part.mass += me.mass;
                part.size += 1;
                founder[own as usize] = to;
                left -= 1;
            }
            for p in met.drain(..) {
                parts[p as usize].into = UNMET;
            }
        }
        left
    }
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
    /// rows (not `pieces`, which the kernel itself uses).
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
        let split = |comm: &[u32], c| by_weights!(&g.weights, ws => pieces(&g, ws, comm, &Groups::of(comm, c)));
        assert_eq!(split(&[0, 0, 0, 0, 0], 1), (vec![0, 0, 0, 1, 1], 2));
        assert_eq!(split(&[0, 1, 0, 1, 1], 2), (vec![0, 1, 2, 3, 3], 4));
    }
}
