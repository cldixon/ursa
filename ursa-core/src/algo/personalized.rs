//! Personalized PageRank: PageRank whose random jumps land only on a set of
//! seed nodes, so a node's score is how much of a walk from the seeds ends
//! up there (NetworkX's `pagerank(G, personalization=...)` with equal
//! weight on each seed, or with the weights given).
//!
//! Each iteration sets every node's score to
//! `d * (sum of what flows in) + (d * dangling + (1 - d)) * p[v]`, where an
//! edge carries its source's score split by the source's out-degree (or its
//! weight's share of the source's out-strength), `dangling` is the score of
//! the nodes with nothing to split it over, and `p` is `1 / |seeds|` on each
//! seed (or its weight's share of the seeds' total) and 0 elsewhere: a dangling node's score goes back to the seeds, as
//! NetworkX sends it when `dangling` is not given. Scores start at `1 / n`,
//! as NetworkX's do, and the run stops once an iteration changes them by less
//! than `tol` in total (L1), as [`super::pagerank`] does, or at `max_iter`.
//!
//! `Out` follows the rows, `In` runs against them, and `Both` runs over the
//! simple undirected view (see [`super::symmetric_view`]): a pair joined by
//! several rows is one edge, weighing the least of them. With `Out` and
//! `In`, parallel rows are separate edges, as in [`super::pagerank`].
//!
//! **How it runs** (URSA-236): the sweeps are plain PageRank's (see
//! [`super::pagerank`]), a pull over [`Gathered`] in-neighbours on a graph
//! whose scores fit in cache and a push by propagation blocking on a larger
//! one, over the linked nodes only when many are isolated.
//!
//! **One result**: the scores are those of the serial definition
//! ([`personalized_pagerank_serial`]) bit for bit, on any thread count and
//! whichever sweep runs. A node's inflow is added by ascending source and then
//! slot, and an edge of weight `w` carries `rank * w / strength`, in that
//! order of operations ([`flow`]). The L1 change that stops a run is a sum
//! over all the nodes in order, which a parallel sum by chunks only comes
//! close to: the chunked sum decides unless it is within its rounding error
//! of `tol`, and then the sum in order is taken ([`under`]).

use std::borrow::Cow;
use std::sync::atomic::Ordering::Relaxed;

use super::linked::{add_repeated, Linked};
use super::pagerank::{
    empty_sum, l1_delta, pull, push_budget, pushed_linked_nodes, Gathered, Kept, PageRank,
    PageRankParams, Split,
};
use super::propagation::{Carried, Pushed, BUDGET};
use super::trace::{self, Stopwatch};
use super::undirected::{symmetric_view, symmetric_view_weighted};
use crate::blocks::Blocks;
use crate::parallel::*;
use crate::topology::{Adjacency, Direction, EdgeMask, Topology};

/// Personalized PageRank from the dense nodes `seeds` (repeats are ignored;
/// none gives every node 0). With `seed_weights`, one non-negative number per
/// entry of `seeds`, a jump lands on a seed in proportion to its weight
/// (URSA-192): a repeated seed's add up, one of 0 takes no jump, and if they
/// are all 0 every node gets 0. `weights[e]` is row `e`'s weight when given
/// (non-negative; a node whose weights sum to 0 is dangling); rows `mask`
/// leaves out are not in the graph. See the module docs.
pub fn personalized_pagerank(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    weights: Option<&[f64]>,
    seeds: &[u32],
    seed_weights: Option<&[f64]>,
    params: PageRankParams,
    direction: Direction,
) -> PageRank {
    let given = (topo, mask, weights);
    with_budget(given, seeds, seed_weights, params, direction, BUDGET)
}

/// A graph, the edges of it to keep, and their weights by row.
type Given<'a> = (&'a Topology, Option<&'a EdgeMask>, Option<&'a [f64]>);

