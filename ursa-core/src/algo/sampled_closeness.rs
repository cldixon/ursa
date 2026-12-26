//! Closeness estimated from a sample of the nodes (URSA-106).
//!
//! Exact closeness searches from every node. Here `k` nodes are drawn, the
//! ones `betweenness` draws for the same `sample` and `seed`, and the
//! distances from every node to those `k` stand for its distances to all the
//! others (Eppstein and Wang, *Fast Approximation of Centrality*, J. Graph
//! Algorithms Appl. 2004). One search from a sampled node, along the edges
//! reversed, gives every node's distance to it at once, so the cost is `k`
//! searches however many nodes there are.
//!
//! **The estimate.** A node no edge leads to is reached by none, which takes
//! no search to know. Say the other `m` of the `n` nodes can be reached, `j`
//! of the sampled ones are among them, and a node reaches `r` of those `j` at
//! distances summing to `s`, itself never counted. Then `s / r` estimates its
//! average distance and `r / j` the share it reaches of the `m`, so `(r / j) *
//! m / (n - 1)` its share of all the others. Its score is `r / s` times that
//! share, the exact formula ([`Fold`]) read over the sample, and with every
//! node sampled the exact score, bit for bit. (`r / k` estimates the share
//! too, but on a graph with many isolated nodes how many of them the sample
//! holds then moves every score: by 11% on average with 64 sampled on an R-MAT
//! graph a third isolated.) A node that reaches none of the sampled nodes
//! scores 0.
//!
//! **The error.** By Hoeffding's inequality, which holds for a draw without
//! replacement, the average of `r` distances between 0 and `D` is off by more
//! than `eps * D` with probability at most `2 exp(-2 r eps²)`, and the share
//! `r / j` by more than `eps` with at most `2 exp(-2 j eps²)`. Over `n` nodes
//! at once, for those with `r = j`, all are within both with probability 95%
//! at `eps = sqrt(ln(4n / 0.05) / 2j)` ([`ClosenessSample::error`]). With `r`
//! a quarter of `j` the first is twice as wide.
//!
//! **The unweighted searches** run 64 to a pass, one bit of a `u64` each, as
//! the exact kernel's do, but it keeps a sum per source and this one a sum per
//! node. A sample is few passes over a large graph, so the passes run one
//! after another and the threads share each: one set of arrays, not one per
//! thread. A level with few edges to read is pushed from its frontier; one
//! with many is pulled, each node reading its own neighbours until it has
//! every bit it lacks. The sums are integers, so neither the schedule nor that
//! choice changes any bit.
//!
//! **The weighted searches** give the same distances however they run
//! ([`dijkstra_distances`]), and are added up in the order the sources were
//! drawn, so those sums do not depend on the threads either.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

use super::betweenness::sample_sources;
use super::bfs::{dijkstra_distances, dijkstra_handing_over};
use super::closeness::{closeness_weighted_directed, Fold};
use super::delta_stepping::Handover;
use crate::parallel::*;
use crate::topology::{Adjacency, Direction, EdgeMask, Topology};

/// Searches per unweighted pass: one bit of a `u64` each.
pub(super) const BATCH: usize = 64;
/// The frontier nodes one task pushes from, or commits.
const PUSH_CHUNK: usize = 1 << 10;
/// The nodes one task of a pass over every node reads.
pub(super) const NODE_CHUNK: usize = if cfg!(test) { 16 } else { 1 << 14 };
/// A level whose frontier has fewer nodes and edges than this runs on the
/// calling thread: a graph with long paths has many such levels.
pub(super) const PARALLEL_MIN: usize = if cfg!(test) { 32 } else { 1 << 12 };
/// A level is pulled when its frontier has more than one in this many of the
/// graph's edges.
pub(super) const PULL_SHARE: usize = 16;
/// On a graph with at least this many edges a weighted search runs on every
/// thread, one search at a time; on a smaller one each thread runs its own.
pub(super) const SHARED_SEARCH_MIN: usize = if cfg!(test) { 2_000 } else { 1 << 20 };

