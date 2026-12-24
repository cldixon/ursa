//! How many walks there are of each length, without listing them (URSA-80).
//!
//! A walk may repeat nodes and edges, so what can follow one depends only on
//! the node it is at. The walks of `k + 1` edges that end at `v` are then the
//! walks of `k` edges that end at each neighbour an edge comes from, one per
//! edge: with `x_k[v]` the walks of `k` edges ending at `v`,
//! `x_{k+1}[v] = Σ_{u -> v} x_k[u]`, a vector multiplied through the adjacency
//! once per length ([`ending_at`]). The same holds from the other end: with
//! `y_k[u]` the walks of `k` edges from `u` that end where they may,
//! `y_{k+1}[u] = Σ_{u -> v} y_k[v]` ([`starting_at`]). Either costs one pass
//! over the edges it reads per length, and one number per node, however many
//! walks there are.
//!
//! ## Overflow
//!
//! The number of walks grows exponentially with their length. Sums saturate at
//! `u64::MAX` rather than wrap, and nothing is ever subtracted, so a count
//! below `u64::MAX` is exact, and one that is not says there are at least that
//! many: the caller refuses it if it asked for it. A node whose count
//! saturates but which no walk asked for reaches does no harm.

use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use super::triangle_match::Step;
use crate::blocks::Blocks;
use crate::parallel::*;
use crate::topology::{Adjacency, Topology};

/// How many walks are at each node, of one length.
#[derive(Default)]
pub struct Level {
    /// Per node.
    counts: Vec<u64>,
    /// The nodes with a count, each once in no order, while they are few;
    /// `None` when any node may have one.
    touched: Option<Vec<u32>>,
}

impl Level {
    /// The walks at `v`.
    pub fn at(&self, v: u32) -> u64 {
        self.counts[v as usize]
    }

    /// Call `f` with each node that has walks and how many, by node.
    pub fn for_each(&self, mut f: impl FnMut(u32, u64)) {
        match &self.touched {
            Some(touched) => {
                let mut nodes = touched.clone();
                nodes.sort_unstable();
                nodes.iter().for_each(|&v| f(v, self.at(v)));
            }
            None => {
                for (v, &n) in self.counts.iter().enumerate() {
                    if n > 0 {
                        f(v as u32, n);
                    }
                }
            }
        }
    }

    /// Every walk of this length, saturated.
    pub fn total(&self) -> u64 {
        self.total_times(|_| 1)
    }

    /// `Σ at(v) · times(v)`, saturated.
    fn total_times(&self, times: impl Fn(u32) -> u64 + Sync + Send) -> u64 {
        let at = |v: u32| match self.at(v) {
            0 => 0,
            n => n.saturating_mul(times(v)),
        };
        match &self.touched {
            Some(touched) => saturating_sum(touched.len(), |i| at(touched[i])),
            None => saturating_sum(self.counts.len(), |v| at(v as u32)),
        }
    }

    fn is_empty(&self) -> bool {
        match &self.touched {
            Some(touched) => touched.is_empty(),
            None => self.counts.iter().all(|&n| n == 0),
        }
    }

    fn clear(&mut self) {
        match &mut self.touched {
            Some(touched) => {
                for v in touched.drain(..) {
                    self.counts[v as usize] = 0;
                }
            }
            None => self.counts.fill(0),
        }
        self.touched = Some(Vec::new());
    }

    #[inline]
    fn add(&mut self, v: u32, n: u64) {
        let count = &mut self.counts[v as usize];
        if *count == 0 {
            if let Some(touched) = &mut self.touched {
                touched.push(v);
            }
        }
        *count = count.saturating_add(n);
    }
}

/// `Σ f(i)` over `0..n`, saturated.
fn saturating_sum(n: usize, f: impl Fn(usize) -> u64 + Sync + Send) -> u64 {
    let total: u128 = (0..n.div_ceil(4096))
        .into_par_iter()
        .map(|c| {
            (c * 4096..((c + 1) * 4096).min(n))
                .map(|i| u128::from(f(i)))
                .sum::<u128>()
        })
        .sum();
    u64::try_from(total).unwrap_or(u64::MAX)
}

/// The adjacencies a step reads from the node it leaves: at most one each
/// way, the second without self-loops, which the first has.
#[derive(Clone, Copy)]
struct Reads<'a> {
    first: &'a Adjacency,
    second: Option<&'a Adjacency>,
}

impl<'a> Reads<'a> {
    fn of(topo: &'a Topology, step: Step) -> Self {
        let (first, second) = match step {
            Step::Out => (topo.out(), None),
            Step::In => (topo.incoming(), None),
            Step::Both => (topo.out(), Some(topo.incoming())),
        };
        Reads { first, second }
    }

