//! Influence maximization: the seeds that spread furthest under independent
//! cascade (Kempe, Kleinberg and Tardos 2003; URSA-198), by CELF (Leskovec et
//! al. 2007).
//!
//! The spread of a set is its mean over `runs` samples of the graph's live
//! edges, drawn once, the very ones [`super::cascade`] draws for the seed:
//! what a set reaches in a sample is what is reachable from it there. So the
//! spread is a coverage function, exactly submodular on the samples and not
//! only in expectation: a node's gain only falls as seeds are added. CELF
//! rests on that. It keeps each node's last known gain as a bound, and at each
//! round measures again only the nodes whose bound is above the best measured,
//! to pick exactly the node that measuring all of them would. Ties go to the
//! node first in the graph's own order.
//!
//! The first round needs every node's gain, the number of nodes it reaches in
//! each sample. Undirected, that is the size of its component. Directed, a
//! sample is cut into its strongly connected components, whose nodes reach the
//! same, and these are read each after those it has edges to. One whose edges
//! all lead to one other reaches that one's nodes and its own. The largest is
//! searched from once, and shared: a node that reaches it reaches all it does,
//! and only the rest is searched for. So a search per component is left only
//! where paths part outside of what the largest reaches ([`Sample`]). A later
//! round does the same over what is left, when too many bounds are out of date
//! to measure one by one ([`MEASURE_ALL_SHARE`]).
//!
//! The samples' edges are drawn again when read, not kept; what the seeds
//! chosen so far reach is, a bit per sample and node. The samples go in blocks
//! as [`super::cascade`]'s runs do, a word per node.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use super::draws::{first_lanes, lanes_of, Keys, LANES};
use super::generate::{room, OutOfMemory};
use super::spread::{block_keys, Block, Chance, Drawn, Links, Pool};
use crate::parallel::*;
use crate::topology::{Direction, EdgeMask, Topology};

/// Once a round has measured one in this many of the nodes one by one, it
/// measures them all in one pass, whose searches are shared. That is every
/// time the seed before took a giant component most bounds still count.
const MEASURE_ALL_SHARE: usize = 1024;

/// And never before this many...
const MEASURE_ONE_BY_ONE: usize = 64;

/// ...unless those have reached one in this many of the nodes of all the
/// samples together, which takes about as long as the pass.
const MEASURE_ALL_REACHED: u64 = 8;

/// The first round starts from one node only where that reaches at least one in
/// this many of all the nodes in every sample.
const HUB_SHARE: u64 = 256;

/// The nodes chosen, best first, and what each adds.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InfluentialNodes {
    pub node: Vec<u32>,
    /// The nodes, summed over the runs, that this one reaches and those before
    /// it do not, itself included.
    pub gain: Vec<u64>,
}

/// Samples whose edges are drawn in one pass over the graph's: fewer than a
/// block, as the edges drawn are kept until each is read.
const DRAWN_TOGETHER: usize = 8;

/// And together no more edges than about this many.
const DRAWN_EDGES: f64 = (1 << 22) as f64;

/// The live edges of a sample. Only nodes with one are in it: those with an
/// edge from them, the *sources*, then the others, the *ends*.
#[derive(Default)]
struct Sample {
    /// The sources, in order.
    source: Vec<u32>,
    /// Where the edges of each source end in `to`.
    until: Vec<u32>,
    /// The nodes the edges lead to; numbered as here once [`Self::number`] has
    /// run, the sources first.
    to: Vec<u32>,
}

impl Sample {
    fn clear(&mut self) {
        self.source.clear();
        self.until.clear();
        self.to.clear();
    }

    #[inline(always)]
    fn edges(&self, u: u32) -> std::ops::Range<usize> {
        let u = u as usize;
        let from = if u == 0 {
            0
        } else {
            self.until[u - 1] as usize
        };
        from..self.until[u] as usize
    }
}

/// No component yet.
const NONE: u32 = u32::MAX;

/// What is known of a component of a sample.
#[derive(Clone, Copy, Default)]
struct Reach {
    /// The nodes it reaches, or if it reaches the hub, those the hub does not.
    count: u64,
    /// Whether it reaches the hub.
    hub: bool,
    /// Whether some of `count` are nodes the hub reaches.
    shared: bool,
}

