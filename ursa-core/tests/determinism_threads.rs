//! Determinism across rayon thread-pool sizes (#76).
//!
//! The #40 work made the parallel kernels' outputs independent of execution order
//! (fixed-order f64 reductions, order-independent Louvain tie-breaks, seeded
//! sampled betweenness). The rest of the suite checks a *single* thread count,
//! which cannot catch a non-associative parallel reduction — that only diverges as
//! the pool size varies. Here each determinism-sensitive kernel runs on one fixed
//! graph across several `num_threads` values and every result must be bit-identical
//! (exact `==`, not approximate) to the single-threaded run. This locks the #40
//! guarantees against future parallelization work silently reintroducing order
//! dependence.
//!
//! Gated on the `rayon` feature: without it there is no thread pool to vary, and the
//! kernels run through the serial fallback (`ursa-core::parallel`) — whose whole point
//! is to produce the *same* bytes. The per-kernel unit tests, which assert exact
//! expected values, cover that serial path when the suite is run with
//! `--no-default-features`; this cross-pool-size test only has meaning with `rayon` on.
#![cfg(feature = "rayon")]

use rayon::ThreadPoolBuilder;
use ursa_core::algo::{
    betweenness, betweenness_weighted, closeness_directed, closeness_sampled,
    closeness_weighted_directed, clustering_coefficient, connected_components_strong,
    connected_components_weak, harmonic, harmonic_weighted, label_propagation, layout_fa2,
    layout_fa2_multilevel, layout_fr, louvain, louvain_weighted, pagerank, pagerank_pull,
    pagerank_weighted, pagerank_with_budget, personalized_pagerank, personalized_pagerank_serial,
    symmetric_view_weighted, triangle_count, Fa2Multilevel, Fa2Params, LayoutParams,
    MultilevelParams, PageRankParams,
};
use ursa_core::algo::{
    bfs_distances, fa2_grow, layout_layers, layout_rings, Fa2State, LayersParams, RingsParams,
    WarmParams, NO_LEVEL,
};
use ursa_core::topology::{Direction, NodeOrder};
use ursa_core::{EdgeMask, Topology};

/// A deterministic pseudo-random directed graph via a hand-rolled LCG, so the test
/// pulls in no RNG dependency and the graph is identical on every run and platform.
fn seeded_graph(n: usize, m: usize) -> Topology {
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        // High bits have the best distribution for an LCG.
        (state >> 33) as u32
    };
    let mut src = Vec::with_capacity(m);
    let mut dst = Vec::with_capacity(m);
    for _ in 0..m {
        src.push(next() % n as u32);
        dst.push(next() % n as u32);
    }
    Topology::build(n, src, dst)
}

/// Run `f` on a fresh rayon pool pinned to exactly `threads` workers.
fn on_pool<T: Send>(threads: usize, f: impl FnOnce() -> T + Send) -> T {
    ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .expect("thread pool builds")
        .install(f)
}

/// Thread counts to cross-check. 1 is the reference; the rest must match it. 3 is
/// deliberately non-power-of-two so an uneven work split can't hide a bug.
const THREADS: [usize; 4] = [2, 3, 4, 8];

#[test]
fn pagerank_is_thread_count_independent() {
    let t = seeded_graph(400, 4000);
    let params = PageRankParams {
        damping: 0.85,
        max_iter: 100,
        tol: 1e-12,
    };
    let reference = on_pool(1, || pagerank(&t, None, params).scores);
    for &threads in &THREADS {
        assert_eq!(
            on_pool(threads, || pagerank(&t, None, params).scores),
            reference,
            "pagerank diverged at {threads} threads"
        );
    }
}

/// Personalized PageRank gives the serial kernel's bits on any thread count
/// (URSA-236), in every direction, weighted or not.
#[test]
fn personalized_pagerank_is_thread_count_independent() {
    let t = seeded_graph(20_000, 150_000);
    let weights: Vec<f64> = (0..t.n_edges())
        .map(|e| (e * 7919 % 1000) as f64 / 7.0)
        .collect();
    let params = PageRankParams {
        damping: 0.85,
        max_iter: 100,
        tol: 1e-9,
    };
    for direction in [Direction::Out, Direction::In, Direction::Both] {
        for w in [None, Some(&weights[..])] {
            let seeds = [3, 1999];
            let want = personalized_pagerank_serial(&t, None, w, &seeds, None, params, direction);
            for threads in [1, 2, 3, 4, 8] {
                let got = on_pool(threads, || {
                    personalized_pagerank(&t, None, w, &seeds, None, params, direction)
                });
                assert_eq!(got, want, "{direction:?} at {threads} threads");
            }
        }
    }
}