    #[inline]
    fn for_each(&self, u: u32, mut f: impl FnMut(u32)) {
        self.first.for_each_neighbor(u, &mut f);
        if let Some(second) = self.second {
            second.for_each_neighbor(u, |v| {
                if v != u {
                    f(v);
                }
            });
        }
    }

    /// The entries read at `u`: its steps, and for [`Step::Both`] its
    /// self-loops once more.
    fn entries(&self, u: u32) -> u64 {
        u64::from(self.first.degree(u)) + self.second.map_or(0, |a| u64::from(a.degree(u)))
    }

    /// `next[u] = Σ prev[v]` over the steps from every `u`, in parallel.
    fn pull(&self, prev: &[u64], next: &mut [u64]) {
        let offsets = &self.first.offsets;
        let second = self.second.map(|a| &a.offsets);
        Blocks::new(next.len(), |i| offsets[i] + second.map_or(0, |o| o[i])).for_each_mut(
            next,
            |nodes, next| {
                for (u, sum) in nodes.zip(next) {
                    let mut n = 0u64;
                    self.for_each(u as u32, |v| n = n.saturating_add(prev[v as usize]));
                    *sum = n;
                }
            },
        );
    }
}

fn reversed(step: Step) -> Step {
    match step {
        Step::Out => Step::In,
        Step::In => Step::Out,
        Step::Both => Step::Both,
    }
}

/// The working memory of [`ending_at`], kept between calls: two numbers per
/// node, zeroed only where a call wrote.
#[derive(Default)]
pub struct Scratch {
    now: Level,
    next: Level,
}

/// Why a pass over the lengths ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// Every length was visited, or `visit` broke off.
    Done,
    /// The walks of the length asked for next (the number of lengths visited)
    /// would read more entries than allowed.
    TooMany(u32),
    /// `stop` was set.
    Stopped,
}

/// Call `visit(k, level)` for `k` from 0 to `max` with how many walks of `k`
/// edges from `starts` end at each node, until it breaks. A start given twice
/// counts twice. Lengths that no walk has are not visited.
///
/// A few nodes' steps are followed one by one; once they are a good share of
/// the graph's edges, every node sums its neighbours' counts instead, in
/// parallel, over the reverse adjacency. `most` limits what may be followed
/// one by one: past it the pass ends with [`Ended::TooMany`], the last level
/// visited kept in `scratch` ([`Scratch::last`]), so the caller can go on
/// another way; `None` for no limit.
#[allow(clippy::too_many_arguments)]
pub fn ending_at(
    topo: &Topology,
    step: Step,
    starts: &[u32],
    max: u32,
    most: Option<&mut u64>,
    scratch: &mut Scratch,
    stop: &AtomicBool,
    mut visit: impl FnMut(u32, &Level) -> ControlFlow<()>,
) -> Ended {
    let n = topo.n_nodes();
    let reads = Reads::of(topo, step);
    let Scratch { now, next } = scratch;
    for level in [&mut *now, &mut *next] {
        level.counts.resize(n, 0);
        level.clear();
    }
    for &s in starts {
        now.add(s, 1);
    }
    let mut unlimited = u64::MAX;
    let limited = most.is_some();
    let most = most.unwrap_or(&mut unlimited);
    for k in 0..=max {
        if stop.load(Relaxed) {
            return Ended::Stopped;
        }
        if now.is_empty() || visit(k, now).is_break() || k == max {
            return Ended::Done;
        }
        let entries = now.touched.as_ref().map(|touched| {
            let entries = touched.iter().map(|&u| reads.entries(u)).sum::<u64>();
            entries + touched.len() as u64
        });
        next.clear();
        match entries {
            Some(entries) if limited || entries < (topo.n_edges() as u64 / 8).max(1 << 12) => {
                if entries > *most {
                    return Ended::TooMany(k + 1);
                }
                *most -= entries;
                for &u in now.touched.as_ref().expect("counted above") {
                    let x = now.at(u);
                    reads.for_each(u, |v| next.add(v, x));
                }
            }
            _ => {
                Reads::of(topo, reversed(step)).pull(&now.counts, &mut next.counts);
                next.touched = None;
            }
        }
        std::mem::swap(now, next);
    }
    Ended::Done
}

impl Scratch {
    /// The last level [`ending_at`] visited, when it ended with
    /// [`Ended::TooMany`].
    pub fn last(&self) -> &Level {
        &self.now
    }
}

