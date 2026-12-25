//! Something moving through a network: the independent cascade and the SIR
//! epidemic (URSA-198).
//!
//! **Independent cascade** (Kempe, Kleinberg and Tardos 2003). The seeds are
//! active at step 0. A node that became active at step `t` tries each of its
//! edges once: each succeeds with its probability, and the node at its other
//! end, if not active yet, is active at `t + 1`. Nothing is tried twice, so
//! which edges would succeed can be drawn before the run starts: the nodes a
//! run reaches are those joined to a seed by *live* edges, and their steps the
//! distances along them. That is how it is computed, a breadth-first search,
//! and [`super::influence_maximization`] reads the same live edges.
//!
//! **SIR**, in discrete time and synchronous. In a step each node infected
//! when the step starts tries each of its edges to a node still susceptible,
//! infecting it with probability `beta`; then each of those same nodes
//! recovers with probability `gamma`. A node infected in a step neither
//! infects nor recovers before the next. A recovered node stays so.
//!
//! In both, each edge row is a chance of its own, so two parallel rows of
//! probability `p` are one of `1 - (1 - p)^2`; a self-loop does nothing. With
//! [`Direction::Both`] a row carries from either end.
//!
//! **Determinism.** A run has a stream of random numbers of its own, by the
//! seed and the run's number, and the draw for an edge is the one its row
//! numbers (a node's recovery, the one its original id numbers), not the next
//! in turn. So a run is the same on any thread, in any order of the search
//! and in any layout of the index; and two calls with one seed see the same
//! draws for the edges they share, which compares them (with other seeds, a
//! higher probability, a node left out) with less noise than two independent
//! samples. The runs' totals are added as integers.
//!
//! **Runs go in blocks** of up to [`LANES`], on one thread, a bit each in a
//! word per node ([`Block`]). A node's edges are read once for all the runs
//! of the block it is active in at that step, and a number is drawn only for
//! the runs an edge can change: where one end is active and the other not yet
//! reached. As each draw is numbered by its run and edge, which others are
//! made does not matter.

use std::ops::Deref;
use std::sync::Mutex;

use super::draws::{below, first_lanes, lanes_of, Bound, Cpu, Keys, LANES};
use super::rng::{SplitMix64, DEFAULT_SEED};
use crate::parallel::*;
use crate::topology::{Adjacency, Direction, EdgeMask, Topology};

/// The probability that an edge carries what spreads.
#[derive(Debug, Clone, Copy)]
pub enum Chance<'a> {
    /// The same for every edge, in `[0, 1]`.
    Same(f64),
    /// One per edge row, each in `[0, 1]`.
    PerRow(&'a [f64]),
}

/// The edges something spreads along, and how likely each is to carry it.
pub(super) struct Links<'a> {
    first: &'a Adjacency,
    second: Option<&'a Adjacency>,
    mask: Option<&'a EdgeMask>,
    chance: Chance<'a>,
    /// With how many lanes every draw is made ([`Cpu::draw`]).
    drawn_first: u32,
}

/// [`Links::drawn_first`] where most of what is tried is reached already, and
/// for a probability up to [`RARE`], where few draws are a yes.
const DRAWN_FIRST: (u32, u32) = (4, LANES as u32);
const RARE: f64 = 0.03;