/// The scratch to measure a sample with, and the gains it adds up.
struct Measure {
    gain: Vec<u64>,
    samples: Vec<Sample>,
    drawn: Drawn,
    /// Undirected, the forest of the nodes joined; directed, each node's
    /// number in the sample plus one. 0 for a node of no live edge.
    of: Vec<u32>,
    ends: Vec<u32>,
    into: Vec<u32>,
    component: Vec<u32>,
    /// The sources by component, and where each component's end.
    members: Vec<u32>,
    member_until: Vec<u32>,
    order: Vec<u32>,
    low: Vec<u32>,
    next: Vec<u32>,
    stack: Vec<u32>,
    path: Vec<u32>,
    from_hub: Vec<bool>,
    reach: Vec<Reach>,
    /// The number of the last search that visited each node.
    visited: Vec<u32>,
    queue: Vec<u32>,
}

/// Fills `v` with `len` times `x`.
fn reset<T: Clone>(v: &mut Vec<T>, len: usize, x: T) {
    v.clear();
    v.resize(len, x);
}

impl Measure {
    fn new(n: usize) -> Measure {
        Measure {
            gain: vec![0; n],
            samples: (0..DRAWN_TOGETHER).map(|_| Sample::default()).collect(),
            drawn: Drawn::new(),
            of: vec![0; n],
            ends: Vec::new(),
            into: Vec::new(),
            component: Vec::new(),
            members: Vec::new(),
            member_until: Vec::new(),
            order: Vec::new(),
            low: Vec::new(),
            next: Vec::new(),
            stack: Vec::new(),
            path: Vec::new(),
            from_hub: Vec::new(),
            reach: Vec::new(),
            visited: Vec::new(),
            queue: Vec::new(),
        }
    }

    /// Adds to each node's gain the number of nodes it reaches in the samples
    /// of `lanes` (at most [`DRAWN_TOGETHER`], next to each other) that are
    /// not in `covered`, which holds all its nodes reach. `links` has each
    /// live edge once.
    fn add_gains(
        &mut self,
        links: &Links,
        keys: &Keys,
        lanes: u64,
        covered: &[u64],
        undirected: bool,
    ) {
        let first = lanes.trailing_zeros() as usize;
        let mut samples = std::mem::take(&mut self.samples);
        samples.iter_mut().for_each(Sample::clear);
        for u in 0..covered.len() {
            // Itself.
            let wanted = lanes & !covered[u];
            self.gain[u] += u64::from(wanted.count_ones());
            if wanted == 0 {
                continue;
            }
            let mut any = 0;
            let drawn = &mut self.drawn;
            links.live(
                (keys, wanted),
                u as u32,
                covered,
                drawn,
                |covered, v, live| {
                    let live = live & !covered[v as usize];
                    any |= live;
                    lanes_of(live).for_each(|lane| samples[lane - first].to.push(v));
                },
            );
            for lane in lanes_of(any) {
                let sample = &mut samples[lane - first];
                sample.source.push(u as u32);
                sample.until.push(sample.to.len() as u32);
            }
        }
        for sample in samples.iter_mut().filter(|s| !s.source.is_empty()) {
            match undirected {
                true => self.add_components(sample),
                false => self.add_reached(sample),
            }
        }
        self.samples = samples;
    }

    /// [`Self::add_gains`] past a node itself, for one undirected sample: the
    /// sizes of the components, by union-find.
    fn add_components(&mut self, sample: &Sample) {
        let Measure {
            gain,
            of,
            ends,
            next: size,
            ..
        } = self;
        ends.clear();
        size.clear();
        // `of`: the parent, plus one; its own at a root.
        fn root(of: &mut [u32], mut v: u32) -> u32 {
            loop {
                let up = of[v as usize] - 1;
                if up == v {
                    return v;
                }
                let above = of[up as usize];
                of[v as usize] = above;
                v = above - 1;
            }
        }
        for &u in sample.source.iter().chain(&sample.to) {
            if of[u as usize] == 0 {
                of[u as usize] = u + 1;
                ends.push(u);
            }
        }
        for (i, &u) in sample.source.iter().enumerate() {
            let mut a = root(of, u);
            for &v in &sample.to[sample.edges(i as u32)] {
                let b = root(of, v);
                // The smaller number above: the graph's first nodes are often
                // its best connected.
                let (up, down) = (a.min(b), a.max(b));
                of[down as usize] = up + 1;
                a = up;
            }
        }
        // Each node's root, then the roots' sizes, in the order of `ends`.
        for &v in ends.iter() {
            size.push(root(of, v));
        }
        for &v in ends.iter() {
            of[v as usize] = 0;
        }
        for &r in size.iter() {
            of[r as usize] += 1;
        }
        for (&v, &r) in ends.iter().zip(size.iter()) {
            gain[v as usize] += u64::from(of[r as usize] - 1);
        }
        for &r in size.iter() {
            of[r as usize] = 0;
        }
    }