/// Call `visit(k, counts)` for `k` from 0 to `max` with how many walks of `k`
/// edges start at each node and end at one `ends` has (at any, if `None`),
/// until it breaks or no node has any. `false` if `stop` was set.
pub fn starting_at(
    topo: &Topology,
    step: Step,
    ends: Option<&[u32]>,
    max: u32,
    stop: &AtomicBool,
    mut visit: impl FnMut(u32, &[u64]) -> ControlFlow<()>,
) -> bool {
    let n = topo.n_nodes();
    let mut now = match ends {
        None => vec![1u64; n],
        Some(ends) => {
            let mut now = vec![0; n];
            ends.iter().for_each(|&v| now[v as usize] = 1);
            now
        }
    };
    let mut next = Vec::new();
    for k in 0..=max {
        if stop.load(Relaxed) {
            return false;
        }
        if visit(k, &now).is_break() || k == max {
            break;
        }
        let reads = Reads::of(topo, step);
        next.resize(n, 0);
        if k == 0 && ends.is_none() && step != Step::Both {
            // One walk per step: the degree.
            let degree = |u: usize| u64::from(reads.first.degree(u as u32));
            next.iter_mut()
                .enumerate()
                .for_each(|(u, y)| *y = degree(u));
        } else {
            reads.pull(&now, &mut next);
        }
        std::mem::swap(&mut now, &mut next);
        if now.par_iter().all(|&y| y == 0) {
            break;
        }
    }
    true
}

/// How many walks of each length from `min` to `max` start at one of
/// `starts` (a start given twice counts twice) and end at one of `ends` (at
/// any node, if `None`; each once): `counts[k - min]`, the lengths past the
/// last that has any left out, saturated at `u64::MAX`, and none after one
/// that is. `None` if `stop` was set.
pub fn walks_by_length(
    topo: &Topology,
    step: Step,
    starts: &[u32],
    ends: Option<&[u32]>,
    (min, max): (u32, u32),
    stop: &AtomicBool,
) -> Option<Vec<u64>> {
    let mut counts = Vec::new();
    let mut keep = |k: u32, n: u64| {
        // To any node: no walk of this length, so none that is longer.
        if n == 0 && ends.is_none() {
            return ControlFlow::Break(());
        }
        if k >= min {
            counts.push(n);
        }
        match k >= min && n == u64::MAX {
            true => ControlFlow::Break(()),
            false => ControlFlow::Continue(()),
        }
    };
    let mut scratch = Scratch::default();
    // From the starts while they reach little of the graph. Then the rest of
    // the way from the other end: every walk of `at + j` edges is one of `at`
    // edges to some node and one of `j` from it. That reads the same
    // adjacency as the steps, so a graph whose reverse is not built needs
    // none.
    let mut most = topo.n_edges() as u64 / 4;
    // The walks of the last length to any node are not followed to it: each
    // of one edge less is as many as its last node has steps.
    let reads = Reads::of(topo, step);
    let by_degree = ends.is_none() && step != Step::Both && max > 0;
    let mut longest = None;
    let at = match ending_at(
        topo,
        step,
        starts,
        max - u32::from(by_degree),
        Some(&mut most),
        &mut scratch,
        stop,
        |k, level| {
            let n = match ends {
                None => level.total(),
                Some(ends) => ends
                    .iter()
                    .fold(0u64, |sum, &v| sum.saturating_add(level.at(v))),
            };
            if by_degree && k == max - 1 {
                longest = Some(level.total_times(|v| reads.entries(v)));
            }
            keep(k, n)
        },
    ) {
        Ended::Done => {
            if let Some(n) = longest.filter(|&n| n > 0 && counts.last() != Some(&u64::MAX)) {
                counts.push(n);
            }
            return Some(counts);
        }
        Ended::Stopped => return None,
        Ended::TooMany(next) => next - 1,
    };
    let mut firsts = Vec::new();
    scratch.last().for_each(|v, n| firsts.push((v, n)));
    drop(scratch);
    starting_at(topo, step, ends, max - at, stop, |j, ys| {
        if j == 0 {
            return ControlFlow::Continue(()); // the walks of `at` edges: counted
        }
        let n = saturating_sum(firsts.len(), |i| {
            let (v, x) = firsts[i];
            x.saturating_mul(ys[v as usize])
        });
        keep(at + j, n)
    })
    .then_some(counts)
}

#[cfg(test)]
mod tests {
    use super::*;

    static GO: AtomicBool = AtomicBool::new(false);

    fn random(n: u32, m: usize, seed: u64) -> Vec<(u32, u32)> {
        let mut x = seed;
        let mut next = move || {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (x >> 33) as u32
        };
        let mut end = move || match next() % 3 {
            0 => next() % n.min(3),
            _ => next() % n,
        };
        (0..m).map(|_| (end(), end())).collect()
    }