impl<'a> Links<'a> {
    pub(super) fn new(
        topo: &'a Topology,
        mask: Option<&'a EdgeMask>,
        chance: Chance<'a>,
        direction: Direction,
    ) -> Links<'a> {
        if let Chance::PerRow(p) = chance {
            assert_eq!(p.len(), topo.n_edges(), "one probability per edge row");
        }
        let (first, second) = match direction {
            Direction::Out => (topo.out(), None),
            Direction::In => (topo.incoming(), None),
            Direction::Both => (topo.out(), Some(topo.incoming())),
        };
        // Built here, not inside a worker.
        for adj in [Some(first), second].into_iter().flatten() {
            let _ = &adj.edge_ids[..];
        }
        Links {
            first,
            second,
            mask,
            chance,
            drawn_first: match chance {
                Chance::Same(p) if p <= RARE => DRAWN_FIRST.1,
                _ => DRAWN_FIRST.0,
            },
        }
    }

    /// The same links, where an edge is tried again and again.
    fn retried(self) -> Links<'a> {
        Links {
            drawn_first: DRAWN_FIRST.0,
            ..self
        }
    }

    /// Calls `f` with the node at the other end of each of `u`'s edges that is
    /// live in some of `lanes`, and those lanes, at once or in parts. A lane
    /// that `seen` has the node in may be left out.
    #[inline(always)]
    pub(super) fn live<S: Deref<Target = [u64]>>(
        &self,
        (keys, lanes): (&Keys, u64),
        u: u32,
        mut seen: S,
        scratch: &mut Drawn,
        mut f: impl FnMut(&mut S, u32, u64),
    ) {
        let bound = match self.chance {
            Chance::Same(p) => Bound::Same(below(p)),
            Chance::PerRow(p) => Bound::PerRow(p),
        };
        let Drawn { cpu, decoded, live } = scratch;
        for adj in [Some(self.first), self.second].into_iter().flatten() {
            let rows = adj.edge_ids(u);
            if rows.is_empty() {
                continue;
            }
            let targets = adj.neighbors_in(u, decoded);
            cpu.draw(
                keys,
                lanes,
                self.drawn_first,
                targets,
                rows,
                bound,
                &seen,
                live,
            );
            for (k, lanes) in live.drain(..) {
                let k = k as usize;
                if self.mask.is_none_or(|m| m.keep(rows[k])) {
                    f(&mut seen, targets[k], lanes);
                }
            }
        }
    }

    /// The same links with each row once: from the node it leaves alone, where
    /// it carries from either end. For a pass over all of them.
    pub(super) fn once(&self) -> Links<'a> {
        Links {
            second: None,
            drawn_first: DRAWN_FIRST.1,
            ..*self
        }
    }

    /// The live edges there are in a run on average, a row counted from each
    /// end it carries from.
    pub(super) fn expected_live(&self) -> f64 {
        let rows = match self.chance {
            Chance::Same(p) => p * self.first.n_slots() as f64,
            Chance::PerRow(p) => p.iter().sum(),
        };
        rows * if self.second.is_some() { 2.0 } else { 1.0 }
    }
}

/// The scratch of [`Links::live`].
pub(super) struct Drawn {
    cpu: Cpu,
    /// A compressed node's neighbours.
    decoded: Vec<u32>,
    live: Vec<(u32, u64)>,
}

impl Drawn {
    pub(super) fn new() -> Drawn {
        Drawn {
            cpu: Cpu::best(),
            decoded: Vec::new(),
            live: Vec::new(),
        }
    }
}

/// `runs` cut into blocks: the runs of each. As few as keep every thread busy.
pub(super) fn blocks(runs: u32) -> Vec<std::ops::Range<u32>> {
    let threads = current_num_threads() as u32;
    let size = runs.div_ceil(threads).clamp(1, LANES as u32);
    (0..runs.div_ceil(size))
        .map(|b| b * size..runs.min((b + 1) * size))
        .collect()
}

/// The keys of the runs of a block, 0 past the last.
pub(super) fn block_keys(seed: Option<u64>, runs: std::ops::Range<u32>) -> Keys {
    let mut keys = Keys::new();
    for (key, run) in keys.0.iter_mut().zip(runs) {
        *key = run_key(seed, run);
    }
    keys
}

/// The key of run `run`'s draws.
pub(super) fn run_key(seed: Option<u64>, run: u32) -> u64 {
    SplitMix64::stream(seed.unwrap_or(DEFAULT_SEED), u64::from(run)).next_u64()
}

/// Scratch the blocks take in turn, at most one per thread at a time. Each is
/// as large as the graph, so not one per block, nor per split of the loop.
pub(super) struct Pool<T>(Mutex<Vec<T>>);

impl<T> Pool<T> {
    pub(super) fn new() -> Pool<T> {
        Pool(Mutex::new(Vec::new()))
    }

    pub(super) fn with<R>(&self, new: impl FnOnce() -> T, f: impl FnOnce(&mut T) -> R) -> R {
        let taken = self.0.lock().unwrap().pop();
        let mut scratch = taken.unwrap_or_else(new);
        let result = f(&mut scratch);
        self.0.lock().unwrap().push(scratch);
        result
    }

