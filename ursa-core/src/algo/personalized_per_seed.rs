//! Personalized PageRank from each of several seeds on its own (URSA-226):
//! [`personalized_pagerank`] once per seed, so the scores are its, bit for
//! bit, whatever the threads do.

use super::pagerank::{PageRank, PageRankParams};
use super::personalized::personalized_pagerank;
use super::undirected::{symmetric_view, symmetric_view_weighted};
use crate::parallel::*;
use crate::topology::{Direction, EdgeMask, Topology};

/// On a graph with at least this many edges the seeds run one after another,
/// each on every thread: side by side, each would hold its own copy of what
/// an iteration reads. On a smaller one each thread runs a seed.
const ONE_AT_A_TIME: usize = if cfg!(test) { 2_000 } else { 1 << 20 };

/// The [`personalized_pagerank`] of each of `seeds` alone, in their order.
/// `each` is given a seed's place and its run, in that order, so that a
/// caller that keeps only some of the scores holds few vectors of one per
/// node at a time.
pub fn personalized_pagerank_per_seed(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    weights: Option<&[f64]>,
    seeds: &[u32],
    params: PageRankParams,
    direction: Direction,
    mut each: impl FnMut(usize, PageRank),
) {
    // The undirected view, once for all the seeds. Unmasked and unweighted
    // the topology keeps its own.
    if direction == Direction::Both && (mask.is_some() || weights.is_some()) {
        let (view, w) = match weights {
            Some(w) => {
                let (view, w) = symmetric_view_weighted(topo, w, mask);
                (view, Some(w))
            }
            None => (symmetric_view(topo, mask), None),
        };
        let w = w.as_deref();
        return personalized_pagerank_per_seed(&view, None, w, seeds, params, Direction::Out, each);
    }
    let run = |&s: &u32| personalized_pagerank(topo, mask, weights, &[s], None, params, direction);
    let at_once = match topo.n_edges() >= ONE_AT_A_TIME {
        true => 1,
        false => current_num_threads(),
    };
    for (wave, chunk) in seeds.chunks(at_once).enumerate() {
        let runs: Vec<PageRank> = match chunk {
            [one] => vec![run(one)],
            _ => chunk.par_iter().map(run).collect(),
        };
        for (i, run) in runs.into_iter().enumerate() {
            each(wave * at_once + i, run);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_seed_is_its_own_call() {
        // Below ONE_AT_A_TIME and past it.
        for (n, m) in [(60u32, 200u32), (300, 3000)] {
            let src: Vec<u32> = (0..m).map(|e| e * 7919 % n).collect();
            let dst: Vec<u32> = (0..m).map(|e| (e * e + 3 * e + 1) % n).collect();
            let w: Vec<f64> = (0..m).map(|e| f64::from(e % 5)).collect();
            let t = Topology::build(n as usize, src, dst);
            let keep: Vec<bool> = (0..m).map(|e| e % 4 != 0).collect();
            let mask = EdgeMask::from_bools(&keep);
            let params = PageRankParams {
                damping: 0.85,
                max_iter: 50,
                tol: 1e-8,
            };
            let seeds = [5, 0, 41, 17, 3, 59, 22];
            for dir in [Direction::Out, Direction::In, Direction::Both] {
                for mask in [None, Some(&mask)] {
                    for w in [None, Some(&w[..])] {
                        let mut at = 0;
                        personalized_pagerank_per_seed(&t, mask, w, &seeds, params, dir, |i, r| {
                            assert_eq!(i, at);
                            at += 1;
                            let alone = [seeds[i]];
                            let want =
                                personalized_pagerank(&t, mask, w, &alone, None, params, dir);
                            assert_eq!(r.scores, want.scores, "{dir:?} {i}");
                            assert_eq!(r.converged, want.converged);
                        });
                        assert_eq!(at, seeds.len());
                    }
                }
            }
        }
    }
}