/// Closeness estimated from a sample: [`closeness_sampled`].
#[derive(Debug, Clone)]
pub struct ClosenessSample {
    /// The estimate for each node.
    pub scores: Vec<f64>,
    /// The nodes sampled.
    pub sources: usize,
    /// Those of them that an edge leads to, along the direction asked: the
    /// ones the scores rest on.
    pub reachable: usize,
    /// The longest distance from any node to a sampled one.
    pub longest: f64,
}

impl ClosenessSample {
    /// Whether every node was sampled, so that the scores are exact.
    pub fn is_exact(&self) -> bool {
        self.sources == self.scores.len()
    }

    /// With `reachable` sampled nodes to go by on a graph of `nodes`, the
    /// `eps` for which at 95% confidence every node's share of the nodes it
    /// reaches is within `eps` of the exact one, and its average distance
    /// within `eps` times the graph's longest distance if it reaches every
    /// one of those.
    pub fn error(reachable: usize, nodes: usize) -> f64 {
        // A sampled node goes by one fewer, itself.
        let by = reachable.saturating_sub(1).max(1) as f64;
        ((4.0 * nodes as f64 / 0.05).ln() / (2.0 * by)).sqrt()
    }
}

/// [`closeness_directed`], or with `weights` [`closeness_weighted_directed`],
/// estimated from the fraction `sample` of the nodes, which `seed` picks: the
/// nodes `betweenness` samples for the two, at least one. `sample` of 1 gives
/// the exact scores, bit for bit.
///
/// `O(k · (n + m))` for `k` sampled nodes, and 48 bytes per node beside the
/// graph (unweighted).
pub fn closeness_sampled(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    dir: Direction,
    wf_improved: bool,
    sample: f64,
    seed: Option<u64>,
) -> ClosenessSample {
    let sources = sample_sources(topo, Some(sample), seed);
    if let (Some(w), true) = (weights, sources.len() == topo.n_nodes()) {
        // The same scores but for the last bits, as the estimate adds the
        // weights up in another order.
        return ClosenessSample {
            scores: closeness_weighted_directed(topo, w, mask, dir, wf_improved),
            sources: sources.len(),
            reachable: sources.len(),
            longest: 0.0,
        };
    }
    match mask {
        // A pass reads an edge many times: test the mask once.
        Some(m) => {
            let kept = topo.kept_edges(m);
            let weights = weights.map(|w| kept.gather(w));
            estimate(
                &kept.topology,
                weights.as_deref(),
                dir,
                wf_improved,
                &sources,
            )
        }
        None => estimate(topo, weights, dir, wf_improved, &sources),
    }
}

/// The estimate from the distinct nodes `sources`.
fn estimate(
    topo: &Topology,
    weights: Option<&[f64]>,
    dir: Direction,
    wf_improved: bool,
    sources: &[u32],
) -> ClosenessSample {
    if let Some(w) = weights {
        assert_eq!(
            w.len(),
            topo.n_edges(),
            "weights length must equal the edge count"
        );
    }
    // `dir` leads from a node to those it is scored by, so a search that
    // starts at one of those goes the other way.
    let back = match dir {
        Direction::Out => Direction::In,
        Direction::In => Direction::Out,
        Direction::Both => Direction::Both,
    };
    // Whether any other node can reach `v`: if not, a search from it finds
    // nothing.
    let ways = adjacencies(topo, back);
    let reachable = |v: u32| ways.iter().flatten().any(|a| a.degree(v) > 0);
    let live: Vec<u32> = sources.iter().copied().filter(|&s| reachable(s)).collect();
    let n = topo.n_nodes();
    let all_live = (0..n as u32)
        .into_par_iter()
        .filter(|&v| reachable(v))
        .count();
    // The score of `v`, `own` when it is one of `live` itself. `j / m` of the
    // module's docs scales the other nodes down to the sample; with every node
    // sampled it is 1, and the product and the quotient are both exact.
    let score = |v: usize, own: bool, reached: u32, sum: f64| {
        let fold = match wf_improved {
            true => {
                let j = live.len() - usize::from(own);
                let m = all_live - usize::from(reachable(v as u32));
                Fold::Scaled {
                    others: j as f64 * (n - 1) as f64 / m as f64,
                }
            }
            false => Fold::Closeness,
        };
        fold.closeness_of(f64::from(reached), sum)
    };
    let finish = |sum: &(dyn Fn(usize) -> f64 + Sync), reached: &(dyn Fn(usize) -> u32 + Sync)| {
        let mut scores: Vec<f64> = (0..n)
            .into_par_iter()
            .map(|v| score(v, false, reached(v), sum(v)))
            .collect();
        // A sampled node is not one of its own others.
        for &s in &live {
            let v = s as usize;
            scores[v] = score(v, true, reached(v), sum(v));
        }
        scores
    };
    let (scores, longest) = match weights {
        None => {
            let mut passes = Passes::new(topo, dir, back);
            for batch in live.chunks(BATCH) {
                passes.run(batch);
            }
            let sum = |v: usize| passes.sum[v].load(Relaxed) as f64;
            let reached = |v: usize| passes.reached[v].load(Relaxed);
            (finish(&sum, &reached), passes.longest as f64)
        }
        Some(w) => {
            let totals = weighted_totals(topo, w, back, &live);
            let sum = |v: usize| totals.0[v].0;
            let reached = |v: usize| totals.0[v].1;
            (finish(&sum, &reached), totals.1)
        }
    };
    ClosenessSample {
        scores,
        sources: sources.len(),
        reachable: live.len(),
        longest,
    }
}