    /// Calls `f` with each scratch there is, none in use.
    pub(super) fn each(&self, f: impl FnMut(&mut T)) {
        self.0.lock().unwrap().iter_mut().for_each(f);
    }

    pub(super) fn into_all(self) -> Vec<T> {
        self.0.into_inner().unwrap()
    }
}

/// Nodes with the lanes each is marked in: `nodes` lists, once each, those
/// `lanes` is not 0 for.
struct Marked {
    lanes: Vec<u64>,
    nodes: Vec<u32>,
}

impl Marked {
    fn none_of(n: usize) -> Marked {
        Marked {
            lanes: vec![0; n],
            nodes: Vec::new(),
        }
    }

    #[inline(always)]
    fn mark(&mut self, v: u32, lanes: u64) {
        let marked = &mut self.lanes[v as usize];
        if *marked == 0 {
            self.nodes.push(v);
        }
        *marked |= lanes;
    }

    /// Lists the nodes in order where they are many, so that their edges are
    /// read in the order they are stored.
    fn order(&mut self) {
        if self.nodes.len() >= self.lanes.len() / 16 {
            self.nodes.clear();
            let marked = self.lanes.iter().enumerate();
            let marked = marked.filter(|(_, &lanes)| lanes != 0);
            self.nodes.extend(marked.map(|(v, _)| v as u32));
        }
    }
}

/// The search of a block of cascades.
pub(super) struct Block {
    now: Marked,
    next: Marked,
    drawn: Drawn,
}

impl Block {
    pub(super) fn new(n: usize) -> Block {
        Block {
            now: Marked::none_of(n),
            next: Marked::none_of(n),
            drawn: Drawn::new(),
        }
    }

    /// Runs the cascades of `keys` in `lanes` from `seeds`, past no node in a
    /// lane `seen` has it in, and adds what they reach to `seen`. Calls
    /// `reached` once for each node and step, with the lanes it is active in
    /// from that step on.
    pub(super) fn run(
        &mut self,
        links: &Links,
        keys: &Keys,
        lanes: u64,
        seeds: &[u32],
        seen: &mut [u64],
        mut reached: impl FnMut(u64, u32, u64),
    ) {
        let Block { now, next, drawn } = self;
        for &s in seeds {
            let new = lanes & !seen[s as usize];
            if new != 0 {
                seen[s as usize] |= new;
                now.mark(s, new);
                reached(0, s, new);
            }
        }
        let mut step = 0;
        while !now.nodes.is_empty() {
            step += 1;
            for &u in &now.nodes {
                let active = std::mem::take(&mut now.lanes[u as usize]);
                links.live((keys, active), u, &mut *seen, drawn, |seen, v, lanes| {
                    let new = lanes & !seen[v as usize];
                    if new != 0 {
                        seen[v as usize] |= new;
                        next.mark(v, new);
                    }
                });
            }
            now.nodes.clear();
            next.order();
            for &v in &next.nodes {
                reached(step, v, next.lanes[v as usize]);
            }
            std::mem::swap(now, next);
        }
    }
}

/// The scratch of a block that starts with nothing seen. `reached` lists the
/// nodes to clear, some more than once.
struct Fresh {
    block: Block,
    seen: Vec<u64>,
    reached: Vec<u32>,
}

impl Fresh {
    fn new(n: usize) -> Fresh {
        Fresh {
            block: Block::new(n),
            seen: vec![0; n],
            reached: Vec::new(),
        }
    }

    /// [`Block::run`] for the block of `runs`.
    fn run(
        &mut self,
        links: &Links,
        seed: Option<u64>,
        runs: std::ops::Range<u32>,
        seeds: &[u32],
        mut reached: impl FnMut(u64, u32, u64),
    ) {
        let (lanes, keys) = (first_lanes(runs.len()), block_keys(seed, runs));
        let nodes = &mut self.reached;
        self.block.run(
            links,
            &keys,
            lanes,
            seeds,
            &mut self.seen,
            |step, v, new| {
                nodes.push(v);
                reached(step, v, new);
            },
        );
        for v in self.reached.drain(..) {
            self.seen[v as usize] = 0;
        }
    }
}