    /// Numbers the sample's nodes: `sample.to` and `ends`. `into` counts the
    /// edges to each source.
    fn number(&mut self, sample: &mut Sample) {
        let Measure { of, ends, into, .. } = self;
        let sources = sample.source.len() as u32;
        ends.clear();
        reset(into, sources as usize, 0);
        for (i, &u) in sample.source.iter().enumerate() {
            of[u as usize] = i as u32 + 1;
        }
        for to in &mut sample.to {
            let number = &mut of[*to as usize];
            if *number == 0 {
                ends.push(*to);
                *number = sources + ends.len() as u32;
            }
            *to = *number - 1;
            if *to < sources {
                into[*to as usize] += 1;
            }
        }
        for &v in sample.source.iter().chain(&*ends) {
            of[v as usize] = 0;
        }
    }

    /// The strongly connected components of the sources (Tarjan 1972), each
    /// after those it has edges to.
    fn components(&mut self, sample: &Sample) {
        let sources = sample.source.len();
        let Measure {
            component,
            members,
            member_until,
            order,
            low,
            next,
            stack,
            path,
            ..
        } = self;
        reset(component, sources, NONE);
        // `order`: when the search came to the source, 0 before; `NONE` once
        // its component is known, which lowers no `low`.
        reset(order, sources, 0);
        reset(low, sources, 0);
        next.clear();
        next.extend((0..sources as u32).map(|u| sample.edges(u).start as u32));
        members.clear();
        member_until.clear();
        let mut met = 0;
        for start in 0..sources as u32 {
            if order[start as usize] != 0 {
                continue;
            }
            let mut enter = Some(start);
            loop {
                if let Some(u) = enter.take() {
                    met += 1;
                    order[u as usize] = met;
                    low[u as usize] = met;
                    stack.push(u);
                    path.push(u);
                }
                let Some(&u) = path.last() else {
                    break;
                };
                let i = u as usize;
                let mut lowest = low[i];
                let mut at = next[i];
                while at < sample.until[i] {
                    let v = sample.to[at as usize] as usize;
                    at += 1;
                    if v >= sources {
                        continue;
                    }
                    if order[v] == 0 {
                        enter = Some(v as u32);
                        break;
                    }
                    lowest = lowest.min(order[v]);
                }
                (low[i], next[i]) = (lowest, at);
                if enter.is_some() {
                    continue;
                }
                path.pop();
                if lowest == order[i] {
                    let number = member_until.len() as u32;
                    while let Some(v) = stack.pop() {
                        component[v as usize] = number;
                        order[v as usize] = NONE;
                        members.push(v);
                        if v == u {
                            break;
                        }
                    }
                    member_until.push(members.len() as u32);
                } else if let Some(&above) = path.last() {
                    let above = &mut low[above as usize];
                    *above = lowest.min(*above);
                }
            }
        }
    }

    fn members(&self, c: usize) -> std::ops::Range<usize> {
        let from = if c == 0 { 0 } else { self.member_until[c - 1] };
        from as usize..self.member_until[c] as usize
    }

    /// How many nodes the sources `members[from]` reach, past none the hub
    /// does if `skip`; and whether the hub reaches one of them. The nodes
    /// found are left in `queue`.
    fn search(
        &mut self,
        sample: &Sample,
        from: std::ops::Range<usize>,
        skip: bool,
        now: u32,
    ) -> (u64, bool) {
        let Measure {
            members,
            from_hub,
            visited,
            queue,
            ..
        } = self;
        let sources = sample.source.len();
        queue.clear();
        queue.extend_from_slice(&members[from]);
        for &u in queue.iter() {
            visited[u as usize] = now;
        }
        let (mut head, mut shared) = (0, false);
        while head < queue.len() {
            let u = queue[head];
            head += 1;
            if u as usize >= sources {
                continue;
            }
            for &v in &sample.to[sample.edges(u)] {
                if visited[v as usize] != now {
                    let theirs = from_hub[v as usize];
                    if !(skip && theirs) {
                        visited[v as usize] = now;
                        shared |= theirs;
                        queue.push(v);
                    }
                }
            }
        }
        (queue.len() as u64, shared)
    }

