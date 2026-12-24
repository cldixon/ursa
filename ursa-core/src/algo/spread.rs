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

use std::sync::Mutex;

use super::rng::{splitmix64_at, SplitMix64, DEFAULT_SEED};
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

/// The draws, of 53 bits, that are below probability `p`: all of them for 1,
/// none for 0.
#[inline(always)]
fn below(p: f64) -> u64 {
    (p * (1u64 << 53) as f64).ceil() as u64
}

/// Whether draw number `i` of the stream `key` falls in the first `below`.
#[inline(always)]
fn drawn(key: u64, i: u32, below: u64) -> bool {
    splitmix64_at(key, u64::from(i)).next_u64() >> 11 < below
}

/// The edges something spreads along, and how likely each is to carry it.
pub(super) struct Links<'a> {
    first: &'a Adjacency,
    second: Option<&'a Adjacency>,
    mask: Option<&'a EdgeMask>,
    chance: Chance<'a>,
}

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
        }
    }

    /// Calls `f` with the node at the other end of each of `u`'s edges that
    /// the draws of `key` make live.
    #[inline(always)]
    pub(super) fn live(&self, key: u64, u: u32, mut f: impl FnMut(u32)) {
        let kept = |e: u32| self.mask.is_none_or(|m| m.keep(e));
        for adj in [Some(self.first), self.second].into_iter().flatten() {
            match self.chance {
                Chance::Same(p) => {
                    let below = below(p);
                    adj.for_each_neighbor_row(u, |v, e| {
                        if drawn(key, e, below) && kept(e) {
                            f(v);
                        }
                    });
                }
                Chance::PerRow(p) => adj.for_each_neighbor_row(u, |v, e| {
                    if drawn(key, e, below(p[e as usize])) && kept(e) {
                        f(v);
                    }
                }),
            }
        }
    }
}

/// The key of run `run`'s draws.
pub(super) fn run_key(seed: Option<u64>, run: u32) -> u64 {
    SplitMix64::stream(seed.unwrap_or(DEFAULT_SEED), u64::from(run)).next_u64()
}

/// A set of nodes, one bit each.
#[derive(Default)]
pub(super) struct Bits(pub(super) Vec<u64>);

impl Bits {
    pub(super) fn none_of(n: usize) -> Bits {
        Bits(vec![0; n.div_ceil(64)])
    }
}

#[inline(always)]
pub(super) fn has(bits: &[u64], v: u32) -> bool {
    bits[(v >> 6) as usize] >> (v & 63) & 1 == 1
}

/// Adds `v` to the set; whether it was not in it.
#[inline(always)]
pub(super) fn insert(bits: &mut [u64], v: u32) -> bool {
    let word = &mut bits[(v >> 6) as usize];
    let bit = 1u64 << (v & 63);
    let new = *word & bit == 0;
    *word |= bit;
    new
}

/// Scratch the runs take in turn, at most one per thread at a time. Each is as
/// large as the graph, so not one per run, nor per split of the loop.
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

/// One run's search: `queue` holds the nodes reached, in the order they were.
struct Search {
    seen: Bits,
    queue: Vec<u32>,
}

impl Search {
    fn new(n: usize) -> Search {
        Search {
            seen: Bits::none_of(n),
            queue: Vec::new(),
        }
    }

    /// Runs the cascade of `key` from `seeds`: calls `reached` with each step
    /// and the nodes active from it on, and returns how many there are in all.
    fn run(
        &mut self,
        links: &Links,
        key: u64,
        seeds: &[u32],
        mut reached: impl FnMut(u64, &[u32]),
    ) -> u32 {
        let Search { seen, queue } = self;
        let seen = &mut seen.0[..];
        queue.extend(seeds.iter().filter(|&&s| insert(seen, s)));
        let (mut start, mut step) = (0, 0);
        while start < queue.len() {
            let end = queue.len();
            reached(step, &queue[start..end]);
            for i in start..end {
                links.live(key, queue[i], |v| {
                    if insert(seen, v) {
                        queue.push(v);
                    }
                });
            }
            (start, step) = (end, step + 1);
        }
        for &v in queue.iter() {
            seen[(v >> 6) as usize] = 0;
        }
        let size = queue.len() as u32;
        queue.clear();
        size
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
    (0..runs).into_par_iter().for_each(|run| {
        pool.with(
            || (Search::new(n), none()),
            |(search, sums)| {
                search.run(&links, run_key(seed, run), seeds, |step, nodes| {
                    for &v in nodes {
                        sums.reached[v as usize] += 1;
                        sums.steps[v as usize] += step;
                    }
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
    (0..runs)
        .into_par_iter()
        .map(|run| {
            pool.with(
                || Search::new(n),
                |search| search.run(&links, run_key(seed, run), seeds, |_, _| {}),
            )
        })
        .collect()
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
    let links = Links::new(topo, mask, Chance::Same(beta), direction);
    let recovers = below(gamma);
    let pool = Pool::new();
    (0..runs).into_par_iter().for_each(|run| {
        pool.with(
            || (Search::new(n), Vec::new(), Epidemic::default()),
            |(search, infected, sums)| {
                // `queue`: every node infected so far, to clear `seen` by.
                let Search { seen, queue } = search;
                let seen = &mut seen.0[..];
                infected.extend(seeds.iter().filter(|&&s| insert(seen, s)));
                queue.extend_from_slice(infected);
                add_at(&mut sums.infections, 0, infected.len() as u64);
                add_at(&mut sums.recoveries, 0, 0);
                let key = run_key(seed, run);
                for step in 1..=steps {
                    if infected.is_empty() {
                        break;
                    }
                    let mut keys = SplitMix64::stream(key, u64::from(step));
                    let (infects, recovery) = (keys.next_u64(), keys.next_u64());
                    let before = queue.len();
                    for &u in infected.iter() {
                        links.live(infects, u, |v| {
                            if insert(seen, v) {
                                queue.push(v);
                            }
                        });
                    }
                    let ill = infected.len();
                    infected.retain(|&u| !drawn(recovery, topo.original_id(u), recovers));
                    let recovered = ill - infected.len();
                    infected.extend_from_slice(&queue[before..]);
                    let new = queue.len() - before;
                    add_at(&mut sums.infections, step as usize, new as u64);
                    add_at(&mut sums.recoveries, step as usize, recovered as u64);
                }
                infected.clear();
                for &v in queue.iter() {
                    seen[(v >> 6) as usize] = 0;
                }
                queue.clear();
            },
        );
    });
    let mut total = Epidemic::default();
    for (_, _, part) in pool.into_all() {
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
