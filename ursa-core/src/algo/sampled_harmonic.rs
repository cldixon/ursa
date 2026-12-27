//! Harmonic centrality estimated from a sample of the nodes (URSA-226), as
//! [`super::sampled_closeness`] estimates closeness, from the same nodes and
//! by the same searches.
//!
//! **The estimate.** The score of a node `v` is the sum over the other nodes
//! `u` of `1 / d(v, u)`, where the distance is measured along `dir` from `v`:
//! `Out` is the way from `v` to `u`. One search from `u` along the edges
//! *reversed* gives `d(v, u)` for every `v` at once. So with `k` of the `n`
//! nodes drawn, each search from one of them runs against `dir`, and `v`'s
//! estimate is `n / k` times the sum of `1 / d(v, s)` over the drawn `s`; `v`
//! itself, if drawn, adds nothing, as it adds nothing to the exact score. A
//! node is drawn with probability `k / n`, so the mean of the estimate over
//! all draws is the exact score: it is unbiased, for every node, however the
//! graph is connected. (Closeness is a ratio, whose estimate is not.)
//!
//! **The error.** The estimate is `n` times the mean of `k` numbers between 0
//! and `1 / shortest`, the shortest distance above 0 (1 without weights). By
//! Hoeffding's inequality, which holds for a draw without replacement, that
//! mean is off by more than `eps / shortest` with probability at most
//! `2 exp(-2 k eps²)`; so over `n` nodes at once, all are within it with
//! probability 95% at `eps = sqrt(ln(2n / 0.05) / 2k)`
//! ([`HarmonicSample::error`]).
//!
//! **One result.** A node's terms are added level by level within a pass and
//! pass by pass (weighted: in the order the sources were drawn), whatever the
//! threads do. The exact kernel adds them in another order, so a sample of
//! every node is handed to it.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use super::betweenness::sample_sources;
use super::bfs::{dijkstra_distances, dijkstra_handing_over};
use super::closeness::{harmonic, harmonic_weighted};
use super::delta_stepping::Handover;
use super::sampled_closeness::PULL_SHARE;
use super::sampled_closeness::{adjacencies, over_pieces, Nodes, Passes, BATCH, PARALLEL_MIN};
use super::sampled_closeness::{NODE_CHUNK, SEEN, SHARED_SEARCH_MIN};
use crate::parallel::*;
use crate::topology::{Direction, EdgeMask, Topology};

/// Harmonic centrality estimated from a sample: [`harmonic_sampled`].
#[derive(Debug, Clone)]
pub struct HarmonicSample {
    /// The estimate for each node.
    pub scores: Vec<f64>,
    /// The nodes sampled.
    pub sources: usize,
    /// The shortest distance above 0 from any node to a sampled one; `None`
    /// if there is none, and for a sample of every node, which is exact.
    pub shortest: Option<f64>,
}

impl HarmonicSample {
    /// Whether every node was sampled, so that the scores are exact.
    pub fn is_exact(&self) -> bool {
        self.sources == self.scores.len()
    }

    /// The `eps` for which, at 95% confidence, the estimates from `sources`
    /// of `nodes` nodes are all within `eps * nodes / shortest` of the exact
    /// scores.
    pub fn error(sources: usize, nodes: usize) -> f64 {
        let k = sources.max(1) as f64;
        ((2.0 * nodes as f64 / 0.05).ln() / (2.0 * k)).sqrt()
    }
}

/// [`harmonic`], or with `weights` [`harmonic_weighted`], estimated from the
/// fraction `sample` of the nodes, which `seed` picks: the nodes
/// `betweenness` and `closeness` sample for the two, at least one. `sample`
/// of 1 gives the exact scores, bit for bit.
///
/// `O(k · (n + m))` for `k` sampled nodes, and 56 bytes per node beside the
/// graph (unweighted).
pub fn harmonic_sampled(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    dir: Direction,
    sample: f64,
    seed: Option<u64>,
) -> HarmonicSample {
    let sources = sample_sources(topo, Some(sample), seed);
    if sources.len() == topo.n_nodes() {
        return HarmonicSample {
            scores: match weights {
                Some(w) => harmonic_weighted(topo, w, mask, dir),
                None => harmonic(topo, mask, dir),
            },
            sources: sources.len(),
            shortest: None,
        };
    }
    match mask {
        // A pass reads an edge many times: test the mask once.
        Some(m) => {
            let kept = topo.kept_edges(m);
            let weights = weights.map(|w| kept.gather(w));
            estimate(&kept.topology, weights.as_deref(), dir, &sources)
        }
        None => estimate(topo, weights, dir, &sources),
    }
}