/// [`personalized_pagerank`] within `budget` bytes of working memory beside
/// the per-node vectors and what [`Kept`] copies: the same bits at any budget.
fn with_budget(
    (topo, mask, weights): Given,
    seeds: &[u32],
    seed_weights: Option<&[f64]>,
    params: PageRankParams,
    direction: Direction,
    budget: usize,
) -> PageRank {
    let n = topo.n_nodes();
    if let Some(w) = weights {
        assert_eq!(
            w.len(),
            topo.n_edges(),
            "weights length must equal the edge count"
        );
    }
    if n == 0 {
        return PageRank::empty();
    }
    let seeds = jumps(seeds, seed_weights);
    if seeds.is_empty() {
        return PageRank {
            scores: vec![0.0; n],
            iterations: 0,
            converged: true,
        };
    }
    let walk = |given: Given, reversed: bool| over(given, reversed, &seeds, params, budget);
    match (direction, weights) {
        (Direction::Out, _) => walk((topo, mask, weights), false),
        (Direction::In, _) => walk((topo, mask, weights), true),
        (Direction::Both, Some(w)) => {
            let (view, w) = symmetric_view_weighted(topo, w, mask);
            walk((&view, None, Some(&w)), false)
        }
        (Direction::Both, None) => match mask {
            None => walk((topo.symmetric(), None, None), false),
            Some(_) => walk((&symmetric_view(topo, mask), None, None), false),
        },
    }
}

/// What an edge of weight `w` carries from a source that scores `rank` and
/// whose out-edges weigh `strength`. Adding the 0 of an edge that carries
/// nothing leaves a sum as skipping the edge does.
#[inline(always)]
pub(super) fn flow(rank: f64, w: f64, strength: f64) -> f64 {
    if strength > 0.0 && w > 0.0 {
        rank * w / strength
    } else {
        0.0
    }
}

/// The run over the kept rows, followed or, `reversed`, run against: from
/// the adjacency whose segments are the walk's sources, pull or push.
fn over(
    (topo, mask, weights): Given,
    reversed: bool,
    seeds: &[(u32, f64)],
    params: PageRankParams,
    budget: usize,
) -> PageRank {
    let n = topo.n_nodes();
    let edges = mask.map_or(topo.n_edges(), EdgeMask::n_kept);
    // Not kept on the topology when it had none (see `incoming_for_call`).
    let from = if reversed {
        topo.incoming_for_call()
    } else {
        Cow::Borrowed(topo.out())
    };
    let linked = match mask {
        None => pushed_linked_nodes(topo),
        Some(_) => Some(Linked::of(topo, mask)).filter(Linked::worth_it),
    };
    let linked = linked.map(|l| with_seeds(l, seeds));
    let linked = linked.as_ref();
    let width = linked.map_or(n, Linked::len);
    let d = params.damping;

    let pulls = Gathered::fits(width, edges, weights.is_some(), budget);
    let kept = Kept::new(&from, mask, weights, !pulls);
    let split = match weights {
        None => kept.split(&from, linked),
        Some(_) => Split::Strengths(strengths(&from, &kept, linked, reversed)),
    };
    let run = Run {
        n,
        linked,
        seeds,
        params,
        // Not above 0, so a strength that is not a number too.
        dangling: match &split {
            Split::Degrees(deg) => (0..width).filter(|&c| deg[c] == 0).collect(),
            Split::Strengths(s) => (0..width)
                .filter(|&c| s[c].partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater))
                .collect(),
        },
    };
    if !pulls {
        let carried = Carried {
            strengths: match &split {
                Split::Degrees(_) => None,
                Split::Strengths(s) => Some(s),
            },
            ..kept.carried()
        };
        let mut pushed = Pushed::new(&from, linked, carried, push_budget(width, budget));
        return match &split {
            Split::Degrees(deg) => {
                let mut share = vec![0.0; width];
                run.iterate(|rank, next| {
                    shares(rank, deg, &mut share);
                    pushed.sums(&share, next, |sum| d * sum);
                })
            }
            Split::Strengths(_) => run.iterate(|rank, next| pushed.sums(rank, next, |sum| d * sum)),
        };
    }
    let gathered = Gathered::new(&from, linked, &kept);
    // Everything an iteration reads is gathered: a transpose or a mask made
    // for the call goes first.
    drop(kept);
    drop(from);
    let blocks = Blocks::of_offsets(&gathered.offsets);
    let (offsets, sources) = (&gathered.offsets[..], &gathered.sources[..]);
    let in_edges = &gathered.weights[..];
    let span = |c: usize| offsets[c] as usize..offsets[c + 1] as usize;
    match split {
        Split::Degrees(deg) => {
            let mut share = vec![0.0; width];
            let mut sweep = pull(&blocks, d, |c, share: &[f64]| {
                let mut acc = 0.0;
                for v in &sources[span(c)] {
                    acc += share[v.load(Relaxed) as usize];
                }
                acc
            });
            run.iterate(|rank, next| {
                shares(rank, &deg, &mut share);
                sweep(&share, 0.0, next);
            })
        }
        Split::Strengths(strength) => {
            // Each source's score beside its strength: one random read per
            // edge for the two.
            let mut pairs: Vec<(f64, f64)> = strength.into_iter().map(|s| (0.0, s)).collect();
            run.iterate(|rank, next| {
                pairs
                    .par_iter_mut()
                    .enumerate()
                    .for_each(|(c, pair)| pair.0 = rank[c]);
                blocks.for_each_mut(next, |nodes, slots| {
                    for (c, slot) in nodes.zip(slots) {
                        let mut acc = 0.0;
                        for (v, w) in sources[span(c)].iter().zip(&in_edges[span(c)]) {
                            let (rank, strength) = pairs[v.load(Relaxed) as usize];
                            acc += flow(rank, f64::from_bits(w.load(Relaxed)), strength);
                        }
                        *slot = d * acc;
                    }
                });
            })
        }
    }
}