/// The adjacencies `dir` walks.
pub(super) fn adjacencies(topo: &Topology, dir: Direction) -> [Option<&Adjacency>; 2] {
    match dir {
        Direction::Out => [Some(topo.out()), None],
        Direction::In => [Some(topo.incoming()), None],
        Direction::Both => [Some(topo.out()), Some(topo.incoming())],
    }
}

/// Run `f` over the pieces of `list` and join the nodes it returns; on every
/// thread when `parallel`.
pub(super) fn over_pieces(
    list: &[u32],
    parallel: bool,
    f: impl Fn(&[u32]) -> Vec<u32> + Sync + Send,
) -> Vec<u32> {
    if parallel {
        let parts: Vec<Vec<u32>> = list.par_chunks(PUSH_CHUNK).map(f).collect();
        parts.concat()
    } else {
        f(list)
    }
}

/// The unweighted searches, 64 to a pass, and what they add up to at each
/// node. Bit `i` of a word belongs to source `i` of the pass. The words are
/// all zero between passes.
pub(super) struct Passes<'a> {
    /// The adjacencies the searches go along.
    push: [Option<&'a Adjacency>; 2],
    /// Those adjacencies reversed: where a node is reached from.
    pull: [Option<&'a Adjacency>; 2],
    pub(super) edges: usize,
    /// A node's searches so far, and those that reach it on this level; side
    /// by side, as a push reads one and then writes the other.
    pub(super) state: Vec<[AtomicU64; 2]>,
    /// The searches that reached a node on the level before.
    pub(super) frontier: Vec<AtomicU64>,
    /// The sum of the distances found at each node, and how many.
    sum: Vec<AtomicU64>,
    reached: Vec<AtomicU32>,
    longest: u64,
}

/// A node's first word in [`Passes::state`]: the searches that have reached it.
/// The second is the ones that reach it on this level.
pub(super) const SEEN: usize = 0;

impl<'a> Passes<'a> {
    pub(super) fn new(topo: &'a Topology, dir: Direction, back: Direction) -> Self {
        let zeros = || -> Vec<AtomicU64> {
            let nodes = (0..topo.n_nodes()).into_par_iter();
            nodes.map(|_| AtomicU64::new(0)).collect()
        };
        let nodes = || (0..topo.n_nodes()).into_par_iter();
        Passes {
            push: adjacencies(topo, back),
            pull: adjacencies(topo, dir),
            edges: topo.n_edges() * if dir == Direction::Both { 2 } else { 1 },
            state: nodes().map(|_| Default::default()).collect(),
            frontier: zeros(),
            sum: zeros(),
            reached: nodes().map(|_| AtomicU32::new(0)).collect(),
            longest: 0,
        }
    }

    /// Search from `sources`, distinct and at most 64.
    fn run(&mut self, sources: &[u32]) {
        debug_assert!(sources.len() <= BATCH);
        let all = u64::MAX >> (BATCH - sources.len());
        for (i, &s) in sources.iter().enumerate() {
            self.state[s as usize][SEEN].store(1 << i, Relaxed);
            self.frontier[s as usize].store(1 << i, Relaxed);
        }
        let mut list = sources.to_vec();
        let mut touched = vec![list.clone()];
        let mut level = 1u64;
        loop {
            let edges = self.edges_at(&list);
            let parallel = edges.max(list.len()) >= PARALLEL_MIN;
            let next = if edges > self.edges / PULL_SHARE {
                self.pull(all)
            } else {
                over_pieces(&list, parallel, |piece| self.push(piece))
            };
            over_pieces(&list, parallel, |piece| {
                for &v in piece {
                    self.frontier[v as usize].store(0, Relaxed);
                }
                Vec::new()
            });
            if next.is_empty() {
                break;
            }
            let parallel = next.len() >= PARALLEL_MIN;
            touched.push(over_pieces(&next, parallel, |p| self.commit(p, level)));
            self.longest = self.longest.max(level);
            level += 1;
            list = next;
        }
        for nodes in &touched {
            over_pieces(nodes, nodes.len() >= PARALLEL_MIN, |piece| {
                for &v in piece {
                    self.state[v as usize][SEEN].store(0, Relaxed);
                }
                Vec::new()
            });
        }
    }

    /// The edges a push from `list` reads.
    pub(super) fn edges_at(&self, list: &[u32]) -> usize {
        let ways = || self.push.iter().flatten();
        let degree = |&v: &u32| ways().map(|a| a.degree(v) as usize).sum::<usize>();
        if list.len() < PARALLEL_MIN {
            list.iter().map(degree).sum()
        } else {
            let parts = list.par_chunks(PUSH_CHUNK);
            parts.map(|p| p.iter().map(degree).sum::<usize>()).sum()
        }
    }

    /// Hand the words of the frontier nodes `piece` to their neighbours;
    /// returns the nodes this call was the first to give a bit on this level.
    pub(super) fn push(&self, piece: &[u32]) -> Vec<u32> {
        let mut found = Vec::new();
        for &v in piece {
            let word = self.frontier[v as usize].load(Relaxed);
            for adj in self.push.iter().flatten() {
                adj.for_each_neighbor(v, |w| {
                    let [seen, next] = &self.state[w as usize];
                    let new = word & !seen.load(Relaxed);
                    if new != 0
                        && new & !next.load(Relaxed) != 0
                        && next.fetch_or(new, Relaxed) == 0
                    {
                        found.push(w);
                    }
                });
            }
        }
        found
    }

    /// Give every node the words of the frontier nodes it is reached from;
    /// returns the nodes given a bit. `all` has the bit of every search.
    pub(super) fn pull(&self, all: u64) -> Vec<u32> {
        let pieces = self.state.par_chunks(NODE_CHUNK).enumerate();
        let parts: Vec<Vec<u32>> = pieces
            .map(|(piece, states)| {
                let mut found = Vec::new();
                for (i, [seen, next]) in states.iter().enumerate() {
                    let missing = all & !seen.load(Relaxed);
                    if missing == 0 {
                        continue;
                    }
                    let w = (piece * NODE_CHUNK + i) as u32;
                    let mut new = 0u64;
                    for adj in self.pull.iter().flatten() {
                        let mut gather = |v: u32| {
                            new |= self.frontier[v as usize].load(Relaxed) & missing;
                            new == missing
                        };
                        if adj.any_neighbor(w, &mut gather) {
                            break;
                        }
                    }
                    if new != 0 {
                        next.store(new, Relaxed);
                        found.push(w);
                    }
                }
                found
            })
            .collect();
        parts.concat()
    }

    /// Make the nodes `piece`, reached on `level`, the frontier, and add that
    /// distance up; returns those that no search had reached before. No other
    /// call has the same nodes, so nothing here needs to be one atomic step.
    pub(super) fn commit(&self, piece: &[u32], level: u64) -> Vec<u32> {
        let mut first = Vec::new();
        for &v in piece {
            let i = v as usize;
            let [seen, next] = &self.state[i];
            let new = next.load(Relaxed);
            next.store(0, Relaxed);
            let before = seen.load(Relaxed);
            if before == 0 {
                first.push(v);
            }
            seen.store(before | new, Relaxed);
            self.frontier[i].store(new, Relaxed);
            let found = new.count_ones();
            let (sum, reached) = (&self.sum[i], &self.reached[i]);
            sum.store(sum.load(Relaxed) + level * u64::from(found), Relaxed);
            reached.store(reached.load(Relaxed) + found, Relaxed);
        }
        first
    }
}

/// For each node, the sum of its distances to the nodes `sources` and how many
/// of them it has one to, itself left out, by searches from them along `back`;
/// and the longest of the distances.
fn weighted_totals(
    topo: &Topology,
    weights: &[f64],
    back: Direction,
    sources: &[u32],
) -> (Vec<(f64, u32)>, f64) {
    let mut totals = vec![(0.0f64, 0u32); topo.n_nodes()];
    let mut longest = 0.0f64;
    let shared = topo.n_edges() >= SHARED_SEARCH_MIN;
    let at_once = if shared { 1 } else { current_num_threads() };
    for wave in sources.chunks(at_once) {
        let found: Vec<Vec<f64>> = if shared {
            vec![dijkstra_distances(topo, weights, wave[0], back)]
        } else {
            let alone = Handover::after(u64::MAX);
            wave.par_iter()
                .map(|&s| dijkstra_handing_over(topo, weights, s, back, alone))
                .collect()
        };
        let farthest: Vec<f64> = totals
            .par_chunks_mut(NODE_CHUNK)
            .enumerate()
            .map(|(piece, totals)| {
                let mut far = 0.0f64;
                let lo = piece * NODE_CHUNK;
                for (dist, &s) in found.iter().zip(wave) {
                    for (i, (sum, reached)) in totals.iter_mut().enumerate() {
                        let d = dist[lo + i];
                        if d.is_finite() && lo + i != s as usize {
                            *sum += d;
                            *reached += 1;
                            far = far.max(d);
                        }
                    }
                }
                far
            })
            .collect();
        longest = farthest.into_iter().fold(longest, f64::max);
    }
    (totals, longest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::algo::closeness_directed;

    const DIRECTIONS: [Direction; 3] = [Direction::Out, Direction::In, Direction::Both];

    /// Seeded draws of whole numbers below a bound (a 64-bit congruential
    /// generator, its high bits).
    struct Draws(u64);

    impl Draws {
        fn below(&mut self, bound: usize) -> usize {
            self.0 = self.0.wrapping_mul(6364136223846793005);
            self.0 = self.0.wrapping_add(1442695040888963407);
            (self.0 >> 33) as usize % bound
        }
    }

    /// `m` edges over `n` nodes drawn at random, a weight for each (some of
    /// them 0) and a mask that keeps about two in three.
    fn random(n: usize, m: usize, seed: u64) -> (Topology, Vec<f64>, EdgeMask) {
        let mut rng = Draws(seed);
        let mut ends = || (0..m).map(|_| rng.below(n) as u32).collect::<Vec<_>>();
        let t = Topology::build(n, ends(), ends());
        let weights = (0..m).map(|_| rng.below(9) as f64 * 0.3).collect();
        let keep: Vec<bool> = (0..m).map(|_| rng.below(3) != 0).collect();
        (t, weights, EdgeMask::from_bools(&keep))
    }

    fn exact(
        t: &Topology,
        w: Option<&[f64]>,
        mask: Option<&EdgeMask>,
        dir: Direction,
        wf: bool,
    ) -> Vec<f64> {
        match w {
            Some(w) => closeness_weighted_directed(t, w, mask, dir, wf),
            None => closeness_directed(t, mask, dir, wf),
        }
    }

    #[test]
    fn every_node_sampled_is_the_exact_score() {
        // Dense and sparse (many nodes reach little), and past the size at
        // which a weighted search runs on every thread. `estimate` itself,
        // as `closeness_sampled` hands a full weighted sample to the exact
        // kernel.
        for (n, m, seed) in [(150, 900, 1), (300, 330, 2), (130, 2_500, 3), (1, 1, 4)] {
            let (t, w, mask) = random(n, m, seed);
            let kept = t.kept_edges(&mask);
            let kept_w = kept.gather(&w);
            let mut every: Vec<u32> = (0..n as u32).collect();
            every.reverse();
            for dir in DIRECTIONS {
                for wf in [true, false] {
                    for (t, w) in [(&t, &w), (&kept.topology, &kept_w)] {
                        let got = estimate(t, None, dir, wf, &every);
                        assert_eq!(
                            got.scores,
                            exact(t, None, None, dir, wf),
                            "{n} {dir:?} {wf}"
                        );
                        assert!(got.is_exact());
                        // Weights add up in another order.
                        let got = estimate(t, Some(w), dir, wf, &every).scores;
                        let want = exact(t, Some(w), None, dir, wf);
                        for (v, (g, x)) in got.iter().zip(&want).enumerate() {
                            assert!((g - x).abs() <= 1e-12 * x, "{n} {dir:?} {wf} {v}: {g} {x}");
                        }
                    }
                }
            }
            for (w, mask) in [(None, None), (Some(&w[..]), Some(&mask))] {
                let got = closeness_sampled(&t, w, mask, Direction::Out, true, 1.0, None);
                assert_eq!(got.scores, exact(&t, w, mask, Direction::Out, true));
            }
        }
    }

    /// The scores from one search per node, by the formula in the module's
    /// words: each node to the sampled ones, along `dir`.
    fn by_node(t: &Topology, w: Option<&[f64]>, dir: Direction, sources: &[u32]) -> Vec<f64> {
        (0..t.n_nodes() as u32)
            .map(|v| {
                let dist: Vec<f64> = match w {
                    Some(w) => dijkstra_distances(t, w, v, dir),
                    None => {
                        let hops = crate::algo::bfs_distances(t, v, dir);
                        let far = |&d: &i32| if d < 0 { f64::INFINITY } else { f64::from(d) };
                        hops.iter().map(far).collect()
                    }
                };
                let back = match dir {
                    Direction::Out => Direction::In,
                    Direction::In => Direction::Out,
                    Direction::Both => Direction::Both,
                };
                let counts = |s: u32| {
                    let mut linked = false;
                    t.for_each_neighbor(s, back, None, |_| linked = true);
                    linked && s != v
                };
                let others: Vec<u32> = sources.iter().copied().filter(|&s| counts(s)).collect();
                let all = (0..t.n_nodes() as u32).filter(|&s| counts(s)).count() as f64;
                let scale = others.len() as f64 * (t.n_nodes() - 1) as f64 / all;
                let to: Vec<f64> = others.iter().map(|&s| dist[s as usize]).collect();
                let reached: Vec<f64> = to.into_iter().filter(|d| d.is_finite()).collect();
                let (r, s) = (reached.len() as f64, reached.iter().sum::<f64>());
                if s > 0.0 {
                    (r / s) * (r / scale)
                } else {
                    0.0
                }
            })
            .collect()
    }

    #[test]
    fn a_node_is_scored_by_its_distances_to_the_sample() {
        // On a directed graph a search along the wrong way fails this.
        for (n, m, seed) in [(200, 700, 5), (400, 420, 6), (150, 2_600, 7)] {
            let (t, w, mask) = random(n, m, seed);
            let kept = t.kept_edges(&mask);
            let kept_w = kept.gather(&w);
            for dir in DIRECTIONS {
                for share in [0.004, 0.1, 0.6] {
                    let sources = sample_sources(&t, Some(share), Some(seed));
                    let run = |w: Option<&[f64]>, mask| {
                        closeness_sampled(&t, w, mask, dir, true, share, Some(seed))
                    };
                    let want = by_node(&t, None, dir, &sources);
                    assert_eq!(run(None, None).scores, want, "{n} {dir:?} {share}");
                    let want = by_node(&kept.topology, None, dir, &sources);
                    assert_eq!(run(None, Some(&mask)).scores, want, "{n} {dir:?} {share}");
                    let cases = [
                        (run(Some(&w), None), by_node(&t, Some(&w), dir, &sources)),
                        (
                            run(Some(&w), Some(&mask)),
                            by_node(&kept.topology, Some(&kept_w), dir, &sources),
                        ),
                    ];
                    for (got, want) in cases {
                        assert_eq!(got.sources, sources.len());
                        for (g, x) in got.scores.iter().zip(want) {
                            assert!((g - x).abs() <= 1e-12 * x, "{n} {dir:?} {share}: {g} {x}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_directed_line_by_hand() {
        // 0 -> 1 -> 2 -> 3, sampled at 3 and 1.
        let t = Topology::build(4, vec![0, 1, 2], vec![1, 2, 3]);
        let out = estimate(&t, None, Direction::Out, true, &[3, 1]);
        // Nodes 1, 2 and 3 can be reached. 0 is 3 and 1 away from the two
        // sampled: average 2, all of the 3 others. 1, sampled itself, is 2
        // away from the other: all of 2 nodes in 3. 2 is 1 away from one of
        // the two: half of 2 nodes in 3. 3 reaches nothing.
        let third = 1.0 / 3.0;
        assert_eq!(out.scores, [0.5, third, third, 0.0]);
        assert_eq!((out.sources, out.reachable, out.longest), (2, 2, 3.0));
        let into = estimate(&t, None, Direction::In, false, &[3, 1]);
        assert_eq!(into.scores, [0.0, 0.0, 1.0, 0.5]);
        // Nothing is reached along 'in' from 3, the end of the line.
        assert_eq!((into.sources, into.reachable, into.longest), (2, 1, 2.0));
    }

    #[test]
    fn estimates_are_within_the_stated_error() {
        // Connected graphs, so that every node reaches the whole sample: a
        // cycle with chords. Unscaled, a score is 1 / the average distance.
        let n = 700;
        let (chords, _, _) = random(n, 700, 11);
        let (mut src, mut dst): (Vec<u32>, Vec<u32>) =
            (0..n as u32).map(|v| (v, (v + 1) % n as u32)).unzip();
        for u in 0..n as u32 {
            for &v in chords.out().neighbors(u) {
                src.push(u);
                dst.push(v);
            }
        }
        let mut rng = Draws(12);
        let w: Vec<f64> = src.iter().map(|_| 0.5 + rng.below(100) as f64).collect();
        let t = Topology::build(n, src, dst);
        for dir in DIRECTIONS {
            for w in [None, Some(&w[..])] {
                let want = exact(&t, w, None, dir, false);
                let mut mean = Vec::new();
                for share in [0.05, 0.15, 0.5] {
                    let mut total = 0.0;
                    for seed in 0..6 {
                        let got = closeness_sampled(&t, w, None, dir, false, share, Some(seed));
                        let within = ClosenessSample::error(got.reachable, n) * got.longest;
                        for (g, x) in got.scores.iter().zip(&want) {
                            let off = (1.0 / g - 1.0 / x).abs();
                            assert!(off <= within, "{dir:?} {share} {seed}: {off} {within}");
                            total += off;
                        }
                    }
                    mean.push(total);
                }
                // More of a sample is closer.
                assert!(mean[0] > mean[1] && mean[1] > mean[2], "{mean:?}");
            }
        }
    }

    #[test]
    fn long_paths_and_the_smallest_graphs() {
        assert!(closeness_sampled(
            &Topology::build(0, vec![], vec![]),
            None,
            None,
            Direction::Out,
            true,
            0.5,
            None
        )
        .scores
        .is_empty());
        // Never a level worth sharing, over several passes.
        let n = 3000u32;
        let t = Topology::build(n as usize, (1..n).collect(), (0..n - 1).collect());
        let sources = sample_sources(&t, Some(0.05), None);
        let got = closeness_sampled(&t, None, None, Direction::Both, true, 0.05, None);
        for v in [0u32, 1234, n - 1] {
            let others = sources.iter().filter(|&&s| s != v);
            let far: u64 = others.clone().map(|&s| u64::from(s.abs_diff(v))).sum();
            assert_eq!(got.scores[v as usize], others.count() as f64 / far as f64);
        }
    }
}