/// What [`cascade`] counts, per node over the runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cascades {
    /// In how many runs the node was reached.
    pub reached: Vec<u32>,
    /// The sum over those runs of the step it was reached at (a seed: 0).
    pub steps: Vec<u64>,
}

/// `runs` independent cascades from `seeds`, over the edges `mask` keeps (see
/// the module docs). A repeated seed is one.
pub fn cascade(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    chance: Chance,
    seeds: &[u32],
    direction: Direction,
    runs: u32,
    seed: Option<u64>,
) -> Cascades {
    let n = topo.n_nodes();
    let links = Links::new(topo, mask, chance, direction);
    let none = || Cascades {
        reached: vec![0; n],
        steps: vec![0; n],
    };
    let pool = Pool::new();
    blocks(runs).into_par_iter().for_each(|runs| {
        pool.with(
            || (Fresh::new(n), none()),
            |(block, sums)| {
                block.run(&links, seed, runs, seeds, |step, v, lanes| {
                    let count = lanes.count_ones();
                    sums.reached[v as usize] += count;
                    sums.steps[v as usize] += step * u64::from(count);
                });
            },
        );
    });
    let mut parts = pool.into_all().into_iter().map(|(_, sums)| sums);
    let mut total = parts.next().unwrap_or_else(none);
    for part in parts {
        let Cascades { reached, steps } = &mut total;
        reached
            .iter_mut()
            .zip(&part.reached)
            .for_each(|(a, b)| *a += b);
        steps.iter_mut().zip(&part.steps).for_each(|(a, b)| *a += b);
    }
    total
}

/// The number of nodes each run of [`cascade`] reaches, the seeds included.
pub fn cascade_sizes(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    chance: Chance,
    seeds: &[u32],
    direction: Direction,
    runs: u32,
    seed: Option<u64>,
) -> Vec<u32> {
    let n = topo.n_nodes();
    let links = Links::new(topo, mask, chance, direction);
    let pool = Pool::new();
    let sizes: Vec<Vec<u32>> = blocks(runs)
        .into_par_iter()
        .map(|runs| {
            let mut sizes = vec![0; runs.len()];
            pool.with(
                || Fresh::new(n),
                |block| {
                    block.run(&links, seed, runs, seeds, |_, _, lanes| {
                        lanes_of(lanes).for_each(|lane| sizes[lane] += 1);
                    })
                },
            );
            sizes
        })
        .collect();
    sizes.concat()
}

/// What [`sir`] counts: totals over the runs, by step from 0. Steps after the
/// last in which anything happened in any run are left out.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Epidemic {
    /// The nodes infected in each step; the seeds in step 0.
    pub infections: Vec<u64>,
    /// The nodes that recovered in each step.
    pub recoveries: Vec<u64>,
}

fn add_at(sums: &mut Vec<u64>, i: usize, x: u64) {
    if sums.len() <= i {
        sums.resize(i + 1, 0);
    }
    sums[i] += x;
}

/// A block of epidemics: the lanes each node is ill in, is infected in by the
/// step, and has ever been infected in, with the nodes to clear that by.
struct Outbreak {
    ill: Marked,
    new: Marked,
    seen: Marked,
    drawn: Drawn,
}

impl Outbreak {
    fn new(n: usize) -> Outbreak {
        Outbreak {
            ill: Marked::none_of(n),
            new: Marked::none_of(n),
            seen: Marked::none_of(n),
            drawn: Drawn::new(),
        }
    }