/// `linked` and the seeds that have no edge: a seed scores its jumps, not
/// what the other isolated nodes do.
fn with_seeds(linked: Linked, seeds: &[(u32, f64)]) -> Linked {
    let alone = seeds.iter().map(|s| s.0).filter(|&s| !linked.contains(s));
    let alone: Vec<u32> = alone.collect();
    if alone.is_empty() {
        return linked;
    }
    let mut nodes = [linked.nodes(), &alone].concat();
    nodes.sort_unstable();
    Linked::from_sorted(linked.n(), nodes)
}

/// Each (compact) node's kept out-edges' weights along the walk, added in the
/// order the serial kernel adds them: slot order following the rows, and
/// `reversed` by neighbour and then row, which a plain transpose's segments
/// (in row order) are sorted into.
fn strengths(from: &Adjacency, kept: &Kept, linked: Option<&Linked>, reversed: bool) -> Vec<f64> {
    let weights = kept.weights.as_ref().expect("a weighted run");
    let width = linked.map_or(from.offsets.len() - 1, Linked::len);
    let blocks = Blocks::new(width, |c| match linked {
        None => from.offsets[c],
        Some(l) => match l.nodes().get(c) {
            Some(&u) => from.offsets[u as usize],
            None => from.offsets[l.n()],
        },
    });
    let mut out = vec![0.0f64; width];
    blocks.for_each_mut(&mut out, |nodes, out| {
        let (mut buf, mut sorted) = (Vec::new(), Vec::new());
        for (c, out) in nodes.zip(out) {
            let u = linked.map_or(c, |l| l.nodes()[c] as usize);
            let (lo, hi) = (from.offsets[u] as usize, from.offsets[u + 1] as usize);
            let slots = (lo..hi).filter(|&k| kept.keeps(k));
            if reversed {
                let to = from.neighbors_in(u as u32, &mut buf);
                if !to.is_sorted() {
                    // The slots of one neighbour are in row order.
                    sorted.clear();
                    sorted.extend(slots.map(|k| (to[k - lo], k)));
                    sorted.sort_unstable();
                    *out = sorted.iter().fold(0.0, |s, &(_, k)| s + weights.at(k));
                    continue;
                }
            }
            *out = slots.fold(0.0, |s, k| s + weights.at(k));
        }
    });
    out
}

/// `share[c]`, what node `c` sends along each of its `deg[c]` out-edges.
fn shares(rank: &[f64], deg: &[u32], share: &mut [f64]) {
    share.par_iter_mut().enumerate().for_each(|(c, share)| {
        *share = match deg[c] {
            0 => 0.0,
            deg => rank[c] / f64::from(deg),
        };
    });
}

/// What the iterations read beside the sweep, over the (compact) nodes.
///
/// A node left out of `linked` is isolated and no seed: it scores `1 / n` at
/// the start and 0 after an iteration, and enters the dangling score and the
/// change of the first iteration only.
struct Run<'a> {
    n: usize,
    linked: Option<&'a Linked>,
    /// Each seed's node and its share of the jumps.
    seeds: &'a [(u32, f64)],
    params: PageRankParams,
    dangling: Vec<usize>,
}