    /// [`Self::add_gains`] past a node itself, for one directed sample.
    fn add_reached(&mut self, sample: &mut Sample) {
        self.number(sample);
        self.components(sample);
        let (sources, nodes) = (sample.source.len(), sample.source.len() + self.ends.len());
        let count = self.member_until.len();
        // The best connected: by its edges in times its edges out.
        let hub = (0..count)
            .max_by_key(|&c| {
                let (mut out, mut into) = (1, 1);
                for &u in &self.members[self.members(c)] {
                    out += sample.edges(u).len() as u64;
                    into += u64::from(self.into[u as usize]);
                }
                out * into
            })
            .expect("a source");
        reset(&mut self.visited, nodes, 0);
        reset(&mut self.from_hub, nodes, false);
        let mut searches = 1;
        let (beyond, _) = self.search(sample, self.members(hub), false, searches);
        for &v in &self.queue {
            self.from_hub[v as usize] = true;
        }
        self.reach.clear();
        for c in 0..count {
            let mut reach = Reach::default();
            let members = self.members(c);
            if c == hub {
                reach.hub = true;
            } else {
                // The components its edges lead to: the ends are one each.
                let part = |v: u32| match (v as usize).checked_sub(sources) {
                    None => self.component[v as usize] as usize,
                    Some(end) => count + end,
                };
                let of = |part: usize| match part < count {
                    true => self.reach[part],
                    false => Reach {
                        count: 1,
                        hub: false,
                        shared: self.from_hub[part - count + sources],
                    },
                };
                let edges = || {
                    let members = self.members[members.clone()].iter();
                    members.flat_map(|&u| &sample.to[sample.edges(u)])
                };
                reach.hub = edges()
                    .any(|&v| (v as usize) < sources && part(v) != c && self.reach[part(v)].hub);
                // The one part of what it is to count that its edges lead to.
                let (mut one, mut more) = (None, false);
                for &v in edges() {
                    let to = part(v);
                    if to == c || (reach.hub && self.from_hub[v as usize]) || one == Some(to) {
                        continue;
                    }
                    more = one.is_some();
                    one = Some(to);
                    if more {
                        break;
                    }
                }
                let next = one.map_or(Reach::default(), of);
                // What the next counts is what this one is to, unless it has
                // some of the hub's in it.
                if more || (reach.hub && !next.hub && next.shared) {
                    searches += 1;
                    let found = self.search(sample, members.clone(), reach.hub, searches);
                    (reach.count, reach.shared) = found;
                } else {
                    reach.count = members.len() as u64 + next.count;
                    reach.shared = next.shared;
                }
            }
            self.reach.push(reach);
            let all = reach.count + if reach.hub { beyond } else { 0 };
            for &u in &self.members[members] {
                self.gain[sample.source[u as usize] as usize] += all - 1;
            }
        }
    }
}

/// The `k` nodes with the largest expected spread together, chosen greedily:
/// each the one that adds the most to those before it, over `runs` samples
/// (see the module docs). Only a node `keep` holds for is chosen; there are
/// fewer than `k` when it holds for fewer. An error if the record of what is
/// reached, a bit per run and node, does not fit in memory.
#[allow(clippy::too_many_arguments)]
pub fn influence_maximization(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    keep: impl Fn(u32) -> bool,
    chance: Chance,
    k: u32,
    direction: Direction,
    runs: u32,
    seed: Option<u64>,
) -> Result<InfluentialNodes, OutOfMemory> {
    let one_by_one = (topo.n_nodes() / MEASURE_ALL_SHARE).max(MEASURE_ONE_BY_ONE);
    lazy_greedy(
        topo,
        mask,
        keep,
        chance,
        k,
        direction,
        runs,
        seed,
        (HUB_SHARE, one_by_one),
    )
}