/// The estimate from the distinct nodes `sources`.
fn estimate(
    topo: &Topology,
    weights: Option<&[f64]>,
    dir: Direction,
    sources: &[u32],
) -> HarmonicSample {
    if let Some(w) = weights {
        assert_eq!(
            w.len(),
            topo.n_edges(),
            "weights length must equal the edge count"
        );
    }
    let back = match dir {
        Direction::Out => Direction::In,
        Direction::In => Direction::Out,
        Direction::Both => Direction::Both,
    };
    // A search from a node none leads to finds nothing; it counts in `k`.
    let ways = adjacencies(topo, back);
    let live = |s: &u32| ways.iter().flatten().any(|a| a.degree(*s) > 0);
    let live: Vec<u32> = sources.iter().copied().filter(live).collect();
    let (mut scores, shortest) = match weights {
        None => unweighted_sums(topo, dir, back, &live),
        Some(w) => weighted_sums(topo, w, back, &live),
    };
    let (n, k) = (topo.n_nodes() as f64, sources.len() as f64);
    scores.par_iter_mut().for_each(|x| *x = *x * n / k);
    HarmonicSample {
        scores,
        sources: sources.len(),
        shortest,
    }
}

/// For each node, the sum of 1 / its distance to each of `sources` that it
/// reaches along `dir`, and the shortest of the distances.
///
/// The searches are [`Passes`]', stepped here to read off each level the
/// searches that reached a node on it, which are its frontier word.
fn unweighted_sums(
    topo: &Topology,
    dir: Direction,
    back: Direction,
    sources: &[u32],
) -> (Vec<f64>, Option<f64>) {
    // The bits of an `f64`: a node is on one piece of a level's list, so no
    // two threads add to one.
    let zeros = (0..topo.n_nodes()).into_par_iter();
    let sums: Vec<AtomicU64> = zeros.map(|_| AtomicU64::new(0)).collect();
    let passes = Passes::new(topo, dir, back);
    let mut any = false;
    for batch in sources.chunks(BATCH) {
        let all = u64::MAX >> (BATCH - batch.len());
        for (i, &s) in batch.iter().enumerate() {
            passes.state[s as usize][SEEN].store(1 << i, Relaxed);
            passes.frontier[s as usize].store(1 << i, Relaxed);
        }
        let mut list = Nodes::of(vec![batch.to_vec()]);
        let mut touched = vec![Nodes::of(vec![batch.to_vec()])];
        let mut level = 1u64;
        while list.len > 0 {
            let (edges, pieces) = passes.by_edges(&list);
            let parallel = edges.max(list.len) >= PARALLEL_MIN;
            let next = if edges > passes.edges / PULL_SHARE {
                passes.pull(all)
            } else {
                over_pieces(&pieces, parallel, |piece| passes.push(piece))
            };
            over_pieces(&pieces, parallel, |piece| {
                for &v in piece {
                    passes.frontier[v as usize].store(0, Relaxed);
                }
                Vec::new()
            });
            if next.len == 0 {
                break;
            }
            any = true;
            let commit = |piece: &[u32]| {
                let first = passes.commit(piece, level);
                for &v in piece {
                    let found = passes.frontier[v as usize].load(Relaxed).count_ones();
                    let sum = &sums[v as usize];
                    let more = f64::from(found) / level as f64;
                    sum.store(
                        (f64::from_bits(sum.load(Relaxed)) + more).to_bits(),
                        Relaxed,
                    );
                }
                first
            };
            touched.push(over_pieces(
                &next.pieces(),
                next.len >= PARALLEL_MIN,
                commit,
            ));
            level += 1;
            list = next;
        }
        for nodes in &touched {
            over_pieces(&nodes.pieces(), nodes.len >= PARALLEL_MIN, |piece| {
                for &v in piece {
                    passes.state[v as usize][SEEN].store(0, Relaxed);
                }
                Vec::new()
            });
        }
    }
    let sums = sums.into_par_iter().map(|x| f64::from_bits(x.into_inner()));
    (sums.collect(), any.then_some(1.0))
}