/// Unmasked PageRank is one function of the graph and the parameters
/// (URSA-69): whichever way it runs (a pull over its own sorted
/// in-neighbours or over a compressed transpose, or propagation blocking in
/// chunks of any budget, down to one edge per chunk), on the plain or the
/// compressed layout, on any thread count, it gives the bits of the pull
/// over in-segments sorted by source.
#[test]
fn unmasked_pagerank_is_one_function_of_the_graph() {
    let params = PageRankParams {
        damping: 0.85,
        max_iter: 30,
        tol: 1e-12,
    };
    // `m` rows over `n` node slots, skewed towards a few nodes scattered
    // over the ids: hubs with more out-edges than a small chunk holds,
    // parallel edges, self-loops, and (with `spare`) slots never used.
    let rows = |n: u32, m: usize, spare: u32| {
        let mut st: u64 = 0x5EED;
        let mut pick = move || {
            st = st
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let x = (st >> 33) as f64 / (1u64 << 31) as f64;
            let rank = (x * x * x * (n - spare) as f64) as u64;
            (rank.wrapping_mul(0x9E37_79B9) % n as u64) as u32
        };
        (0..m)
            .map(|e| {
                let s = pick();
                (s, if e % 16 == 5 { s } else { pick() })
            })
            .unzip::<u32, u32, Vec<u32>, Vec<u32>>()
    };
    // (nodes, rows, slots never used, budgets): one edge per chunk only on
    // the small graph; the default budget pulls, the others push.
    let cases: [(u32, usize, u32, &[Option<usize>]); 3] = [
        (200, 600, 0, &[None, Some(10), Some(300)]),
        (400, 4000, 0, &[None, Some(2000), Some(15_000)]),
        (
            6000,
            60_000,
            2000,
            &[None, Some(50_000), Some(250_000), Some(700_000)],
        ),
    ];
    for (n, m, spare, budgets) in cases {
        for order in [NodeOrder::AsGiven, NodeOrder::InDegree] {
            let build = || {
                let (src, dst) = rows(n, m, spare);
                Topology::build_ordered(n as usize, src, dst, order)
            };
            let reference = on_pool(1, || {
                pagerank_pull(&build().with_sorted_segments(), params).scores
            });
            for threads in [1, 2, 3, 4, 8] {
                for &budget in budgets {
                    let got = on_pool(threads, || {
                        let run = |t: &Topology| match budget {
                            None => pagerank(t, None, params).scores,
                            Some(bytes) => pagerank_with_budget(t, params, bytes).scores,
                        };
                        // Fresh topologies: nothing built on another pool.
                        (run(&build()), run(&build().compressed(None)))
                    });
                    let what = format!("{n} nodes, {order:?}, {threads} threads, {budget:?}");
                    assert!(got.0 == reference, "plain: {what}");
                    assert!(got.1 == reference, "compressed: {what}");
                }
            }
        }
    }
}

#[test]
fn symmetric_views_are_thread_count_independent() {
    // The `direction="both"` views, each built on the pool under test (a fresh
    // topology per pool, so the lazy undirected CSR is built there too), and
    // PageRank over them.
    let params = PageRankParams {
        damping: 0.85,
        max_iter: 100,
        tol: 1e-12,
    };
    let run = || {
        let t = seeded_graph(2000, 100_000);
        let w: Vec<f64> = (0..t.n_edges()).map(|e| (e % 7) as f64 + 0.5).collect();
        let sym = t.symmetric();
        let (wsym, sw) = symmetric_view_weighted(&t, &w, None);
        (
            sym.out().targets.clone(),
            wsym.out().targets.clone(),
            sw.clone(),
            pagerank(sym, None, params).scores,
            pagerank_weighted(&wsym, &sw, None, params).scores,
        )
    };
    let reference = on_pool(1, run);
    for &threads in &THREADS {
        assert!(
            on_pool(threads, run) == reference,
            "symmetric views diverged at {threads} threads"
        );
    }
}

#[test]
fn triangles_and_clustering_are_thread_count_independent() {
    // On a fresh topology per pool, with no transpose and no undirected view
    // built, so the oriented lists are gathered from the out-adjacency on
    // the pool under test (URSA-43); unmasked and masked.
    let run = || {
        let t = seeded_graph(2000, 100_000);
        let keep: Vec<bool> = (0..t.n_edges()).map(|e| e % 3 != 0).collect();
        let mask = EdgeMask::from_bools(&keep);
        let bits = |c: Vec<f64>| c.into_iter().map(f64::to_bits).collect::<Vec<_>>();
        (
            triangle_count(&t, None),
            triangle_count(&t, Some(&mask)),
            bits(clustering_coefficient(&t, None)),
            bits(clustering_coefficient(&t, Some(&mask))),
            t.undirected().targets.clone(),
        )
    };
    let reference = on_pool(1, run);
    for &threads in &THREADS {
        assert!(
            on_pool(threads, run) == reference,
            "triangles or clustering diverged at {threads} threads"
        );
    }
}

#[test]
fn betweenness_full_is_thread_count_independent() {
    let t = seeded_graph(300, 2500);
    let reference = on_pool(1, || betweenness(&t, None, None, None));
    for &threads in &THREADS {
        assert_eq!(
            on_pool(threads, || betweenness(&t, None, None, None)),
            reference,
            "full betweenness diverged at {threads} threads"
        );
    }
}

#[test]
fn betweenness_sampled_is_thread_count_independent() {
    // Sampled + seeded: the #54 guarantee is that a fixed seed pins the sampled
    // source set and the result regardless of how many threads process it.
    let t = seeded_graph(400, 4000);
    let reference = on_pool(1, || betweenness(&t, None, Some(0.25), Some(42)));
    for &threads in &THREADS {
        assert_eq!(
            on_pool(threads, || betweenness(&t, None, Some(0.25), Some(42))),
            reference,
            "sampled betweenness diverged at {threads} threads"
        );
    }
}

#[test]
fn betweenness_small_samples_are_thread_count_independent() {
    // Few sources: fewer 64-source chunks than threads, so the multi-threaded runs
    // take the per-source schedule (sources of one chunk in parallel, folded in
    // source order) while the single-threaded reference takes the per-chunk one —
    // they must still agree exactly. 0.1 is one chunk, 0.4 is three; the dense
    // graph exercises the parallel block fold, the sparse one the reached-set fold.
    for (n, m) in [(400, 4000), (2000, 1500)] {
        let t = seeded_graph(n, m);
        let w: Vec<f64> = (0..m).map(|e| 1.0 + (e % 7) as f64 * 0.5).collect();
        for frac in [0.1, 0.4] {
            let reference = on_pool(1, || betweenness(&t, None, Some(frac), Some(42)));
            let reference_w = on_pool(1, || {
                betweenness_weighted(&t, &w, None, Some(frac), Some(42))
            });
            for &threads in &THREADS {
                assert_eq!(
                    on_pool(threads, || betweenness(&t, None, Some(frac), Some(42))),
                    reference,
                    "sampled betweenness (n={n}, {frac}) diverged at {threads} threads"
                );
                assert_eq!(
                    on_pool(threads, || {
                        betweenness_weighted(&t, &w, None, Some(frac), Some(42))
                    }),
                    reference_w,
                    "weighted betweenness (n={n}, {frac}) diverged at {threads} threads"
                );
            }
        }
    }
}