/// [`influence_maximization`], where the first round starts from a hub if it
/// reaches one in `share` of the nodes, and a round that has measured `most`
/// nodes one by one goes on to measure them all in one pass.
#[allow(clippy::too_many_arguments)]
fn lazy_greedy(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    keep: impl Fn(u32) -> bool,
    chance: Chance,
    k: u32,
    direction: Direction,
    runs: u32,
    seed: Option<u64>,
    (share, most): (u64, usize),
) -> Result<InfluentialNodes, OutOfMemory> {
    let n = topo.n_nodes();
    let mut chosen = InfluentialNodes::default();
    if n == 0 || k == 0 {
        return Ok(chosen);
    }
    let samples = Samples::new(topo, mask, chance, direction, runs, seed);
    let size = samples.blocks.len() as u64 * n as u64;
    let mut covered: Vec<u64> = room(size)?;
    covered.resize(size as usize, 0);
    // Every node's gain when `seeds` seeds were chosen, a bound on it from then
    // on; or only a bound even then, if `seeds` is `BOUND`. The largest first,
    // then the first in the graph's order.
    type Heap = BinaryHeap<(u64, Reverse<u32>, usize)>;
    const BOUND: usize = usize::MAX;
    let heap = |gain: &dyn Fn(usize) -> (u64, usize)| -> Heap {
        let entry = |v: u32| {
            let (gain, seeds) = gain(v as usize);
            (gain, Reverse(topo.original_id(v)), seeds)
        };
        (0..n as u32).filter(|&v| keep(v)).map(entry).collect()
    };
    let mut taken = vec![false; n];
    let mut bounds = None;
    if let Some(hub) = samples.cover_hub(&mut covered, share) {
        let beyond = samples.measure(&covered);
        let first = heap(&|v| {
            let gain = beyond[v] + hub.gain[v] + hub.rest;
            (gain, if hub.is_exact(v) { 0 } else { BOUND })
        });
        if let Some(&(gain, Reverse(id), 0)) = first.peek() {
            let v = topo.node_of_original(id);
            taken[v as usize] = true;
            chosen.node.push(v);
            chosen.gain.push(gain);
            let mut missed = 0;
            if k > 1 {
                missed = samples.cover_instead(&mut covered, v, &hub);
            }
            // Where it reaches the hub it reaches all the hub does, so what a
            // node reaches past that bounds what it adds.
            bounds = Some(heap(&|v| (beyond[v] + missed, BOUND)));
        }
    }
    let mut heap_now = bounds.unwrap_or_else(|| {
        covered.fill(0);
        let gain = samples.measure(&covered);
        heap(&|v| (gain[v], 0))
    });
    // Nodes measured one by one since the last was chosen.
    let mut one_by_one = 0;
    // What they add, which is what it takes to measure them.
    let mut reached = 0;
    let enough = u64::from(runs) * n as u64 / MEASURE_ALL_REACHED;
    while chosen.node.len() < k as usize {
        let Some((gain, Reverse(id), seeds)) = heap_now.pop() else {
            break;
        };
        let v = topo.node_of_original(id);
        if taken[v as usize] {
            continue;
        }
        if seeds == chosen.node.len() {
            taken[v as usize] = true;
            chosen.node.push(v);
            chosen.gain.push(gain);
            (one_by_one, reached) = (0, 0);
            if chosen.node.len() < k as usize {
                samples.add(&mut covered, v, true);
            }
            continue;
        }
        if one_by_one >= most || (reached > enough && most < usize::MAX) {
            let gain = samples.measure(&covered);
            heap_now = heap(&|v| (gain[v], chosen.node.len()));
            (one_by_one, reached) = (0, 0);
            continue;
        }
        one_by_one += 1;
        let gain = samples.add(&mut covered, v, false);
        reached += gain;
        heap_now.push((gain, Reverse(id), chosen.node.len()));
    }
    Ok(chosen)
}

/// The samples, and the scratch to read them with. What seeds reach in them
/// is `covered`, a word per block and node.
struct Samples<'a> {
    topo: &'a Topology,
    mask: Option<&'a EdgeMask>,
    chance: Chance<'a>,
    direction: Direction,
    links: Links<'a>,
    /// The lanes and the keys of each block.
    blocks: Vec<(u64, Keys)>,
    measures: Pool<Measure>,
    searches: Pool<Search>,
}

/// The scratch of a cascade.
struct Search {
    block: Block,
    added: Vec<(u32, u64)>,
    /// What a cascade that starts with nothing covered reaches; else empty.
    seen: Vec<u64>,
}

/// What one node, the hub, tells of what the others reach ([`Samples::cover_hub`]).
struct Hub {
    /// By node, over the samples it reaches the hub in: how many nodes reach
    /// the hub and are reached from it.
    gain: Vec<u64>,
    /// In how many samples each node reaches the hub, and how many there are.
    reach_it: Vec<u32>,
    runs: u32,
    /// Over all samples, the nodes the hub reaches that do not reach it.
    rest: u64,
}