    /// `walks[s][e]`: the walks of `k` edges from `s` to `e`, by definition.
    fn by_definition(n: usize, edges: &[(u32, u32)], step: Step, k: u32) -> Vec<Vec<u64>> {
        let mut walks: Vec<Vec<u64>> = (0..n)
            .map(|s| (0..n).map(|e| u64::from(s == e)).collect())
            .collect();
        for _ in 0..k {
            for row in &mut walks {
                let mut next = vec![0; n];
                for &(s, d) in edges {
                    let (s, d) = (s as usize, d as usize);
                    if step != Step::In {
                        next[d] += row[s];
                    }
                    if step == Step::In || (step == Step::Both && s != d) {
                        next[s] += row[d];
                    }
                }
                *row = next;
            }
        }
        walks
    }

    #[test]
    fn walks_are_the_definitions() {
        for (n, m) in [(1u32, 0), (1, 2), (6, 9), (30, 60), (60, 900)] {
            let edges = random(n, m, 7 + m as u64);
            let build = || {
                let (s, d) = edges.iter().copied().unzip();
                Topology::build(n as usize, s, d)
            };
            for topo in [build(), build().with_sorted_segments().compressed(None)] {
                for step in [Step::Out, Step::In, Step::Both] {
                    let walks: Vec<_> = (0..=4)
                        .map(|k| by_definition(n as usize, &edges, step, k))
                        .collect();
                    let all: Vec<u32> = (0..n).collect();
                    let some: Vec<u32> = (0..n).filter(|v| v % 3 == 0).collect();
                    for starts in [&all, &some, &vec![0], &vec![0, 0], &vec![]] {
                        for k in 0..=4u32 {
                            let expected = |e: usize| -> u64 {
                                starts
                                    .iter()
                                    .map(|&s| walks[k as usize][s as usize][e])
                                    .sum()
                            };
                            // Per last node; following steps, or summing.
                            for limit in [None, Some(u64::MAX)] {
                                let mut got = vec![0; n as usize];
                                let mut limit = limit;
                                ending_at(
                                    &topo,
                                    step,
                                    starts,
                                    k,
                                    limit.as_mut(),
                                    &mut Scratch::default(),
                                    &GO,
                                    |at, level| {
                                        if at == k {
                                            level.for_each(|v, x| got[v as usize] = x);
                                            assert_eq!(level.total(), got.iter().sum::<u64>());
                                        }
                                        ControlFlow::Continue(())
                                    },
                                );
                                let expected: Vec<u64> = (0..n as usize).map(expected).collect();
                                assert_eq!(got, expected, "{n} {m} {step:?} {starts:?} {k}");
                            }
                            // Per length, to any node or to some.
                            for ends in [None, Some(&some[..]), Some(&[][..])] {
                                let to = |e: usize| ends.is_none_or(|x| x.contains(&(e as u32)));
                                let got = walks_by_length(&topo, step, starts, ends, (k, k), &GO);
                                let n: u64 = (0..n as usize).filter(|&e| to(e)).map(expected).sum();
                                let got = got.unwrap().first().copied().unwrap_or(0);
                                assert_eq!(got, n, "{m} {step:?} {starts:?} {k} {ends:?}");
                            }
                        }
                    }
                    // Per first node.
                    for ends in [None, Some(&some[..])] {
                        starting_at(&topo, step, ends, 4, &GO, |k, ys| {
                            for s in 0..n as usize {
                                let to = |e: &usize| ends.is_none_or(|x| x.contains(&(*e as u32)));
                                let n = (0..n as usize)
                                    .filter(to)
                                    .map(|e| walks[k as usize][s][e])
                                    .sum::<u64>();
                                assert_eq!(ys[s], n, "{m} {step:?} {k} from {s}");
                            }
                            ControlFlow::Continue(())
                        });
                    }
                }
            }
        }
    }

    #[test]
    fn counts_saturate_and_a_node_not_reached_does_no_harm() {
        // 0 -> 0 twice: 2^k walks of k edges. 1 -> 2: one walk.
        let topo = Topology::build(3, vec![0, 0, 1], vec![0, 0, 2]);
        let by = |starts: &[u32], min, max| {
            walks_by_length(&topo, Step::Out, starts, None, (min, max), &GO).unwrap()
        };
        assert_eq!(by(&[0], 62, 63), vec![1 << 62, 1 << 63]);
        assert_eq!(by(&[0], 63, 100), vec![1 << 63, u64::MAX]);
        assert_eq!(by(&[1], 1, 100), vec![1]);
        starting_at(&topo, Step::Out, None, 70, &GO, |k, ys| {
            assert_eq!(ys[1], u64::from(k <= 1));
            ControlFlow::Continue(())
        });
        let stopped = AtomicBool::new(true);
        let none = walks_by_length(&topo, Step::Out, &[0], None, (1, 9), &stopped);
        assert_eq!(none, None);
    }
}