#[test]
fn closeness_and_harmonic_are_thread_count_independent() {
    // Unweighted closeness runs 64 sources per pass (#422); each pass writes its
    // own 64 output slots, so the result must not depend on how passes are spread
    // over workers. Every direction, masked and not, and a node count that is not
    // a multiple of 64.
    for (n, m) in [(400, 4000), (3001, 2500)] {
        let t = seeded_graph(n, m);
        let keep: Vec<bool> = (0..m).map(|e| e % 3 != 1).collect();
        let mask = ursa_core::EdgeMask::from_bools(&keep);
        for dir in [Direction::Out, Direction::In, Direction::Both] {
            for mask in [None, Some(&mask)] {
                let reference = on_pool(1, || closeness_directed(&t, mask, dir, true));
                let reference_harmonic = on_pool(1, || harmonic(&t, mask, dir));
                for &threads in &THREADS {
                    assert_eq!(
                        on_pool(threads, || closeness_directed(&t, mask, dir, true)),
                        reference,
                        "closeness (n={n}, {dir:?}, masked={}) diverged at {threads} threads",
                        mask.is_some()
                    );
                    assert_eq!(
                        on_pool(threads, || harmonic(&t, mask, dir)),
                        reference_harmonic,
                        "harmonic (n={n}, {dir:?}, masked={}) diverged at {threads} threads",
                        mask.is_some()
                    );
                }
            }
        }
    }
}

#[test]
fn sampled_closeness_is_thread_count_independent() {
    // The threads share each pass of 64 searches, pushed or pulled a level at
    // a time, and weighted searches run one per thread or, on the last graph,
    // one at a time on every thread (URSA-106).
    let all = [Direction::Out, Direction::In, Direction::Both];
    for (n, m, share, dirs) in [
        (400, 4000, 0.4, &all[..]),
        (9_001, 7_000, 0.01, &all[..]),
        (6_000, 40_000, 0.01, &all[..]),
        (5_000, 1_060_000, 0.0007, &all[..1]),
    ] {
        let t = seeded_graph(n, m);
        let w: Vec<f64> = (0..m).map(|e| (e % 11) as f64 * 0.7).collect();
        let keep: Vec<bool> = (0..m).map(|e| e % 3 != 1).collect();
        let mask = ursa_core::EdgeMask::from_bools(&keep);
        for &dir in dirs {
            for (mask, w) in [
                (None, None),
                (Some(&mask), None),
                (None, Some(&w[..])),
                (Some(&mask), Some(&w[..])),
            ] {
                let run = || {
                    let c = closeness_sampled(&t, w, mask, dir, true, share, Some(9));
                    (c.scores, c.longest)
                };
                let reference = on_pool(1, run);
                for &threads in &THREADS {
                    assert_eq!(
                        on_pool(threads, run),
                        reference,
                        "sampled closeness (n={n}, {dir:?}, masked={}, weighted={}) diverged at \
                         {threads} threads",
                        mask.is_some(),
                        w.is_some()
                    );
                }
            }
        }
    }
}

#[test]
fn weighted_closeness_and_harmonic_are_thread_count_independent() {
    // Weighted closeness sums f64 distances; the reached-set fold must give the
    // same bytes however sources are spread over workers.
    // Every direction, masked and not, with zero weights among them; the
    // weights and mask are gathered into slot order in parallel (URSA-41),
    // over several gather chunks on the largest graph.
    for (n, m) in [(400, 4000), (3000, 2500), (150, 140_000)] {
        let t = seeded_graph(n, m);
        let w: Vec<f64> = (0..m).map(|e| (e % 11) as f64 * 0.75).collect();
        let keep: Vec<bool> = (0..m).map(|e| e % 3 != 1).collect();
        let mask = ursa_core::EdgeMask::from_bools(&keep);
        for dir in [Direction::Out, Direction::In, Direction::Both] {
            for mask in [None, Some(&mask)] {
                let run = || closeness_weighted_directed(&t, &w, mask, dir, true);
                let run_harmonic = || harmonic_weighted(&t, &w, mask, dir);
                let reference = on_pool(1, run);
                let reference_harmonic = on_pool(1, run_harmonic);
                for &threads in &THREADS {
                    assert_eq!(
                        on_pool(threads, run),
                        reference,
                        "weighted closeness (n={n}, {dir:?}, masked={}) diverged at {threads} \
                         threads",
                        mask.is_some()
                    );
                    assert_eq!(
                        on_pool(threads, run_harmonic),
                        reference_harmonic,
                        "weighted harmonic (n={n}, {dir:?}, masked={}) diverged at {threads} \
                         threads",
                        mask.is_some()
                    );
                }
            }
        }
    }
}

#[test]
fn louvain_is_thread_count_independent() {
    let t = seeded_graph(400, 4000);
    let reference = on_pool(1, || louvain(&t, None, 1.0, Some(7), false));
    for &threads in &THREADS {
        assert_eq!(
            on_pool(threads, || louvain(&t, None, 1.0, Some(7), false)),
            reference,
            "louvain diverged at {threads} threads"
        );
    }
}

#[test]
fn louvain_weighted_large_is_thread_count_independent() {
    // Large enough (> 2^16 edges) for the working graph to be built in parallel
    // chunks, with inexact weights so any change in summation order would show.
    let t = seeded_graph(20_000, 100_000);
    let w: Vec<f64> = (0..t.n_edges())
        .map(|i| ((i % 89) as f64 + 1.0).sqrt() / 7.0)
        .collect();
    let reference = on_pool(1, || louvain_weighted(&t, &w, None, 1.0, Some(7), false));
    for &threads in &THREADS {
        assert_eq!(
            on_pool(threads, || louvain_weighted(
                &t,
                &w,
                None,
                1.0,
                Some(7),
                false
            )),
            reference,
            "weighted louvain diverged at {threads} threads"
        );
    }
}