impl Hub {
    /// Whether `gain`, `rest` and what the node reaches past the hub's nodes
    /// add up to what it reaches. Else they bound it: a node that does not
    /// reach the hub reaches none that does.
    fn is_exact(&self, v: usize) -> bool {
        self.reach_it[v] == self.runs || self.rest == 0
    }
}

impl<'a> Samples<'a> {
    fn new(
        topo: &'a Topology,
        mask: Option<&'a EdgeMask>,
        chance: Chance<'a>,
        direction: Direction,
        runs: u32,
        seed: Option<u64>,
    ) -> Samples<'a> {
        let blocks = (0..runs.div_ceil(LANES as u32))
            .map(|b| b * LANES as u32..runs.min((b + 1) * LANES as u32))
            .map(|runs| (first_lanes(runs.len()), block_keys(seed, runs)))
            .collect();
        Samples {
            topo,
            mask,
            chance,
            direction,
            links: Links::new(topo, mask, chance, direction),
            blocks,
            measures: Pool::new(),
            searches: Pool::new(),
        }
    }

    /// How many nodes each node reaches that are not covered, over all the
    /// samples.
    fn measure(&self, covered: &[u64]) -> Vec<u64> {
        let n = self.topo.n_nodes();
        let undirected = self.direction == Direction::Both;
        let once = self.links.once();
        let together = (DRAWN_EDGES / once.expected_live()).clamp(1.0, DRAWN_TOGETHER as f64);
        let together = together as usize;
        let parts: Vec<(usize, u64)> = (0..self.blocks.len())
            .flat_map(|b| {
                let firsts = (0..LANES).step_by(together);
                firsts.map(move |lane| (b, first_lanes(together.min(LANES - lane)) << lane))
            })
            .map(|(b, lanes)| (b, lanes & self.blocks[b].0))
            .filter(|&(_, lanes)| lanes != 0)
            .collect();
        parts.par_iter().for_each(|&(b, lanes)| {
            self.measures.with(
                || Measure::new(n),
                |m| {
                    let covered = &covered[b * n..(b + 1) * n];
                    m.add_gains(&once, &self.blocks[b].1, lanes, covered, undirected);
                },
            );
        });
        let mut gain = vec![0u64; n];
        self.measures.each(|m| {
            for (sum, x) in gain.iter_mut().zip(&mut m.gain) {
                *sum += std::mem::take(x);
            }
        });
        gain
    }

    /// Covers what `v` reaches in place of what the hub does. Returns how many
    /// nodes the hub reaches in the samples `v` may not reach it in.
    fn cover_instead(&self, covered: &mut [u64], v: u32, hub: &Hub) -> u64 {
        let mut missed = 0;
        if hub.reach_it[v as usize] < hub.runs {
            let blocks = covered.par_chunks_mut(self.topo.n_nodes());
            missed = blocks
                .zip(&self.blocks)
                .map(|(covered, (lanes, _))| {
                    let without = lanes & !covered[v as usize];
                    let mut missed = 0;
                    if without != 0 {
                        for covered in covered {
                            missed += u64::from((*covered & without).count_ones());
                            *covered &= !without;
                        }
                    }
                    missed
                })
                .sum();
        }
        self.add(covered, v, true);
        missed
    }

    fn search<R>(&self, f: impl FnOnce(&mut Search) -> R) -> R {
        let n = self.topo.n_nodes();
        let new = || Search {
            block: Block::new(n),
            added: Vec::new(),
            seen: Vec::new(),
        };
        self.searches.with(new, f)
    }

    /// How many nodes `v` adds to those covered, over all the samples; they
    /// are covered after if `keep`.
    fn add(&self, covered: &mut [u64], v: u32, keep: bool) -> u64 {
        let covered = covered.par_chunks_mut(self.topo.n_nodes());
        covered
            .zip(&self.blocks)
            .map(|(covered, (lanes, keys))| {
                if lanes & !covered[v as usize] == 0 {
                    return 0;
                }
                self.search(|Search { block, added, .. }| {
                    let mut count = 0;
                    block.run(&self.links, keys, *lanes, &[v], covered, |_, w, lanes| {
                        count += u64::from(lanes.count_ones());
                        if !keep {
                            added.push((w, lanes));
                        }
                    });
                    for (w, lanes) in added.drain(..) {
                        covered[w as usize] &= !lanes;
                    }
                    count
                })
            })
            .sum()
    }

    /// Covers what the best connected node reaches, the hub, and measures the
    /// nodes that reach it by it. `None`, with some of that covered, if it
    /// reaches fewer than one in `share` of the nodes in some sample: it is
    /// then not in the part that most reach together, and tells little.
    fn cover_hub(&self, covered: &mut [u64], share: u64) -> Option<Hub> {
        let n = self.topo.n_nodes();
        let (out, into) = (self.topo.out(), self.topo.incoming());
        let both = |v: u32| (out.degree(v) as u64 + 1) * (into.degree(v) as u64 + 1);
        let hub = (0..n as u32).max_by_key(|&v| (both(v), Reverse(v)))?;
        // How many nodes it reaches in each lane.
        let reached: Vec<[u64; LANES]> = covered
            .par_chunks_mut(n)
            .zip(&self.blocks)
            .map(|(covered, (lanes, keys))| {
                let mut count = [0; LANES];
                self.search(|s| {
                    let links = &self.links;
                    s.block
                        .run(links, keys, *lanes, &[hub], covered, |_, _, lanes| {
                            lanes_of(lanes).for_each(|lane| count[lane] += 1);
                        });
                });
                count
            })
            .collect();
        let runs: u32 = self.blocks.iter().map(|b| b.0.count_ones()).sum();
        let mut few = reached
            .iter()
            .zip(&self.blocks)
            .flat_map(|(count, (lanes, _))| {
                lanes_of(*lanes).filter(|&lane| count[lane] < n as u64 / share)
            });
        if few.next().is_some() {
            return None;
        }
        let back = match self.direction {
            Direction::Out => Direction::In,
            Direction::In => Direction::Out,
            Direction::Both => Direction::Both,
        };
        let back = Links::new(self.topo, self.mask, self.chance, back);
        let sums = Pool::new();
        let none = || Hub {
            gain: vec![0; n],
            reach_it: vec![0; n],
            runs,
            rest: 0,
        };
        let blocks = covered.par_chunks(n).zip(&self.blocks).zip(&reached);
        blocks.for_each(|((covered, (lanes, keys)), reached)| {
            let add = |s: &mut Search, sums: &mut Hub| {
                let mut of = |v: u32, lanes_in: u64, mutual: &[u64; LANES], total: u64| {
                    sums.reach_it[v as usize] += lanes_in.count_ones();
                    sums.gain[v as usize] += match lanes_in == *lanes {
                        true => total,
                        false => lanes_of(lanes_in).map(|lane| mutual[lane]).sum(),
                    };
                };
                let total: u64 = reached.iter().sum();
                if self.direction == Direction::Both {
                    let nodes = covered.iter().enumerate().filter(|(_, &lanes)| lanes != 0);
                    nodes.for_each(|(v, &lanes)| of(v as u32, lanes, reached, total));
                    return;
                }
                let mut mutual = [0; LANES];
                s.seen.resize(n, 0);
                let (added, seen) = (&mut s.added, &mut s.seen);
                s.block
                    .run(&back, keys, *lanes, &[hub], seen, |_, v, lanes| {
                        added.push((v, lanes));
                        lanes_of(lanes & covered[v as usize]).for_each(|lane| mutual[lane] += 1);
                    });
                let both: u64 = mutual.iter().sum();
                // Listed again for each step it was reached at.
                for (v, _) in added.drain(..) {
                    of(v, std::mem::take(&mut seen[v as usize]), &mutual, both);
                }
                sums.rest += total - both;
            };
            self.search(|s| sums.with(none, |sums| add(s, sums)));
        });
        self.searches.each(|s| s.seen = Vec::new());
        let mut parts = sums.into_all().into_iter();
        let mut hub = parts.next()?;
        for part in parts {
            hub.rest += part.rest;
            for (sum, x) in hub.gain.iter_mut().zip(part.gain) {
                *sum += x;
            }
            for (sum, x) in hub.reach_it.iter_mut().zip(part.reach_it) {
                *sum += x;
            }
        }
        Some(hub)
    }
}
#[cfg(test)]
mod tests {
    use super::super::rng::SplitMix64;
    use super::super::spread::cascade_sizes;
    use super::*;