impl Run<'_> {
    /// The fixpoint. `sweep(rank, next)` sets every `next[c]` to the damping
    /// times what flows into `c`.
    fn iterate(&self, mut sweep: impl FnMut(&[f64], &mut [f64])) -> PageRank {
        let PageRankParams {
            damping: d,
            max_iter,
            tol,
        } = self.params;
        let start = 1.0 / self.n as f64;
        let width = self.linked.map_or(self.n, Linked::len);
        let isolated = self.n - width;
        let seeds: Vec<(usize, f64)> = self
            .seeds
            .iter()
            .map(|&(s, p)| (self.linked.map_or(s, |l| l.compact(s)) as usize, p))
            .collect();
        let mut rank = vec![start; width];
        let mut next = vec![0.0f64; width];
        let clock = Stopwatch::start();
        let (mut iterations, mut converged) = (0u32, false);
        while iterations < max_iter && !converged {
            let first = iterations == 0;
            // In node order, as `power_iterate` adds it. The first time every
            // term is the same.
            let dangling: f64 = if first {
                let nodes = self.dangling.len() + isolated;
                add_repeated(empty_sum(), start, nodes as u64)
            } else {
                self.dangling.iter().map(|&c| rank[c]).sum()
            };
            sweep(&rank, &mut next);
            let jump = d * dangling + (1.0 - d);
            for &(s, p) in &seeds {
                next[s] += jump * p;
            }
            let mut close = l1_delta(&next, &rank);
            if first {
                close += isolated as f64 * start;
            }
            converged = under(close, tol, self.n, || self.change(&next, &rank, first));
            std::mem::swap(&mut rank, &mut next);
            iterations += 1;
        }
        trace::say(|| {
            let secs = clock.secs();
            format!(
                "personalized_pagerank: {iterations} iterations in {secs:.2} s ({:.3} s each; {})",
                secs / f64::from(iterations.max(1)),
                if converged {
                    "converged"
                } else {
                    "stopped at max_iter"
                }
            )
        });
        let left_out = if iterations == 0 { start } else { 0.0 };
        PageRank {
            scores: match self.linked {
                None => rank,
                Some(l) => l.expand(&rank, |_| left_out),
            },
            iterations,
            converged,
        }
    }

    /// The L1 change of an iteration, added over all the nodes in order. The
    /// nodes left out change by `1 / n` in the first and by nothing after.
    fn change(&self, next: &[f64], rank: &[f64], first: bool) -> f64 {
        let changes = next.iter().zip(rank).map(|(a, b)| (a - b).abs());
        match self.linked {
            Some(l) if first => {
                let compact: Vec<f64> = changes.collect();
                let start = 1.0 / self.n as f64;
                l.expand(&compact, |_| start).iter().sum()
            }
            _ => changes.sum(),
        }
    }
}

/// Whether the sum `in_order()` is under `tol`, given `close`, the sum of the
/// same `n` non-negative numbers in some other order (or a few roundings
/// away).
///
/// A sum of `n` non-negative numbers is within about `n * EPSILON / 2` of the
/// exact one, relative to it, whatever the order; so two are within
/// `n * EPSILON` of each other, and where `close` is several times that from
/// `tol`, both are on the same side of it. Otherwise (or if `close` is not a
/// finite number) the sum itself is taken.
fn under(close: f64, tol: f64, n: usize, in_order: impl FnOnce() -> f64) -> bool {
    let doubt = 4.0 * (n as f64 + 8.0) * f64::EPSILON * close.max(tol);
    if (close - tol).abs() > doubt {
        close < tol
    } else {
        in_order() < tol
    }
}