/// Modularity (γ = 1) of `comm` over `t`'s kept edges, read as undirected.
fn modularity(t: &Topology, w: Option<&[f64]>, keep: Option<&[bool]>, comm: &[u32]) -> f64 {
    let k = comm.iter().max().map_or(0, |&c| c as usize + 1);
    let (mut tot, mut intra, mut m2) = (vec![0.0f64; k], 0.0f64, 0.0f64);
    let out = t.out();
    for u in 0..t.n_nodes() as u32 {
        for (&v, &e) in out.neighbors(u).iter().zip(out.edge_ids(u)) {
            if keep.is_some_and(|k| !k[e as usize]) {
                continue;
            }
            let wt = w.map_or(1.0, |w| w[e as usize]);
            let (cu, cv) = (comm[u as usize] as usize, comm[v as usize] as usize);
            tot[cu] += wt;
            tot[cv] += wt;
            m2 += 2.0 * wt;
            if cu == cv {
                intra += 2.0 * wt;
            }
        }
    }
    intra / m2 - tot.iter().map(|t| (t / m2) * (t / m2)).sum::<f64>()
}

/// Parallel Louvain (#387): the same labels, and so the same modularity bits,
/// on 1, 2, 3, 4 and 8 threads; unweighted and with inexact weights, masked
/// and not, on a graph whose runs hold hundreds of nodes each (so decisions
/// really are split across threads) and with nodes no kept edge touches (the
/// compact path).
#[test]
fn louvain_parallel_is_thread_count_independent() {
    let n = 60_000;
    let t = seeded_graph(n, 150_000);
    let w: Vec<f64> = (0..t.n_edges())
        .map(|i| ((i % 89) as f64 + 1.0).sqrt() / 7.0)
        .collect();
    // Keep two edges in three, and none touching the top tenth of the nodes,
    // which leaves them isolated.
    let out = t.out();
    let mut keep = vec![false; t.n_edges()];
    for u in 0..n as u32 {
        for (&v, &e) in out.neighbors(u).iter().zip(out.edge_ids(u)) {
            keep[e as usize] = e % 3 != 1 && u < (n as u32 * 9 / 10) && v < (n as u32 * 9 / 10);
        }
    }
    let mask = ursa_core::EdgeMask::from_bools(&keep);
    for weighted in [false, true] {
        for masked in [false, true] {
            let ws = weighted.then_some(w.as_slice());
            let m = masked.then_some(&mask);
            let run = || match ws {
                Some(w) => louvain_weighted(&t, w, m, 1.0, Some(7), true),
                None => louvain(&t, m, 1.0, Some(7), true),
            };
            let q = |comm: &[u32]| {
                modularity(&t, ws, masked.then_some(keep.as_slice()), comm).to_bits()
            };
            let reference = on_pool(1, run);
            assert!(*reference.iter().max().unwrap() > 0);
            for &threads in &THREADS {
                let got = on_pool(threads, run);
                assert_eq!(
                    got, reference,
                    "parallel louvain (weighted {weighted}, masked {masked}) diverged at \
                     {threads} threads"
                );
                assert_eq!(q(&got), q(&reference));
            }
        }
    }
}

#[test]
fn label_propagation_is_thread_count_independent() {
    let t = seeded_graph(400, 4000);
    let reference = on_pool(1, || label_propagation(&t, None, 20, Some(7), false).labels);
    for &threads in &THREADS {
        assert_eq!(
            on_pool(threads, || label_propagation(&t, None, 20, Some(7), false)
                .labels),
            reference,
            "label propagation diverged at {threads} threads"
        );
    }
}

/// Parallel label propagation (#453): the same labels on 1, 2, 3, 4 and 8
/// threads, masked and not, on graphs whose runs hold hundreds of nodes each
/// (so votes really are split across threads), one sparse enough to keep many
/// communities and one with nodes no kept edge touches (the compact path).
#[test]
fn label_propagation_parallel_is_thread_count_independent() {
    let n = 60_000;
    for m in [70_000, 150_000] {
        let t = seeded_graph(n, m);
        // Keep two edges in three, and none touching the top tenth of the
        // nodes, which leaves them isolated.
        let out = t.out();
        let mut keep = vec![false; t.n_edges()];
        for u in 0..n as u32 {
            for (&v, &e) in out.neighbors(u).iter().zip(out.edge_ids(u)) {
                keep[e as usize] = e % 3 != 1 && u < (n as u32 * 9 / 10) && v < (n as u32 * 9 / 10);
            }
        }
        let mask = ursa_core::EdgeMask::from_bools(&keep);
        for masked in [false, true] {
            let mask = masked.then_some(&mask);
            let run = || label_propagation(&t, mask, 20, Some(7), true).labels;
            let reference = on_pool(1, run);
            assert_ne!(
                reference,
                label_propagation(&t, mask, 20, Some(7), false).labels
            );
            for &threads in &THREADS {
                assert_eq!(
                    on_pool(threads, run),
                    reference,
                    "parallel label propagation ({m} edges, masked {masked}) diverged at \
                     {threads} threads"
                );
            }
        }
    }
}