    const DIRECTIONS: [Direction; 3] = [Direction::Out, Direction::In, Direction::Both];

    fn random(n: u32, m: usize, seed: u64) -> Topology {
        let mut rng = SplitMix64::stream(seed, 0);
        let mut ends =
            || -> Vec<u32> { (0..m).map(|_| rng.below_u64(u64::from(n)) as u32).collect() };
        Topology::build(n as usize, ends(), ends())
    }

    /// Greedy with every node measured in every round, by whole cascades.
    fn plain_greedy(
        t: &Topology,
        mask: Option<&EdgeMask>,
        chance: Chance,
        k: usize,
        dir: Direction,
        runs: u32,
    ) -> InfluentialNodes {
        let mut chosen = InfluentialNodes::default();
        let mut before = 0;
        while chosen.node.len() < k {
            let spread = |v: u32| -> u64 {
                let mut seeds = chosen.node.clone();
                seeds.push(v);
                let sizes = cascade_sizes(t, mask, chance, &seeds, dir, runs, Some(3));
                sizes.iter().map(|&s| u64::from(s)).sum()
            };
            let (best, Reverse(v)) = (0..t.n_nodes() as u32)
                .filter(|v| !chosen.node.contains(v))
                .map(|v| (spread(v), Reverse(v)))
                .max()
                .unwrap();
            chosen.node.push(v);
            chosen.gain.push(best - before);
            before = best;
        }
        chosen
    }