/// [`personalized_pagerank`] straight from the definition, on one thread and
/// over a copy of every edge (16 bytes each): the kernel before URSA-236, kept
/// as the reference the parallel one is checked against, bit for bit.
#[doc(hidden)]
pub fn personalized_pagerank_serial(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    weights: Option<&[f64]>,
    seeds: &[u32],
    seed_weights: Option<&[f64]>,
    params: PageRankParams,
    direction: Direction,
) -> PageRank {
    let n = topo.n_nodes();
    if let Some(w) = weights {
        assert_eq!(
            w.len(),
            topo.n_edges(),
            "weights length must equal the edge count"
        );
    }
    let seeds = jumps(seeds, seed_weights);
    if n == 0 || seeds.is_empty() {
        return PageRank {
            scores: vec![0.0; n],
            iterations: 0,
            converged: true,
        };
    }
    // The edges as (from, to, weight), in row order.
    let mut arcs: Vec<(u32, u32, f64)> = Vec::new();
    match direction {
        Direction::Both => {
            let (view, w) = match weights {
                Some(w) => {
                    let (view, w) = symmetric_view_weighted(topo, w, mask);
                    (view, Some(w))
                }
                None => (symmetric_view(topo, mask), None),
            };
            let out = view.out();
            for u in 0..n as u32 {
                out.for_each_neighbor_row(u, |v, e| {
                    arcs.push((u, v, w.as_ref().map_or(1.0, |w| w[e as usize])));
                });
            }
        }
        Direction::Out | Direction::In => {
            let out = topo.out();
            for u in 0..n as u32 {
                out.for_each_neighbor_row(u, |v, e| {
                    if mask.is_none_or(|m| m.keep(e)) {
                        let w = weights.map_or(1.0, |w| w[e as usize]);
                        arcs.push(match direction {
                            Direction::In => (v, u, w),
                            _ => (u, v, w),
                        });
                    }
                });
            }
            // In row order whichever way the rows run.
            if direction == Direction::In {
                arcs.sort_by_key(|&(from, _, _)| from);
            }
        }
    }
    let mut strength = vec![0.0f64; n];
    for &(u, _, w) in &arcs {
        strength[u as usize] += w;
    }
    let d = params.damping;
    let mut rank = vec![1.0 / n as f64; n];
    let mut next = vec![0.0f64; n];
    let (mut iterations, mut delta) = (0u32, f64::NAN);
    for _ in 0..params.max_iter {
        let dangling: f64 = (0..n)
            .filter(|&v| strength[v].partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater))
            .map(|v| rank[v])
            .sum();
        next.iter_mut().for_each(|x| *x = 0.0);
        for &(u, v, w) in &arcs {
            let s = strength[u as usize];
            if s > 0.0 && w > 0.0 {
                next[v as usize] += rank[u as usize] * w / s;
            }
        }
        for x in next.iter_mut() {
            *x *= d;
        }
        let jump = d * dangling + (1.0 - d);
        for &(s, p) in &seeds {
            next[s as usize] += jump * p;
        }
        delta = next.iter().zip(&rank).map(|(a, b)| (a - b).abs()).sum();
        std::mem::swap(&mut rank, &mut next);
        iterations += 1;
        if delta < params.tol {
            break;
        }
    }
    PageRank {
        scores: rank,
        iterations,
        converged: delta < params.tol,
    }
}