/// Layout, across thread counts.
///
/// The kernels where determinism took deliberate design rather than falling out of
/// the existing shape. Three things had to be arranged for it, and each one is a
/// property this test would catch the loss of:
///
/// 1. **Attraction gathers.** The natural force formulation scatters (iterate
///    edges, push to both endpoints), and a scatter's result depends on the order
///    threads happen to write in.
/// 2. **The quadtree is a pure function of the positions.** Built from a Morton
///    sort rather than by insertion, so its shape — and therefore the order
///    repulsion is summed in — cannot depend on scheduling.
/// 3. **ForceAtlas2's global reductions run serially**, in index order. They feed
///    back into every node's step size, so a parallel reduction there would make
///    the *whole* layout thread-dependent through one shared scalar.
///
/// Exact equality, like every other kernel here — approximate equality would pass
/// while the property silently rotted.
#[test]
fn layout_fr_is_thread_count_independent() {
    let topo = seeded_graph(400, 1600);
    let params = LayoutParams {
        // Fewer iterations than the default: enough that any order dependence has
        // compounded well past f32 rounding, few enough to keep the test quick.
        iterations: 40,
        seed: Some(99),
        ..LayoutParams::default()
    };
    let baseline = on_pool(1, || layout_fr(&topo, None, params));
    for threads in [2, 3, 4, 8] {
        let got = on_pool(threads, || layout_fr(&topo, None, params));
        assert_eq!(got.0, baseline.0, "x diverged on {threads} threads");
        assert_eq!(got.1, baseline.1, "y diverged on {threads} threads");
    }
}

/// Rings and layers (#436) are serial, so the pool cannot reach them; this
/// holds them to that if either is ever parallelised. Levels are distances
/// from two seeds, with the unreached nodes left without one.
#[test]
fn layout_rings_and_layers_are_thread_count_independent() {
    let topo = seeded_graph(2000, 5000);
    let (a, b) = (
        bfs_distances(&topo, 0, Direction::Both),
        bfs_distances(&topo, 1000, Direction::Both),
    );
    let level: Vec<u32> = a
        .iter()
        .zip(&b)
        .map(|(&a, &b)| match (a, b) {
            (-1, -1) => NO_LEVEL,
            (-1, d) | (d, -1) => d as u32,
            (a, b) => a.min(b) as u32,
        })
        .collect();
    let adj = topo.undirected();
    let run = || {
        (
            layout_rings(adj, &level, RingsParams::default()),
            layout_layers(adj, &level, LayersParams::default()),
        )
    };
    let bits = |v: &[f32]| -> Vec<u32> { v.iter().map(|f| f.to_bits()).collect() };
    let baseline = on_pool(1, run);
    assert!(baseline.0 .0.iter().all(|v| v.is_finite()));
    for threads in [2, 3, 4, 8] {
        let got = on_pool(threads, run);
        for (name, got, want) in [
            ("rings x", &got.0 .0, &baseline.0 .0),
            ("rings y", &got.0 .1, &baseline.0 .1),
            ("layers x", &got.1 .0, &baseline.1 .0),
            ("layers y", &got.1 .1, &baseline.1 .1),
        ] {
            assert_eq!(
                bits(got),
                bits(want),
                "{name} diverged on {threads} threads"
            );
        }
    }
}

#[test]
fn layout_fa2_is_thread_count_independent() {
    let topo = seeded_graph(400, 1600);
    let params = Fa2Params {
        iterations: 40,
        seed: Some(99),
        ..Fa2Params::default()
    };
    let baseline = on_pool(1, || layout_fa2(&topo, None, params));
    for threads in [2, 3, 4, 8] {
        let got = on_pool(threads, || layout_fa2(&topo, None, params));
        assert_eq!(got.0, baseline.0, "x diverged on {threads} threads");
        assert_eq!(got.1, baseline.1, "y diverged on {threads} threads");
    }
}

/// LinLog mode, across thread counts.
///
/// Worth its own case because `ln` is the one transcendental in the force laws.
/// It is *not* claimed to be bit-identical across platforms — libm's last bit is
/// an implementation detail — but on one machine it must still be independent of
/// the pool size, since that is a property of the summation order rather than of
/// the function being summed.
#[test]
fn layout_fa2_lin_log_is_thread_count_independent() {
    let topo = seeded_graph(300, 1200);
    let params = Fa2Params {
        iterations: 30,
        lin_log: true,
        seed: Some(3),
        ..Fa2Params::default()
    };
    let baseline = on_pool(1, || layout_fa2(&topo, None, params));
    for threads in [2, 4, 8] {
        let got = on_pool(threads, || layout_fa2(&topo, None, params));
        assert_eq!(got.0, baseline.0, "x diverged on {threads} threads");
        assert_eq!(got.1, baseline.1, "y diverged on {threads} threads");
    }
}

/// Coarse-to-fine ForceAtlas2, across thread counts: the hierarchy (built
/// serially in index order, its coarse rows gathered per coarse node), every
/// level's ForceAtlas2, and the prolongation between them. Stepped in uneven
/// budgets too, as the graph view steps it, which must end on the same bits.
#[test]
fn layout_fa2_multilevel_is_thread_count_independent() {
    // Sparse enough to leave isolated nodes, which leave the hierarchy, and
    // big enough for several levels.
    let topo = seeded_graph(3000, 4000);
    let params = MultilevelParams {
        coarsest_nodes: 40,
        coarsest_iterations: 60,
        max_iterations: 20,
        fa2: Fa2Params {
            seed: Some(11),
            ..MultilevelParams::default().fa2
        },
        ..MultilevelParams::default()
    };
    let run = || {
        let one = layout_fa2_multilevel(&topo, None, params);
        let adj = topo.undirected();
        let mut ml = Fa2Multilevel::new(adj, params);
        assert!(ml.coarse_levels() >= 3, "levels {:?}", ml.level_sizes());
        let mut budgets = [0.5, 3.0, 0.05, 9.0].iter().cycle();
        while !ml.is_done() {
            ml.step(adj, *budgets.next().unwrap());
        }
        (one, ml.into_positions())
    };
    let (baseline, stepped) = on_pool(1, run);
    assert_eq!(baseline, stepped, "stepped differs from one call");
    for threads in [2, 3, 4, 8] {
        let (got, got_stepped) = on_pool(threads, run);
        assert_eq!(got.0, baseline.0, "x diverged on {threads} threads");
        assert_eq!(got.1, baseline.1, "y diverged on {threads} threads");
        assert_eq!(
            got_stepped, baseline,
            "stepped diverged on {threads} threads"
        );
    }
}

