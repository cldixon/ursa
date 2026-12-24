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
//! Serial: every node's inflow is added in edge-row order, so the scores are
//! the same on every run.

use super::pagerank::{PageRank, PageRankParams};
use super::undirected::{symmetric_view, symmetric_view_weighted};
use crate::topology::{Direction, EdgeMask, Topology};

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
}