    #[test]
    fn lazy_is_plain_greedy() {
        for (n, m, p) in [
            (40, 60, 0.3),
            (40, 200, 0.3),
            (60, 400, 0.05),
            (30, 40, 1.0),
        ] {
            let t = random(n, m, u64::from(n) + m as u64);
            let rows: Vec<f64> = (0..m).map(|e| (e % 10) as f64 / 10.0).collect();
            let keep: Vec<bool> = (0..m).map(|e| e % 5 != 0).collect();
            let mask = EdgeMask::from_bools(&keep);
            for dir in DIRECTIONS {
                for (chance, mask) in [
                    (Chance::Same(p), None),
                    (Chance::Same(p), Some(&mask)),
                    (Chance::PerRow(&rows), None),
                ] {
                    let plain = plain_greedy(&t, mask, chance, 6, dir, 40);
                    // All in one pass every round, never after the first, and
                    // after a few.
                    // From a hub, and not.
                    let mosts = [0, usize::MAX, 3];
                    for most in mosts.iter().flat_map(|&m| [(u64::MAX, m), (1, m)]) {
                        let seed = Some(3);
                        let lazy = lazy_greedy(&t, mask, |_| true, chance, 6, dir, 40, seed, most);
                        let found = lazy.unwrap();
                        assert_eq!(found, plain, "{n} {m} {dir:?} {chance:?} {most:?}");
                    }
                }
            }
        }
    }

    /// Every function that draws, and `voterank`, which counts in parallel.
    #[cfg(feature = "rayon")]
    #[test]
    fn the_thread_count_does_not_matter() {
        use super::super::{cascade, sir, voterank};
        let t = random(2000, 12_000, 1);
        let on = |threads: usize| {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(threads);
            pool.build().unwrap().install(|| {
                assert_eq!(crate::parallel::current_num_threads(), threads);
                DIRECTIONS.map(|dir| {
                    let p = Chance::Same(0.15);
                    let e = sir(&t, None, 0.1, 0.3, &[1, 2], dir, 50, 64, None);
                    (
                        cascade(&t, None, p, &[1, 2], dir, 64, None),
                        cascade_sizes(&t, None, p, &[1, 2], dir, 64, None),
                        (e.infections, e.recoveries),
                        influence_maximization(&t, None, |_| true, p, 8, dir, 64, None),
                        voterank(&t, None, 2000, None, dir),
                    )
                })
            })
        };
        let one = on(1);
        assert_eq!(on(2), one);
        assert_eq!(on(4), one);
    }

    #[test]
    fn all_the_nodes_there_are() {
        let t = Topology::build(4, vec![0, 1], vec![1, 2]);
        let all = |keep: fn(u32) -> bool, k| {
            let p = Chance::Same(1.0);
            influence_maximization(&t, None, keep, p, k, Direction::Out, 2, None).unwrap()
        };
        let every = all(|_| true, 10);
        assert_eq!(every.node, [0, 3, 1, 2]);
        assert_eq!(every.gain, [6, 2, 0, 0]);
        assert_eq!(all(|v| v != 0, 2).node, [1, 3]);
        let none = Topology::build(0, vec![], vec![]);
        let p = Chance::Same(1.0);
        let found = influence_maximization(&none, None, |_| true, p, 3, Direction::Out, 2, None);
        assert_eq!(found, Ok(InfluentialNodes::default()));
    }
}