/// Coarse-to-fine ForceAtlas2 drawn a level at a time (#497), across thread
/// counts: the final positions are those of one call, whatever is read of
/// each level on the way down, and every level's nodes, masses, parents and
/// heaviest merged edges are the same bits on any thread count. Lean, as
/// the graph view's worker makes it, so the weights a level's edges are
/// read from are made again on the way.
#[test]
fn layout_fa2_multilevel_by_level_is_thread_count_independent() {
    // Dense enough that a lean hierarchy lets go of its first levels'
    // weights.
    let topo = seeded_graph(2500, 40_000);
    let params = MultilevelParams {
        coarsest_nodes: 40,
        coarsest_iterations: 60,
        max_iterations: 20,
        fa2: Fa2Params {
            seed: Some(11),
            ..MultilevelParams::default().fa2
        },
        ..MultilevelParams::default()
    };
    type Level = (usize, Vec<u32>, Vec<u32>, Vec<u32>, Vec<u32>, Vec<u32>);
    let bits = |v: &[f32]| v.iter().map(|f| f.to_bits()).collect::<Vec<u32>>();
    let run = || {
        let adj = topo.undirected();
        let mut ml = Fa2Multilevel::new_lean(adj, params);
        assert!(ml.coarse_levels() >= 3, "levels {:?}", ml.level_sizes());
        let mut levels: Vec<Level> = Vec::new();
        let mut budgets = [0.5, 3.0, 0.05, 9.0].iter().cycle();
        loop {
            ml.step_level(adj, *budgets.next().unwrap());
            // Each level at its last iteration, before it is let go.
            if ml.level_finished() || ml.is_done() {
                let (x, y) = ml.level_positions();
                let xy = [bits(x), bits(y)].concat();
                let mass = bits(&ml.level_mass(adj));
                let parents = ml.parents_below().unwrap_or_default();
                let e = ml.level_edges(adj, 500);
                levels.push((
                    ml.level(),
                    xy,
                    mass,
                    parents,
                    [e.src, e.dst].concat(),
                    bits(&e.weight),
                ));
            }
            if ml.is_done() {
                break;
            }
        }
        (levels, ml.into_positions())
    };
    let (levels, stepped) = on_pool(1, run);
    let one = on_pool(1, || layout_fa2_multilevel(&topo, None, params));
    assert_eq!(stepped, one, "a level at a time differs from one call");
    assert_eq!(levels.len(), levels[0].0 + 1);
    for threads in [2, 3, 4, 8] {
        let (got, got_stepped) = on_pool(threads, run);
        assert_eq!(got_stepped, one, "positions diverged on {threads} threads");
        assert!(got == levels, "a level diverged on {threads} threads");
    }
}

/// The edges of `seeded_graph(n, m)`, to build a graph that grows from it.
fn seeded_edges(n: usize, m: usize) -> (Vec<u32>, Vec<u32>) {
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 33) as u32
    };
    let (mut src, mut dst) = (Vec::with_capacity(m), Vec::with_capacity(m));
    for _ in 0..m {
        src.push(next() % n as u32);
        dst.push(next() % n as u32);
    }
    (src, dst)
}

#[test]
fn fa2_masks_are_thread_count_independent() {
    // Fixed nodes and mixed inertia on the plain state: the masks change
    // which forces are computed and how the speed's sums are weighted, and
    // neither may depend on the pool.
    let topo = seeded_graph(1500, 3000);
    let adj = topo.undirected();
    let run = || {
        let mut state = Fa2State::new(
            adj,
            Fa2Params {
                seed: Some(5),
                ..Fa2Params::default()
            },
        );
        state.step(adj, 10);
        state.set_fixed(Some((0..1500).map(|i| i % 7 == 0).collect()));
        state.set_inertia(Some(
            (0..1500).map(|i| 1.0 + (i % 4) as f32 * 3.0).collect(),
        ));
        state.step(adj, 40);
        state.into_positions()
    };
    let baseline = on_pool(1, run);
    assert!(baseline.0.iter().chain(&baseline.1).all(|v| v.is_finite()));
    for threads in THREADS {
        let got = on_pool(threads, run);
        assert_eq!(got.0, baseline.0, "x diverged on {threads} threads");
        assert_eq!(got.1, baseline.1, "y diverged on {threads} threads");
    }
}

#[test]
fn fa2_grow_is_thread_count_independent() {
    // A layout grown three times: neighbours of one node with pins, then of
    // another with the first lot now old and everything free to move, then
    // with the whole drawing frozen. The same sequence must give the same bits on every pool, and
    // twice on the same one.
    let n0 = 1200usize;
    let (src0, dst0) = seeded_edges(n0, 2400);
    let mut graphs = vec![Topology::build(n0, src0.clone(), dst0.clone())];
    let (mut src, mut dst, mut n) = (src0, dst0, n0 as u32);
    for (hub, add) in [(17u32, 16u32), (900, 40), (1210, 150)] {
        for j in 0..add {
            src.push(hub);
            dst.push(n + j);
            if j % 5 == 0 {
                // Ties among the new nodes, and back into the drawing.
                src.push(n + j);
                dst.push(n + (j + 1) % add);
                src.push(n + j);
                dst.push((j * 37) % n0 as u32);
            }
        }
        n += add;
        graphs.push(Topology::build(n as usize, src.clone(), dst.clone()));
    }
    let steps: [(&[u32], WarmParams); 3] = [
        (&[3, 17, 500], WarmParams::default()),
        (
            &[17, 1201],
            // The whole component free, the expanded node too: the path
            // with inertia and no tree of fixed nodes to lean on.
            WarmParams {
                reach: u32::MAX,
                hold_parents: false,
                ..WarmParams::default()
            },
        ),
        (
            &[],
            WarmParams {
                freeze_above: 1000,
                ..WarmParams::default()
            },
        ),
    ];
    let run = || {
        let adj = graphs[0].undirected();
        let mut state = Fa2State::new(adj, Fa2Params::default());
        state.step(adj, 80);
        let mut scheduled = Vec::new();
        for (g, (pinned, params)) in graphs[1..].iter().zip(&steps) {
            let adj = g.undirected();
            let iterations = fa2_grow(&mut state, adj, None, pinned, *params);
            scheduled.push(iterations);
            // Uneven chunks, as a view steps it.
            let mut left = iterations;
            for chunk in [7u32, 1, 30].iter().cycle() {
                if left == 0 {
                    break;
                }
                let c = (*chunk).min(left);
                state.step(adj, c);
                left -= c;
            }
        }
        let (x, y) = state.positions();
        (x.to_vec(), y.to_vec(), scheduled)
    };
    let baseline = on_pool(1, run);
    assert_eq!(baseline.2, [60, 60, 200]);
    assert_eq!(baseline.0.len(), 1200 + 16 + 40 + 150);
    assert!(baseline.0.iter().chain(&baseline.1).all(|v| v.is_finite()));
    assert_eq!(on_pool(1, run), baseline, "a second run differs");
    for threads in THREADS {
        let got = on_pool(threads, run);
        assert_eq!(got.0, baseline.0, "x diverged on {threads} threads");
        assert_eq!(got.1, baseline.1, "y diverged on {threads} threads");
    }
}