    /// Runs the epidemics of `runs` from `seeds` and adds what happens in them
    /// to `sums`.
    #[allow(clippy::too_many_arguments)]
    fn run(
        &mut self,
        topo: &Topology,
        links: &Links,
        seed: Option<u64>,
        runs: std::ops::Range<u32>,
        seeds: &[u32],
        recovers: u64,
        steps: u32,
        sums: &mut Epidemic,
    ) {
        let (lanes, keys) = (first_lanes(runs.len()), block_keys(seed, runs));
        let Outbreak {
            ill,
            new,
            seen,
            drawn,
        } = self;
        for &s in seeds {
            ill.mark(s, lanes);
            seen.mark(s, lanes);
        }
        let infected = ill.nodes.len() as u64 * u64::from(lanes.count_ones());
        add_at(&mut sums.infections, 0, infected);
        add_at(&mut sums.recoveries, 0, 0);
        for step in 1..=steps {
            if ill.nodes.is_empty() {
                break;
            }
            let (mut infects, mut recovery) = (Keys::new(), Keys::new());
            for lane in lanes_of(lanes) {
                let mut keys = SplitMix64::stream(keys.0[lane], u64::from(step));
                (infects.0[lane], recovery.0[lane]) = (keys.next_u64(), keys.next_u64());
            }
            for &u in &ill.nodes {
                let active = ill.lanes[u as usize];
                let Marked { lanes, nodes } = &mut *seen;
                links.live(
                    (&infects, active),
                    u,
                    &mut lanes[..],
                    drawn,
                    |seen, v, lanes| {
                        let known = seen[v as usize];
                        let infected = lanes & !known;
                        if infected != 0 {
                            if known == 0 {
                                nodes.push(v);
                            }
                            seen[v as usize] = known | infected;
                            new.mark(v, infected);
                        }
                    },
                );
            }
            let (mut infected, mut recovered) = (0, 0);
            ill.nodes.retain(|&u| {
                let ill = &mut ill.lanes[u as usize];
                let well = drawn
                    .cpu
                    .among(&recovery, topo.original_id(u), recovers, *ill);
                recovered += u64::from(well.count_ones());
                *ill &= !well;
                *ill != 0
            });
            for v in new.nodes.drain(..) {
                let lanes = std::mem::take(&mut new.lanes[v as usize]);
                infected += u64::from(lanes.count_ones());
                ill.mark(v, lanes);
            }
            ill.order();
            add_at(&mut sums.infections, step as usize, infected);
            add_at(&mut sums.recoveries, step as usize, recovered);
        }
        for marked in [ill, seen] {
            for v in marked.nodes.drain(..) {
                marked.lanes[v as usize] = 0;
            }
        }
    }
}