/// [`unweighted_sums`] by weight. A distance of 0 adds nothing, as in the
/// exact score.
fn weighted_sums(
    topo: &Topology,
    weights: &[f64],
    back: Direction,
    sources: &[u32],
) -> (Vec<f64>, Option<f64>) {
    let mut sums = vec![0.0f64; topo.n_nodes()];
    let mut shortest = f64::INFINITY;
    // On a large graph a search runs on every thread, one at a time; on a
    // smaller one each thread runs its own. The distances are the same.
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
        let nearest: Vec<f64> = sums
            .par_chunks_mut(NODE_CHUNK)
            .enumerate()
            .map(|(piece, sums)| {
                let lo = piece * NODE_CHUNK;
                let mut near = f64::INFINITY;
                for dist in &found {
                    for (sum, &d) in sums.iter_mut().zip(&dist[lo..]) {
                        if d > 0.0 && d.is_finite() {
                            *sum += 1.0 / d;
                            near = near.min(d);
                        }
                    }
                }
                near
            })
            .collect();
        shortest = nearest.into_iter().fold(shortest, f64::min);
    }
    (sums, shortest.is_finite().then_some(shortest))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIRECTIONS: [Direction; 3] = [Direction::Out, Direction::In, Direction::Both];

    /// `m` edges over `n` nodes, a weight for each (some 0) and a mask.
    fn random(n: usize, m: usize, seed: u64) -> (Topology, Vec<f64>, EdgeMask) {
        let mut x = seed;
        let mut below = |bound: usize| {
            x = x.wrapping_mul(6364136223846793005);
            x = x.wrapping_add(1442695040888963407);
            (x >> 33) as usize % bound
        };
        let mut ends = || (0..m).map(|_| below(n) as u32).collect::<Vec<_>>();
        let t = Topology::build(n, ends(), ends());
        let weights = (0..m).map(|_| below(9) as f64 * 0.3).collect();
        let keep: Vec<bool> = (0..m).map(|_| below(3) != 0).collect();
        (t, weights, EdgeMask::from_bools(&keep))
    }

    /// The estimate by its definition: a search from each node along `dir`.
    fn by_node(t: &Topology, w: &[f64], dir: Direction, sources: &[u32]) -> Vec<f64> {
        let n = t.n_nodes();
        let score = |v: u32| {
            let dist = dijkstra_distances(t, w, v, dir);
            let to = sources.iter().map(|&s| dist[s as usize]);
            let sum: f64 = to.filter(|&d| d > 0.0).map(|d| 1.0 / d).sum();
            sum * n as f64 / sources.len() as f64
        };
        (0..n as u32).map(score).collect()
    }

    fn assert_close(got: &[f64], want: &[f64], what: &str) {
        for (v, (g, x)) in got.iter().zip(want).enumerate() {
            assert!((g - x).abs() <= 1e-12 * x.max(1.0), "{what}, {v}: {g} {x}");
        }
    }

    #[test]
    fn a_node_is_scored_by_its_distances_to_the_sample() {
        // On a directed graph a search along the wrong way fails this. More
        // than 64 sources, for a second pass, and past SHARED_SEARCH_MIN.
        for (n, m, seed) in [(200, 700, 5), (400, 420, 6), (150, 2_600, 7)] {
            let (t, w, mask) = random(n, m, seed);
            let ones = vec![1.0; m];
            let kept = t.kept_edges(&mask);
            for dir in DIRECTIONS {
                for share in [0.004, 0.1, 0.6] {
                    let sources = sample_sources(&t, Some(share), Some(seed));
                    for (w, given) in [(&ones, None), (&w, Some(&w[..]))] {
                        let what = format!("{n} {dir:?} {share} {}", given.is_some());
                        let got = harmonic_sampled(&t, given, None, dir, share, Some(seed));
                        assert_eq!(got.sources, sources.len());
                        assert_close(&got.scores, &by_node(&t, w, dir, &sources), &what);
                        let got = harmonic_sampled(&t, given, Some(&mask), dir, share, Some(seed));
                        let want = by_node(&kept.topology, &kept.gather(w), dir, &sources);
                        assert_close(&got.scores, &want, &what);
                    }
                }
            }
        }
    }

    #[test]
    fn every_node_sampled_is_the_exact_score() {
        let (t, w, mask) = random(130, 500, 2);
        let every: Vec<u32> = (0..130).collect();
        for dir in DIRECTIONS {
            let got = harmonic_sampled(&t, None, Some(&mask), dir, 1.0, None);
            assert!(got.is_exact());
            assert_eq!(got.scores, harmonic(&t, Some(&mask), dir));
            let got = harmonic_sampled(&t, Some(&w), None, dir, 1.0, Some(3));
            assert_eq!(got.scores, harmonic_weighted(&t, &w, None, dir));
            // The estimate comes to the same, but for the last bits.
            assert_close(
                &estimate(&t, None, dir, &every).scores,
                &harmonic(&t, None, dir),
                "unweighted",
            );
            assert_close(
                &estimate(&t, Some(&w), dir, &every).scores,
                &harmonic_weighted(&t, &w, None, dir),
                "weighted",
            );
        }
    }

    /// The mean over many seeds is the exact score, within 5 standard errors
    /// of the mean at every node, on a graph with isolated nodes and nodes
    /// that reach little; and every single estimate is within its bound.
    #[test]
    fn the_estimate_is_unbiased() {
        let (t, w, _) = random(90, 150, 9);
        let runs = 3000u64;
        for dir in DIRECTIONS {
            for weights in [None, Some(&w[..])] {
                let exact = harmonic_sampled(&t, weights, None, dir, 1.0, None).scores;
                let (mut sum, mut squares) = (vec![0.0; 90], vec![0.0; 90]);
                for seed in 0..runs {
                    let got = harmonic_sampled(&t, weights, None, dir, 0.1, Some(seed));
                    assert_eq!(got.sources, 9);
                    for (v, x) in got.scores.iter().enumerate() {
                        sum[v] += x;
                        squares[v] += x * x;
                    }
                }
                let runs = runs as f64;
                for v in 0..90 {
                    let mean = sum[v] / runs;
                    let variance = (squares[v] / runs - mean * mean).max(0.0);
                    let error = (variance / runs).sqrt();
                    assert!(
                        (mean - exact[v]).abs() <= 5.0 * error + 1e-9,
                        "{dir:?} {} {v}: {mean} {} {error}",
                        weights.is_some(),
                        exact[v]
                    );
                }
            }
        }
    }

    #[test]
    fn the_bound_holds() {
        let (t, w, _) = random(300, 1500, 4);
        for weights in [None, Some(&w[..])] {
            let exact = harmonic_sampled(&t, weights, None, Direction::Out, 1.0, None).scores;
            for seed in 0..40 {
                let got = harmonic_sampled(&t, weights, None, Direction::Out, 0.5, Some(seed));
                let most = 300.0 / got.shortest.unwrap();
                let within = HarmonicSample::error(got.sources, 300) * most;
                for (g, x) in got.scores.iter().zip(&exact) {
                    assert!((g - x).abs() <= within, "{seed}: {g} {x} {within}");
                }
            }
        }
    }

    #[test]
    fn no_edges_no_nodes_and_a_self_loop() {
        let none = harmonic_sampled(
            &Topology::build(0, vec![], vec![]),
            None,
            None,
            Direction::Out,
            0.5,
            None,
        );
        assert!(none.scores.is_empty() && none.is_exact());
        // A self-loop is at no distance.
        let t = Topology::build(4, vec![0, 1, 2, 3], vec![0, 1, 2, 3]);
        for w in [None, Some(&[1.0; 4][..])] {
            let got = harmonic_sampled(&t, w, None, Direction::Out, 0.5, None);
            assert_eq!(got.scores, [0.0; 4]);
            assert_eq!(got.shortest, None);
        }
    }
}