#[test]
fn connected_components_are_thread_count_independent() {
    // Above the kernels' parallel threshold (65,536 edges): at one thread they
    // run serially, which defines the labels, and in parallel at the others
    // (#383). Sparse enough for many weak and strong components.
    for (n, m) in [(100_000, 70_000), (40_000, 120_000)] {
        let t = seeded_graph(n, m);
        let run = || {
            (
                connected_components_weak(&t, None),
                connected_components_strong(&t, None),
            )
        };
        let reference = on_pool(1, run);
        for &threads in &THREADS {
            let (weak, strong) = on_pool(threads, run);
            assert_eq!(
                weak, reference.0,
                "weak components diverged at {threads} threads"
            );
            assert_eq!(
                strong, reference.1,
                "strong components diverged at {threads} threads"
            );
        }
    }
}

/// The catalog's `layout_fa2` (what SQL's `layout_fa2(g, ...)` runs), coarse
/// to fine and flat, with its named parameters, across thread counts.
#[test]
fn catalog_layout_fa2_is_thread_count_independent() {
    use arrow::array::{Array, Float32Array};
    use ursa_core::catalog::{self, Arg, Evaluator, Inputs};

    let topo = seeded_graph(2000, 5000);
    let calls: [Vec<(&str, Arg)>; 3] = [
        vec![],
        vec![("iterations", Arg::Int(30)), ("seed", Arg::Int(4))],
        vec![
            ("multilevel", Arg::Bool(false)),
            ("iterations", Arg::Int(40)),
            ("strong_gravity", Arg::Bool(true)),
            ("theta", Arg::Float(0.8)),
        ],
    ];
    let spec = catalog::lookup("layout_fa2").unwrap();
    for args in calls {
        let call = spec.resolve(args.clone()).unwrap().call;
        let run = || {
            let columns = Evaluator::new(&topo, None)
                .evaluate(&call, Inputs::default())
                .unwrap();
            columns
                .iter()
                .map(|c| {
                    let c = c.as_any().downcast_ref::<Float32Array>().unwrap();
                    c.values().iter().map(|v| v.to_bits()).collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
        };
        let baseline = on_pool(1, run);
        assert_eq!(baseline.len(), 2);
        assert_eq!(baseline[0].len(), topo.n_nodes());
        for threads in [2, 3, 8] {
            assert_eq!(
                on_pool(threads, run),
                baseline,
                "{args:?} on {threads} threads"
            );
        }
    }
}

/// #172: the in-degree relabel, and the kernels over a relabelled topology,
/// are the same on any thread count. A build inside a pool runs serially
/// (`parallel::in_worker`), so the parallel build is the one made outside.
#[test]
fn the_relabelled_build_is_thread_count_independent() {
    use ursa_core::NodeOrder;
    let reference = seeded_graph(30_000, 200_000);
    let edges = || {
        let out = reference.out();
        let m = reference.n_edges();
        let (mut src, mut dst) = (vec![0; m], vec![0; m]);
        for u in 0..reference.n_nodes() as u32 {
            for (&v, &e) in out.neighbors(u).iter().zip(out.edge_ids(u)) {
                (src[e as usize], dst[e as usize]) = (u, v);
            }
        }
        (src, dst)
    };
    let build = || {
        let (src, dst) = edges();
        Topology::build_ordered(30_000, src, dst, NodeOrder::InDegree)
    };
    let serial = on_pool(1, build);
    let parallel = build();
    assert_eq!(serial.original_ids(), parallel.original_ids());
    assert_eq!(serial.out().offsets, parallel.out().offsets);
    assert_eq!(serial.out().targets, parallel.out().targets);
    assert_eq!(serial.out().edge_ids, parallel.out().edge_ids);
    let kernels = |t: &Topology| {
        (
            pagerank(t, None, PageRankParams::default()).scores,
            connected_components_weak(t, None),
            connected_components_strong(t, None),
            louvain(t, None, 1.0, Some(2), true),
            label_propagation(t, None, 10, Some(2), true).labels,
            // Seeded, and since #172 run on the relabelled numbering itself.
            louvain(t, None, 1.0, Some(2), false),
            label_propagation(t, None, 10, Some(2), false).labels,
        )
    };
    let reference = on_pool(1, || kernels(&parallel));
    for &threads in &THREADS {
        assert!(
            on_pool(threads, || kernels(&parallel)) == reference,
            "a kernel over the relabelled topology diverged at {threads} threads"
        );
    }
}

/// The searches read a large top-down level on every thread (URSA-81): the
/// distances, `k_hop`'s rows in the order returned and the path
/// `shortest_path` picks are those of one thread.
#[test]
fn searches_are_thread_count_independent() {
    use ursa_core::algo::{k_hop_distances_masked, shortest_path};
    // Levels over the threshold for a parallel top-down step (64Ki frontier
    // edges), and over a wave of it (64Ki edges per thread). Each run builds
    // the graph afresh: with no transpose built, a search in direction `Out`
    // stays top-down to the end.
    let n = 40_000;
    let (src, dst) = seeded_edges(n, 1_200_000);
    let cold = || Topology::build(n, src.clone(), dst.clone());
    // A node as far from node 0 as any: the search for it reads the large
    // levels on its way.
    let from_0 = bfs_distances(&cold(), 0, Direction::Out);
    let far = (0..n as u32).max_by_key(|&v| from_0[v as usize]).unwrap();
    assert!(from_0[far as usize] > 3);
    let run = || {
        let last = n as u32 - 1;
        (
            bfs_distances(&cold(), 0, Direction::Out),
            k_hop_distances_masked(&cold(), None, &[0], 1000, Direction::Out),
            shortest_path(&cold(), 0, far, Direction::Out),
            shortest_path(&cold(), last, 7, Direction::Both),
            bfs_distances(&cold(), 5, Direction::Both),
            k_hop_distances_masked(&cold(), None, &[last], 3, Direction::In),
        )
    };
    let reference = on_pool(1, run);
    assert_eq!(reference.0, from_0);
    assert_eq!(
        reference.2.as_ref().map(Vec::len),
        Some(from_0[far as usize] as usize + 1)
    );
    for &threads in &THREADS {
        assert!(
            on_pool(threads, run) == reference,
            "a search diverged at {threads} threads"
        );
    }
}

/// The weighted searches from one source are one function of the graph and
/// the weights (URSA-105): Dijkstra to the end on one thread, or handed to
/// delta-stepping after any number of edges on any number of threads. The
/// distances are the same bits, and so are the paths, zero weights, ties and
/// unreachable nodes among them.
#[test]
fn weighted_searches_are_thread_count_independent() {
    use ursa_core::algo::{dijkstra_distances, distances, shortest_path_weighted_with_cost};
    use ursa_core::set_delta_stepping_min_edges;
    // Two edges a node: about a fifth of the nodes are out of reach.
    let (n, m) = (20_000, 40_000);
    let t = seeded_graph(n, m);
    let rounding = |i: usize| 0.1 + (i * 7919 % 1000) as f64 / 1000.0;
    let ties = |i: usize| (i * 7919 % 4) as f64;
    for (name, w) in [
        ("rounding", (0..m).map(rounding).collect::<Vec<f64>>()),
        ("zeros and ties", (0..m).map(ties).collect()),
        ("ties", (0..m).map(|i| 1.0 + ties(i)).collect()),
    ] {
        for dir in [Direction::Out, Direction::Both] {
            let all = || {
                let d = dijkstra_distances(&t, &w, 0, dir);
                let bits: Vec<u64> = d.iter().map(|x| x.to_bits()).collect();
                let paths: Vec<_> = (1..n as u32)
                    .step_by(1999)
                    .map(|end| shortest_path_weighted_with_cost(&t, &w, 0, end, dir))
                    .collect();
                (bits, distances(&t, Some(&w), 0, None, dir), paths)
            };
            set_delta_stepping_min_edges(Some(u64::MAX));
            let reference = on_pool(1, all);
            if dir == Direction::Out {
                let unreached = f64::INFINITY.to_bits();
                assert!(reference.0.contains(&unreached), "{name}: all are reached");
            }
            for handover in [1, 10_000] {
                set_delta_stepping_min_edges(Some(handover));
                for threads in [1, 2, 3, 4, 8] {
                    assert!(
                        on_pool(threads, all) == reference,
                        "{name} {dir:?} diverged at {threads} threads after {handover} edges"
                    );
                }
            }
            set_delta_stepping_min_edges(None);
        }
    }
}

/// The graphs `global_min_cut` contracts are made in parallel and the flows it
/// proves its cut with run in parallel (URSA-207), and `min_node_cut` reads a
/// transpose made in parallel: the cuts are those of one thread.
#[test]
fn cuts_are_thread_count_independent() {
    use ursa_core::algo::{global_min_cut, min_node_cut};
    let n = 20_000;
    let (src, dst) = seeded_edges(n, 300_000);
    let weights: Vec<f64> = (0..src.len()).map(|e| 0.1 + (e % 7) as f64).collect();
    // A grid that wraps round, 200 by 200: the flows.
    let side = 200u32;
    let (from, to): (Vec<u32>, Vec<u32>) = (0..side * side)
        .flat_map(|v| {
            let (r, c) = (v / side, v % side);
            [
                (v, r * side + (c + 1) % side),
                (v, (r + 1) % side * side + c),
            ]
        })
        .unzip();
    let run = || {
        let t = Topology::build(n, src.clone(), dst.clone());
        let grid = Topology::build((side * side) as usize, from.clone(), to.clone());
        (
            global_min_cut(&t, None, None, |_| true, u64::MAX),
            global_min_cut(&t, None, Some(&weights), |_| true, u64::MAX),
            global_min_cut(&grid, None, None, |_| true, 100_000_000),
            min_node_cut(&t, None, &[0, 1, 2], &[10, 11], Direction::Out),
            min_node_cut(&grid, None, &[0], &[4100], Direction::Both),
        )
    };
    let reference = on_pool(1, run);
    assert_eq!(reference.2.as_ref().unwrap().weight, Some(4.0));
    assert_eq!(reference.4.as_ref().unwrap().len(), 4);
    for &threads in &THREADS {
        assert!(
            on_pool(threads, run) == reference,
            "a cut diverged at {threads} threads"
        );
    }
}