/// The share of the jumps each seed takes, ascending by node: equal, or by
/// `weights`. None when no seed takes any.
fn jumps(seeds: &[u32], weights: Option<&[f64]>) -> Vec<(u32, f64)> {
    let Some(weights) = weights else {
        let mut seeds = seeds.to_vec();
        seeds.sort_unstable();
        seeds.dedup();
        let p = 1.0 / seeds.len() as f64;
        return seeds.into_iter().map(|s| (s, p)).collect();
    };
    assert_eq!(seeds.len(), weights.len(), "one weight per seed");
    let mut given: Vec<(u32, f64)> = seeds.iter().copied().zip(weights.iter().copied()).collect();
    // Added up in one order, whatever order the seeds were given in.
    given.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    // Relative to the largest, so that no sum is infinite.
    let largest = given.iter().map(|g| g.1).fold(0.0, f64::max);
    if largest <= 0.0 {
        return Vec::new();
    }
    let mut shares: Vec<(u32, f64)> = Vec::new();
    for (s, w) in given {
        let w = w / largest;
        match shares.last_mut() {
            Some(last) if last.0 == s => last.1 += w,
            _ => shares.push((s, w)),
        }
    }
    let total: f64 = shares.iter().map(|s| s.1).sum();
    for share in &mut shares {
        share.1 /= total;
    }
    shares
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> PageRankParams {
        PageRankParams {
            damping: 0.85,
            max_iter: 1000,
            tol: 1e-14,
        }
    }

    /// NetworkX 3.7: `nx.pagerank(nx.DiGraph(rows), personalization={0: 1},
    /// tol=1e-15, max_iter=1000)`.
    #[test]
    fn one_seed_on_a_small_digraph() {
        // 0 -> 1, 1 -> 2, 2 -> 0, 2 -> 3; 3 is dangling, 4 is isolated.
        let t = Topology::build(5, vec![0, 1, 2, 2], vec![1, 2, 0, 3]);
        let r = personalized_pagerank(&t, None, None, &[0], None, params(), Direction::Out);
        assert!(r.converged);
        let want = [
            0.3472749766674631,
            0.29518373016734234,
            0.25090617064224124,
            0.1066351225229533,
            0.0,
        ];
        for (got, want) in r.scores.iter().zip(want) {
            assert!((got - want).abs() < 1e-12, "{got} vs {want}");
        }
        assert!((r.scores.iter().sum::<f64>() - 1.0).abs() < 1e-12);
    }

    #[test]
    fn no_seed_is_all_zero_and_seeds_take_every_jump() {
        let t = Topology::build(3, vec![0, 1], vec![1, 2]);
        let r = personalized_pagerank(&t, None, None, &[], None, params(), Direction::Out);
        assert_eq!(r.scores, vec![0.0; 3]);
        // Nothing reaches 0 but its own jumps.
        let r = personalized_pagerank(&t, None, None, &[1, 1], None, params(), Direction::Out);
        assert_eq!(r.scores[0], 0.0);
        // In runs against the rows: from 1, back to 0.
        let r = personalized_pagerank(&t, None, None, &[1], None, params(), Direction::In);
        assert_eq!(r.scores[2], 0.0);
        assert!(r.scores[0] > 0.0);
    }

    #[test]
    fn seed_weights_are_shares() {
        let t = Topology::build(5, vec![0, 1, 2, 2], vec![1, 2, 0, 3]);
        let run = |seeds: &[u32], w: Option<&[f64]>| {
            personalized_pagerank(&t, None, None, seeds, w, params(), Direction::Out).scores
        };
        // Equal weights are none.
        assert_eq!(run(&[3, 0], Some(&[2.0, 2.0])), run(&[0, 3], None));
        // Repeats add up, and a seed of weight 0 is none.
        let want = run(&[0, 3], Some(&[3.0, 1.0]));
        assert_eq!(run(&[0, 3, 0, 1], Some(&[1.0, 1.0, 2.0, 0.0])), want);
        // NetworkX 3.7, personalization={0: 3, 3: 1}.
        let nx = [
            0.32148741510722945,
            0.2732643028411441,
            0.23227465741497372,
            0.17297362463665267,
            0.0,
        ];
        for (got, want) in want.iter().zip(nx) {
            assert!((got - want).abs() < 1e-12, "{got} vs {want}");
        }
        assert_eq!(run(&[0, 3], Some(&[0.0, 0.0])), vec![0.0; 5]);
        // Weights whose sum is past the largest number.
        let huge = [f64::MAX, f64::MAX];
        assert_eq!(run(&[0, 3], Some(&huge)), run(&[0, 3], None));
    }

    fn bits(r: &PageRank) -> (Vec<u64>, u32, bool) {
        let scores = r.scores.iter().map(|x| x.to_bits()).collect();
        (scores, r.iterations, r.converged)
    }

    /// Every way of running gives the serial kernel's scores, iterations and
    /// stop, bit for bit (URSA-236): pull or push at any budget, compact or
    /// not, on the plain and the compressed layout, relabelled or not, in
    /// every direction, masked or not, weighted (with zeros) or not, from
    /// seeds with edges and without.
    #[test]
    fn every_run_gives_the_serial_scores() {
        use crate::algo::linked::testing::next;
        use crate::topology::NodeOrder;
        // Nodes, rows, and the nodes that rows run between: a few of them
        // hubs, and the rest of the nodes isolated.
        let cases = [
            (1, 0, 1),
            (1, 3, 1),
            (9, 30, 9),
            (70, 500, 60),
            (3000, 2000, 500),
            (3000, 15_000, 2900),
            (20_000, 12_000, 15_000),
        ];
        for (case, (n, m, used)) in cases.into_iter().enumerate() {
            let rows = || {
                let mut st = case as u64;
                let mut pick = || {
                    let x = (next(&mut st) % (1 << 20)) as f64 / (1 << 20) as f64;
                    let rank = (x * x * x * used as f64) as u64;
                    // Spread over the nodes, the isolated ones between them.
                    ((rank * 7919) % n as u64) as u32
                };
                (0..m).map(|_| (pick(), pick())).unzip()
            };
            let mut st = 99;
            let weights: Vec<f64> = (0..m)
                .map(|_| match next(&mut st) % 1000 {
                    w if w < 100 => 0.0,
                    w => w as f64 / 7.0,
                })
                .collect();
            let keep: Vec<bool> = (0..m).map(|_| !next(&mut st).is_multiple_of(3)).collect();
            let mask = EdgeMask::from_bools(&keep);
            let seeds: Vec<u32> = (0..6).map(|_| (next(&mut st) % n as u64) as u32).collect();
            let shares = [0.3, 1.0, 0.0, 2.5, 7.1, 0.9];
            for (order, packed) in [
                (NodeOrder::AsGiven, false),
                (NodeOrder::InDegree, false),
                (NodeOrder::InDegree, true),
            ] {
                let (src, dst) = rows();
                let t = Topology::build_ordered(n, src, dst, order);
                let t = if packed { t.compressed(None) } else { t };
                for run in 0..36 {
                    let direction = [Direction::Out, Direction::In, Direction::Both][run % 3];
                    let mask = (run / 3 % 2 == 1).then_some(&mask);
                    let weights = (run / 6 % 2 == 1).then_some(&weights[..]);
                    let shares = (run / 6 % 2 == 1).then_some(&shares[..]);
                    let tol = [1e-3, 1e-6, 0.0][run / 12];
                    let params = PageRankParams {
                        damping: 0.85,
                        max_iter: if tol == 0.0 { 5 } else { 30 },
                        tol,
                    };
                    let want = bits(&personalized_pagerank_serial(
                        &t, mask, weights, &seeds, shares, params, direction,
                    ));
                    let budgets: &[usize] = if m <= 500 {
                        &[0, 25, 1000, BUDGET]
                    } else {
                        &[20_000, BUDGET]
                    };
                    for &budget in budgets {
                        let given = (&t, mask, weights);
                        let got = with_budget(given, &seeds, shares, params, direction, budget);
                        assert!(
                            bits(&got) == want,
                            "case {case}, {order:?}, packed {packed}, {direction:?}, masked {}, \
                             weighted {}, tol {tol}, budget {budget}",
                            mask.is_some(),
                            weights.is_some()
                        );
                    }
                }
            }
        }
    }

    /// A tolerance at an iteration's change in node order, or next to it,
    /// stops the run where the serial kernel stops, though the sum by chunks
    /// may fall on the other side of it.
    #[test]
    fn a_tolerance_at_the_change_stops_where_the_serial_kernel_does() {
        use crate::algo::linked::testing::next;
        let n = 30_000;
        let mut st = 5;
        let mut pick = || (next(&mut st) % n as u64) as u32;
        let (src, dst) = (0..90_000).map(|_| (pick(), pick())).unzip();
        let t = Topology::build(n, src, dst);
        let run = |f: fn(&Topology, PageRankParams) -> PageRank, max_iter, tol| {
            let damping = 0.85;
            f(
                &t,
                PageRankParams {
                    damping,
                    max_iter,
                    tol,
                },
            )
        };
        let serial = |t: &Topology, p| {
            personalized_pagerank_serial(t, None, None, &[7, 11], None, p, Direction::Out)
        };
        let new = |t: &Topology, p| {
            personalized_pagerank(t, None, None, &[7, 11], None, p, Direction::Out)
        };
        let mut chunked_differs = 0;
        for k in 1..25 {
            let before = run(serial, k - 1, 0.0).scores;
            let after = run(serial, k, 0.0).scores;
            let changes = after.iter().zip(&before).map(|(a, b)| (a - b).abs());
            let change: f64 = changes.sum();
            chunked_differs += usize::from(l1_delta(&after, &before) != change);
            for tol in [change.next_down(), change, change.next_up()] {
                assert_eq!(bits(&run(new, 40, tol)), bits(&run(serial, 40, tol)), "{k}");
            }
        }
        assert!(chunked_differs > 0, "the case the in-order sum is for");
    }
}