/// `runs` SIR epidemics of at most `steps` steps from `seeds`, over the edges
/// `mask` keeps (see the module docs). A repeated seed is one.
#[allow(clippy::too_many_arguments)]
pub fn sir(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    beta: f64,
    gamma: f64,
    seeds: &[u32],
    direction: Direction,
    steps: u32,
    runs: u32,
    seed: Option<u64>,
) -> Epidemic {
    let n = topo.n_nodes();
    let links = Links::new(topo, mask, Chance::Same(beta), direction).retried();
    let recovers = below(gamma);
    let pool = Pool::new();
    blocks(runs).into_par_iter().for_each(|runs| {
        pool.with(
            || (Outbreak::new(n), Epidemic::default()),
            |(block, sums)| {
                block.run(topo, &links, seed, runs, seeds, recovers, steps, sums);
            },
        );
    });
    let mut total = Epidemic::default();
    for (_, part) in pool.into_all() {
        for (i, x) in part.infections.into_iter().enumerate() {
            add_at(&mut total.infections, i, x);
        }
        for (i, x) in part.recoveries.into_iter().enumerate() {
            add_at(&mut total.recoveries, i, x);
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    const RUNS: u32 = 20_000;

    /// Within five standard deviations of a share `p` over [`RUNS`] runs.
    fn near(count: u32, p: f64) -> bool {
        let sd = (p * (1.0 - p) / f64::from(RUNS)).sqrt();
        (f64::from(count) / f64::from(RUNS) - p).abs() <= 5.0 * sd + 1e-12
    }

    fn path(n: u32) -> Topology {
        Topology::build(n as usize, (0..n - 1).collect(), (1..n).collect())
    }

    #[test]
    fn a_path_is_reached_with_the_power_of_its_distance() {
        let t = path(6);
        let c = cascade(
            &t,
            None,
            Chance::Same(0.6),
            &[1],
            Direction::Out,
            RUNS,
            None,
        );
        assert_eq!((c.reached[0], c.reached[1]), (0, RUNS));
        for v in 1..6 {
            assert!(near(c.reached[v], 0.6f64.powi(v as i32 - 1)), "{v}");
            assert_eq!(c.steps[v], (v as u64 - 1) * u64::from(c.reached[v]));
        }
        let c = cascade(
            &t,
            None,
            Chance::Same(0.6),
            &[3],
            Direction::Both,
            RUNS,
            None,
        );
        for v in 0..6i32 {
            assert!(near(c.reached[v as usize], 0.6f64.powi((v - 3).abs())));
        }
    }

    #[test]
    fn parallel_rows_are_chances_of_their_own() {
        // 0 -> 1 three times, and a self-loop.
        let t = Topology::build(2, vec![0, 0, 0, 0], vec![1, 1, 1, 0]);
        let p = [0.5, 0.2, 0.1, 1.0];
        let c = cascade(
            &t,
            None,
            Chance::PerRow(&p),
            &[0],
            Direction::Out,
            RUNS,
            None,
        );
        assert!(near(c.reached[1], 1.0 - 0.5 * 0.8 * 0.9));
        assert_eq!(c.reached[0], RUNS);
        let mask = EdgeMask::from_bools(&[false, true, false, true]);
        let chance = Chance::PerRow(&p);
        let c = cascade(&t, Some(&mask), chance, &[0], Direction::Out, RUNS, None);
        assert!(near(c.reached[1], 0.2));
    }

    #[test]
    fn the_layout_of_the_index_changes_nothing() {
        // A graph, and the same rows with the nodes renumbered.
        let mut rng = SplitMix64::stream(5, 0);
        let mut ends = || -> Vec<u32> { (0..400).map(|_| rng.below_u64(100) as u32).collect() };
        let (src, dst) = (ends(), ends());
        let plain = Topology::build(100, src.clone(), dst.clone());
        let original: Vec<u32> = (0..100).map(|v| (v * 37 + 11) % 100).collect();
        let moved = Topology::build_relabelled(100, src, dst, original);
        let run = |t: &Topology, dir| {
            let seeds = [t.node_of_original(3), t.node_of_original(40)];
            let c = cascade(t, None, Chance::Same(0.2), &seeds, dir, 50, Some(9));
            let by_id = |x: &[u64]| -> Vec<u64> {
                let node = |o| t.node_of_original(o) as usize;
                (0..100).map(|o| x[node(o)]).collect()
            };
            let reached: Vec<u64> = c.reached.iter().map(|&x| u64::from(x)).collect();
            let sizes = cascade_sizes(t, None, Chance::Same(0.2), &seeds, dir, 50, Some(9));
            let sum: u64 = sizes.iter().map(|&s| u64::from(s)).sum();
            assert_eq!(sum, reached.iter().sum::<u64>());
            let e = sir(t, None, 0.2, 0.3, &seeds, dir, 30, 50, Some(9));
            (by_id(&reached), by_id(&c.steps), sizes, e)
        };
        for dir in [Direction::Out, Direction::In, Direction::Both] {
            assert_eq!(run(&plain, dir), run(&moved, dir), "{dir:?}");
        }
    }

    #[test]
    fn sir_in_its_certain_cases() {
        let t = path(5);
        let all = |beta, gamma, steps| {
            let e = sir(&t, None, beta, gamma, &[0], Direction::Out, steps, 3, None);
            (e.infections, e.recoveries)
        };
        // One node on each step, ill for one step.
        assert_eq!(
            all(1.0, 1.0, 9),
            (vec![3, 3, 3, 3, 3, 0], vec![0, 3, 3, 3, 3, 3])
        );
        assert_eq!(all(1.0, 0.0, 2), (vec![3, 3, 3], vec![0, 0, 0]));
        assert_eq!(all(0.0, 1.0, 9), (vec![3, 0], vec![0, 3]));
        assert_eq!(all(1.0, 1.0, 0), (vec![3], vec![0]));
    }

    #[test]
    fn nothing_to_spread() {
        let t = Topology::build(0, vec![], vec![]);
        let c = cascade(&t, None, Chance::Same(0.5), &[], Direction::Both, 5, None);
        assert!(c.reached.is_empty());
        let sizes = cascade_sizes(
            &path(3),
            None,
            Chance::Same(1.0),
            &[],
            Direction::Out,
            2,
            None,
        );
        assert_eq!(sizes, [0, 0]);
    }
}
