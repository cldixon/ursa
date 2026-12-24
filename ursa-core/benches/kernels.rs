//! Criterion micro-benchmarks for the ursa-core kernels (#178, #21).
//!
//! These time the Rust kernels directly — no DataFusion plan, no SQL — so a
//! kernel regression shows up here before it is buried in the cross-library
//! harness's end-to-end numbers (`benchmarks/`). Only the public ursa-core API is
//! used.
//!
//! Graphs come from a seeded xorshift stream, so every run and every machine sees
//! the same edges with no RNG dependency. Two families:
//!
//! - `er`   — Erdős–Rényi `G(n, m)`: uniform endpoints, flat degree distribution.
//! - `rmat` — R-MAT (Chakrabarti et al., Graph500 quadrant probabilities): skewed,
//!   power-law-ish degrees with hubs — the shape that exposes per-node imbalance.
//!
//! Sizes are named by edge count. `10k` stays under the parallel CSR-build
//! threshold (`2^16` edges, see `topology.rs`), so `build/*/10k` times the serial
//! path; `100k` and `1M` take the parallel one. Quadratic-ish kernels (closeness,
//! Louvain — #125) run only at the small sizes to keep a full run CI-sized.
//!
//! The `scale` group (URSA-84) is the one graph that does not fit in cache:
//! R-MAT with 32M edges over 4M nodes, numbered by in-degree as the engine
//! numbers a large graph. A per-node `f64` vector is 32 MB there, so a kernel's
//! random reads miss, and the heavy nodes are contiguous, so a loop split by
//! node count leaves threads idle: the two things that cost most at full scale
//! and that the smaller graphs cannot show. It also runs the masked, compressed
//! and weighted forms, an isolated-heavy graph, and one thread against all.
//! Triangles stay at 1M edges: at 32M they take 20 s a sample. The group takes
//! about six minutes; a quick local run names the groups it wants instead
//! (`cargo bench -p ursa-core -- kernel/`).
//!
//! Compare two commits with criterion baselines (see benchmarks/README.md):
//!
//! ```text
//! cargo bench -p ursa-core -- --save-baseline main
//! cargo bench -p ursa-core -- --baseline main
//! ```

use std::time::Duration;

use arrow::array::Int64Array;
use criterion::{criterion_group, criterion_main, BatchSize, BenchmarkId, Criterion, SamplingMode};
use ursa_core::algo::{
    betweenness, bfs_distances, bipartite_projection, closeness, clustering_coefficient,
    connected_components_strong, connected_components_weak, degree, dijkstra_distances, distances,
    distances_from_set_masked, k_hop, k_shortest_paths, label_propagation,
    label_propagation_weighted, leiden, longest_path, louvain, neighbor_aggregate, node_similarity,
    pagerank, pagerank_weighted, pair_similarity, random_walk, random_walk_with, shortest_path,
    shortest_path_weighted, spanning_tree, triangle_count, AggKind, LeidenObjective, Objective,
    PageRankParams, ProjectionMetric, SimilarityLimits, SimilarityMetric, WalkOptions,
};
use ursa_core::{Direction, EdgeMask, IdMap, NodeOrder, Topology};

// ---------------------------------------------------------------------------
// Synthetic graphs.
// ---------------------------------------------------------------------------

/// xorshift64* — tiny, seeded, and plenty for synthetic edge lists.
struct XorShift(u64);

impl XorShift {
    fn new(seed: u64) -> Self {
        // A zero state is a fixed point of xorshift; mix the seed away from it.
        XorShift(seed ^ 0x9E37_79B9_7F4A_7C15)
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform in `0..n` (multiply-shift; the bias is irrelevant here).
    fn below(&mut self, n: u32) -> u32 {
        (((self.next_u64() >> 32) * n as u64) >> 32) as u32
    }

    /// Uniform in `[0, 1)`.
    fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }
}

/// A synthetic edge list in dense `u32` space.
#[derive(Clone)]
struct Edges {
    n: usize,
    src: Vec<u32>,
    dst: Vec<u32>,
}

impl Edges {
    fn topology(&self) -> Topology {
        Topology::build(self.n, self.src.clone(), self.dst.clone())
    }
}

/// Erdős–Rényi `G(n, m)`: `m` directed edges with independent uniform endpoints.
fn erdos_renyi(n: usize, m: usize, seed: u64) -> Edges {
    let mut rng = XorShift::new(seed);
    let (mut src, mut dst) = (Vec::with_capacity(m), Vec::with_capacity(m));
    for _ in 0..m {
        src.push(rng.below(n as u32));
        dst.push(rng.below(n as u32));
    }
    Edges { n, src, dst }
}

/// R-MAT on `2^scale` nodes with the Graph500 quadrant probabilities
/// `(a, b, c) = (0.57, 0.19, 0.19)`: each edge descends `scale` levels of the
/// adjacency matrix, picking a quadrant per level.
fn rmat(scale: u32, m: usize, seed: u64) -> Edges {
    const A: f64 = 0.57;
    const B: f64 = 0.19;
    const C: f64 = 0.19;
    let mut rng = XorShift::new(seed);
    let (mut src, mut dst) = (Vec::with_capacity(m), Vec::with_capacity(m));
    for _ in 0..m {
        let (mut u, mut v) = (0u32, 0u32);
        for _ in 0..scale {
            let r = rng.unit();
            let (bu, bv) = if r < A {
                (0, 0)
            } else if r < A + B {
                (0, 1)
            } else if r < A + B + C {
                (1, 0)
            } else {
                (1, 1)
            };
            u = (u << 1) | bu;
            v = (v << 1) | bv;
        }
        src.push(u);
        dst.push(v);
    }
    Edges {
        n: 1 << scale,
        src,
        dst,
    }
}

/// One positive weight per edge, seeded.
fn weights(m: usize, seed: u64) -> Vec<f64> {
    let mut rng = XorShift::new(seed);
    (0..m).map(|_| 0.1 + rng.unit()).collect()
}

/// Average out-degree 10 at every size.
fn er_10k() -> Edges {
    erdos_renyi(1_000, 10_000, 1)
}
fn er_100k() -> Edges {
    erdos_renyi(10_000, 100_000, 2)
}
fn er_1m() -> Edges {
    erdos_renyi(100_000, 1_000_000, 3)
}
/// ~8 edges per node.
fn rmat_100k() -> Edges {
    rmat(14, 100_000, 4)
}
fn rmat_1m() -> Edges {
    rmat(17, 1_000_000, 5)
}

/// A built topology with its lazy views (transpose, undirected CSR) forced, so a
/// kernel bench times the kernel and not a one-off cache fill.
fn warm(edges: &Edges) -> Topology {
    let t = edges.topology();
    t.incoming();
    t.undirected();
    t
}

// ---------------------------------------------------------------------------
// Benchmarks.
// ---------------------------------------------------------------------------

/// Run-wide defaults: short warm-up and measurement windows and the minimum
/// sample count, so the whole suite fits a CI runner. Override per run with
/// criterion's CLI (`--measurement-time`, `--sample-size`, …). Groups whose
/// iterations take milliseconds or more also switch to flat sampling, which runs
/// `sample_size` equal samples instead of linear sampling's `1 + 2 + … + 10`
/// iterations — the difference between seconds and minutes for a 2 s kernel.
fn config() -> Criterion {
    Criterion::default()
        .warm_up_time(Duration::from_millis(500))
        .measurement_time(Duration::from_secs(2))
        .sample_size(10)
}

/// CSR build, then the two lazy views built from it: the transpose
/// (`incoming`) and the sorted/deduplicated undirected CSR. The views are cached
/// on the topology, so each sample builds a fresh one outside the timed region.
fn bench_topology(c: &mut Criterion) {
    let graphs = [
        ("er/10k", er_10k()),
        ("er/100k", er_100k()),
        ("er/1M", er_1m()),
        ("rmat/1M", rmat_1m()),
    ];
    let mut g = c.benchmark_group("topology");
    g.sampling_mode(SamplingMode::Flat);
    for (name, e) in &graphs {
        g.bench_function(BenchmarkId::new("build", name), |b| {
            b.iter_batched(
                || (e.src.clone(), e.dst.clone()),
                |(s, d)| Topology::build(e.n, s, d),
                BatchSize::LargeInput,
            )
        });
        g.bench_function(BenchmarkId::new("transpose", name), |b| {
            b.iter_batched(
                || e.topology(),
                |t| {
                    t.incoming();
                    t
                },
                BatchSize::LargeInput,
            )
        });
        g.bench_function(BenchmarkId::new("undirected", name), |b| {
            b.iter_batched(
                || e.topology(),
                |t| {
                    t.undirected();
                    t
                },
                BatchSize::LargeInput,
            )
        });
    }
    g.finish();
}

/// `i64` id interning (`IdMap::from_edge_arrays`, the `EdgeInterner` path):
/// `compact` ids are already `0..n`; `sparse` ids are the same graph scattered
/// over the full `i64` range by an odd multiplier (a bijection), so the hash map
/// sees real-looking keys.
fn bench_interning(c: &mut Criterion) {
    let mut g = c.benchmark_group("intern_i64");
    g.sampling_mode(SamplingMode::Flat);
    for (name, e) in [("100k", er_100k()), ("1M", er_1m())] {
        let compact = |v: &[u32]| Int64Array::from_iter_values(v.iter().map(|&x| x as i64));
        let sparse = |v: &[u32]| {
            Int64Array::from_iter_values(
                v.iter()
                    .map(|&x| (x as i64 + 1).wrapping_mul(0x5851_F42D_4C95_7F2D)),
            )
        };
        for (kind, src, dst) in [
            ("compact", compact(&e.src), compact(&e.dst)),
            ("sparse", sparse(&e.src), sparse(&e.dst)),
        ] {
            g.bench_function(BenchmarkId::new(kind, name), |b| {
                b.iter(|| IdMap::from_edge_arrays(&src, &dst).unwrap())
            });
        }
    }
    g.finish();
}

/// The linear-ish kernels, run at every size on both families.
fn bench_linear(c: &mut Criterion) {
    let graphs = [
        ("er/100k", er_100k()),
        ("er/1M", er_1m()),
        ("rmat/100k", rmat_100k()),
        ("rmat/1M", rmat_1m()),
    ];
    let mut g = c.benchmark_group("kernel");
    g.sampling_mode(SamplingMode::Flat);
    for (name, e) in &graphs {
        let t = warm(e);
        let w = weights(t.n_edges(), 7);
        let pr = PageRankParams::default();

        g.bench_function(BenchmarkId::new("degree_both", name), |b| {
            b.iter(|| degree(&t, None, Direction::Both))
        });
        g.bench_function(BenchmarkId::new("pagerank", name), |b| {
            b.iter(|| pagerank(&t, None, pr).scores)
        });
        g.bench_function(BenchmarkId::new("pagerank_weighted", name), |b| {
            b.iter(|| pagerank_weighted(&t, &w, None, pr).scores)
        });
        g.bench_function(BenchmarkId::new("components_weak", name), |b| {
            b.iter(|| connected_components_weak(&t, None))
        });
        g.bench_function(BenchmarkId::new("components_strong", name), |b| {
            b.iter(|| connected_components_strong(&t, None))
        });
        g.bench_function(BenchmarkId::new("triangle_count", name), |b| {
            b.iter(|| triangle_count(&t, None))
        });
        g.bench_function(BenchmarkId::new("clustering", name), |b| {
            b.iter(|| clustering_coefficient(&t, None))
        });
        g.bench_function(BenchmarkId::new("label_propagation", name), |b| {
            b.iter(|| label_propagation(&t, None, 10, Some(42), false).labels)
        });
        // Every weight 1: the unweighted run's labels, so what weights cost
        // (URSA-204).
        let ones = vec![1.0; t.n_edges()];
        g.bench_function(BenchmarkId::new("label_propagation_weighted", name), |b| {
            b.iter(|| label_propagation_weighted(&t, &ones, None, 10, Some(42), false).labels)
        });
        // ~100 sampled Brandes sources at every size.
        let frac = 100.0 / t.n_nodes() as f64;
        g.bench_function(BenchmarkId::new("betweenness_sampled", name), |b| {
            b.iter(|| betweenness(&t, None, Some(frac), Some(42)))
        });
    }
    g.finish();
}

/// Single-source traversals and walks: a small frontier workload per call.
fn bench_traversal(c: &mut Criterion) {
    let graphs = [("er/1M", er_1m()), ("rmat/1M", rmat_1m())];
    let mut g = c.benchmark_group("traversal");
    for (name, e) in &graphs {
        let t = warm(e);
        let n = t.n_nodes() as u32;
        let seeds: Vec<u32> = (0..64).map(|i| i * (n / 64)).collect();
        let w = weights(t.n_edges(), 7);
        let attr: Vec<Option<f64>> = (0..n).map(|i| (i % 7 != 0).then_some(i as f64)).collect();

        g.bench_function(BenchmarkId::new("bfs_distances", name), |b| {
            b.iter(|| bfs_distances(&t, 0, Direction::Out))
        });
        g.bench_function(BenchmarkId::new("dijkstra", name), |b| {
            b.iter(|| dijkstra_distances(&t, &w, 0, Direction::Out))
        });
        g.bench_function(BenchmarkId::new("distances_weighted", name), |b| {
            b.iter(|| distances(&t, Some(&w), 0, None, Direction::Out))
        });
        g.bench_function(BenchmarkId::new("shortest_path", name), |b| {
            b.iter(|| shortest_path(&t, 0, n - 1, Direction::Both))
        });
        g.bench_function(BenchmarkId::new("k_hop_2", name), |b| {
            b.iter(|| k_hop(&t, &seeds, 2, Direction::Out))
        });
        g.bench_function(BenchmarkId::new("random_walk", name), |b| {
            b.iter(|| random_walk(&t, &seeds, 20, 10, Some(42)))
        });
        g.bench_function(BenchmarkId::new("neighbor_mean", name), |b| {
            b.iter(|| neighbor_aggregate(&t, &attr, None, Direction::Both, AggKind::Mean))
        });
    }
    g.finish();
}

/// Kernels too slow for the large sizes: exact closeness is `O(n·m)`, and
/// Louvain is the known slow path (#125).
fn bench_small(c: &mut Criterion) {
    let graphs = [("er/10k", er_10k()), ("er/100k", er_100k())];
    let mut g = c.benchmark_group("small");
    g.sampling_mode(SamplingMode::Flat);
    for (name, e) in &graphs {
        let t = warm(e);
        if t.n_edges() <= 10_000 {
            g.bench_function(BenchmarkId::new("closeness", name), |b| {
                b.iter(|| closeness(&t, None))
            });
        }
        g.bench_function(BenchmarkId::new("louvain", name), |b| {
            b.iter(|| louvain(&t, None, 1.0, Some(42), false))
        });
        g.bench_function(BenchmarkId::new("leiden", name), |b| {
            b.iter(|| leiden(&t, None, None, LeidenObjective::Modularity, 1.0, Some(42)))
        });
    }
    // Local moving over a skewed graph too large for the cache of a core
    // (URSA-202).
    {
        let t = warm(&rmat_1m());
        let name = "rmat/1M";
        g.bench_function(BenchmarkId::new("louvain", name), |b| {
            b.iter(|| louvain(&t, None, 1.0, Some(42), false))
        });
        g.bench_function(BenchmarkId::new("louvain_parallel", name), |b| {
            b.iter(|| louvain(&t, None, 1.0, Some(42), true))
        });
        g.bench_function(BenchmarkId::new("leiden", name), |b| {
            b.iter(|| leiden(&t, None, None, LeidenObjective::Modularity, 1.0, Some(42)))
        });
    }
    g.finish();
}

/// What a walk's options cost (URSA-203): a walk of twenty steps from every
/// node, along both directions, beside the walk without any (`uniform`). The
/// steps back that weigh a hundred times the others and those away that weigh
/// a hundredth are what refusing steps alone is slow at. `few` is the call of
/// a few walks, which must not pay for the whole graph.
fn bench_walks(c: &mut Criterion) {
    let name = "rmat/1M";
    let t = warm(&rmat_1m());
    let packed = warm(&rmat_1m()).compressed(None);
    packed.incoming();
    let w = weights(t.n_edges(), 7);
    let mut rng = XorShift::new(8);
    let half: Vec<bool> = (0..t.n_edges()).map(|_| rng.unit() < 0.5).collect();
    let mask = EdgeMask::from_bools(&half);
    let every: Vec<u32> = (0..t.n_nodes() as u32).collect();
    let few: Vec<u32> = (0..64).map(|i| i * (every.len() as u32 / 64)).collect();
    let (all, w, mask) = (&every[..], Some(&w[..]), Some(&mask));

    let mut g = c.benchmark_group("walks");
    for (case, t, mask, w, starts, p, q) in [
        ("uniform", &t, None, None, all, 1.0, 1.0),
        ("weighted", &t, None, w, all, 1.0, 1.0),
        ("p0.5_q2", &t, None, None, all, 0.5, 2.0),
        ("p0.01", &t, None, None, all, 0.01, 1.0),
        ("q100", &t, None, None, all, 1.0, 100.0),
        ("weighted_p0.5_q2", &t, None, w, all, 0.5, 2.0),
        ("masked", &t, mask, None, all, 1.0, 1.0),
        ("masked_weighted_p0.5_q2", &t, mask, w, all, 0.5, 2.0),
        ("compressed", &packed, None, None, all, 1.0, 1.0),
        ("compressed_weighted", &packed, None, w, all, 1.0, 1.0),
        ("compressed_p0.5_q2", &packed, None, None, all, 0.5, 2.0),
        ("few_weighted", &t, None, w, &few[..], 1.0, 1.0),
        ("few_p0.5_q2", &t, None, None, &few[..], 0.5, 2.0),
    ] {
        let options = WalkOptions {
            direction: Direction::Both,
            return_factor: p,
            in_out_factor: q,
            restart: 0.0,
        };
        g.bench_function(BenchmarkId::new(case, name), |b| {
            b.iter(|| random_walk_with(t, mask, w, starts, 20, 1, Some(42), options))
        });
    }
    g.finish();
}

/// The algorithms of rounds 8 and 9 (URSA-180 to 186), on the smaller skewed
/// graph: what each costs beside the kernels above.
/// `ursa-core/examples/round_kernels.rs` runs them at any size.
fn bench_rounds(c: &mut Criterion) {
    let name = "rmat/100k";
    let e = rmat_100k();
    let t = warm(&e);
    let w = weights(t.n_edges(), 7);
    let mut g = c.benchmark_group("rounds");
    g.sampling_mode(SamplingMode::Flat);

    // From the node with the most out-edges to one of the farthest from it.
    let hub = (0..e.n as u32).max_by_key(|&v| t.out().degree(v)).unwrap();
    let far = *distances(&t, Some(&w), hub, None, Direction::Out)
        .node
        .last()
        .unwrap();
    for (kind, w) in [("unweighted", None), ("weighted", Some(&w[..]))] {
        g.bench_function(BenchmarkId::new(format!("k_paths_10_{kind}"), name), |b| {
            b.iter(|| k_shortest_paths(&t, None, w, hub, far, 10, Direction::Out))
        });
    }

    // Large enough for the search to finish on every thread.
    {
        let e = rmat_1m();
        let t = warm(&e);
        let w = weights(t.n_edges(), 7);
        let sources: Vec<u32> = (0..100).map(|i| i * (e.n as u32 / 100)).collect();
        g.bench_function(BenchmarkId::new("distances_from_100", "rmat/1M"), |b| {
            b.iter(|| distances_from_set_masked(&t, None, Some(&w), &sources, None, Direction::Out))
        });
    }

    // Each row from the lower of its ends to the higher.
    {
        let rows = e.src.iter().zip(&e.dst).filter(|(a, b)| a != b);
        let (src, dst) = rows.map(|(&a, &b)| (a.min(b), a.max(b))).unzip();
        let t = Topology::build(e.n, src, dst);
        t.out().edge_ids(0);
        let w = weights(t.n_edges(), 7);
        for (kind, w) in [("unweighted", None), ("weighted", Some(&w[..]))] {
            g.bench_function(
                BenchmarkId::new(format!("longest_path_{kind}"), name),
                |b| b.iter(|| longest_path(&t, None, w, Direction::Out).unwrap()),
            );
        }
    }

    for (kind, w) in [("rows", None), ("weighted", Some(&w[..]))] {
        g.bench_function(
            BenchmarkId::new(format!("spanning_tree_{kind}"), name),
            |b| b.iter(|| spanning_tree(&t, w, None, Objective::Min)),
        );
    }

    for (kind, metric, degree_cutoff) in [
        ("jaccard", SimilarityMetric::Jaccard, None),
        ("adamic_adar", SimilarityMetric::AdamicAdar, None),
        ("cutoff_100", SimilarityMetric::Jaccard, Some(100)),
    ] {
        let limits = SimilarityLimits {
            top_k: Some(10),
            min_similarity: None,
            degree_cutoff,
        };
        g.bench_function(BenchmarkId::new(format!("similarity_{kind}"), name), |b| {
            b.iter(|| node_similarity(&t, None, None, None, metric, limits, Direction::Both))
        });
    }
    let pairs: Vec<(u32, u32)> = (0..100).map(|i| (i * 97, i * 31 + 1)).collect();
    g.bench_function(BenchmarkId::new("similarity_100_pairs", name), |b| {
        b.iter(|| {
            let metric = SimilarityMetric::AdamicAdar;
            pair_similarity(&t, None, None, &pairs, metric, Direction::Both)
        })
    });
    g.bench_function(BenchmarkId::new("projection_cutoff_50", name), |b| {
        b.iter(|| {
            let metric = ProjectionMetric::Count;
            bipartite_projection(&t, None, metric, 1, Some(50), Direction::Out)
        })
    });
    g.finish();
}

/// The out-of-cache graph and its variants (see the module docs). Iteration
/// counts are held low: what is timed is the cost of a pass over the graph,
/// which is what a regression changes.
fn bench_scale(c: &mut Criterion) {
    let e = rmat(22, 32_000_000, 6);
    let build = |n: usize| {
        let t = Topology::build_ordered(n, e.src.clone(), e.dst.clone(), NodeOrder::InDegree);
        t.incoming();
        t
    };
    let t = build(e.n);
    let m = t.n_edges();
    let hub = 0u32; // The highest in-degree, after the relabel.
    let pr = PageRankParams {
        max_iter: 5,
        tol: -1.0,
        ..PageRankParams::default()
    };
    let w = weights(m, 7);
    // About half the edges, in no pattern.
    let mask = {
        let mut rng = XorShift::new(8);
        EdgeMask::from_bools(&(0..m).map(|_| rng.unit() < 0.5).collect::<Vec<_>>())
    };
    let one_thread = rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .expect("a pool of one thread");

    let mut g = c.benchmark_group("scale");
    g.sampling_mode(SamplingMode::Flat);
    let name = "rmat/32M";

    g.bench_function(BenchmarkId::new("pagerank", name), |b| {
        b.iter(|| pagerank(&t, None, pr).scores)
    });
    g.bench_function(BenchmarkId::new("pagerank_1_thread", name), |b| {
        b.iter(|| one_thread.install(|| pagerank(&t, None, pr).scores))
    });
    g.bench_function(BenchmarkId::new("pagerank_masked", name), |b| {
        b.iter(|| pagerank(&t, Some(&mask), pr).scores)
    });
    g.bench_function(BenchmarkId::new("pagerank_weighted", name), |b| {
        b.iter(|| pagerank_weighted(&t, &w, None, pr).scores)
    });
    g.bench_function(BenchmarkId::new("components_weak", name), |b| {
        b.iter(|| connected_components_weak(&t, None))
    });
    g.bench_function(BenchmarkId::new("components_weak_1_thread", name), |b| {
        b.iter(|| one_thread.install(|| connected_components_weak(&t, None)))
    });
    g.bench_function(BenchmarkId::new("components_weak_masked", name), |b| {
        b.iter(|| connected_components_weak(&t, Some(&mask)))
    });
    g.bench_function(BenchmarkId::new("components_strong", name), |b| {
        b.iter(|| connected_components_strong(&t, None))
    });
    g.bench_function(BenchmarkId::new("label_propagation", name), |b| {
        b.iter(|| label_propagation(&t, None, 2, Some(42), false).labels)
    });
    g.bench_function(BenchmarkId::new("bfs_out", name), |b| {
        b.iter(|| bfs_distances(&t, hub, Direction::Out))
    });
    g.bench_function(BenchmarkId::new("bfs_both", name), |b| {
        b.iter(|| bfs_distances(&t, hub, Direction::Both))
    });
    g.bench_function(BenchmarkId::new("k_hop_2_one_seed", name), |b| {
        b.iter(|| k_hop(&t, &[hub], 2, Direction::Out))
    });
    g.bench_function(BenchmarkId::new("dijkstra", name), |b| {
        b.iter(|| dijkstra_distances(&t, &w, hub, Direction::Out))
    });
    g.bench_function(BenchmarkId::new("dijkstra_1_thread", name), |b| {
        b.iter(|| one_thread.install(|| dijkstra_distances(&t, &w, hub, Direction::Out)))
    });
    // SQL's `distances(weight => ...)`: the distances and the paths' tree.
    g.bench_function(BenchmarkId::new("distances_weighted", name), |b| {
        b.iter(|| distances(&t, Some(&w), hub, None, Direction::Out))
    });
    // One pair; the target is neither a hub nor on the rim.
    let target = e.n as u32 / 8;
    g.bench_function(BenchmarkId::new("shortest_path_weighted", name), |b| {
        b.iter(|| shortest_path_weighted(&t, &w, hub, target, Direction::Out))
    });
    drop(t);

    // The compressed layout: every pass decodes its neighbours.
    {
        let packed = build(e.n).compressed(None);
        packed.incoming();
        let name = "rmat-compressed/32M";
        // Every segment decoded once, front to back (URSA-83).
        g.bench_function(BenchmarkId::new("decode", name), |b| {
            b.iter(|| {
                let out = packed.out();
                let mut sum = 0u64;
                for u in 0..packed.n_nodes() as u32 {
                    out.for_each_neighbor(u, |v| sum += u64::from(v));
                }
                sum
            })
        });
        g.bench_function(BenchmarkId::new("pagerank", name), |b| {
            b.iter(|| pagerank(&packed, None, pr).scores)
        });
        g.bench_function(BenchmarkId::new("components_weak", name), |b| {
            b.iter(|| connected_components_weak(&packed, None))
        });
        g.bench_function(BenchmarkId::new("bfs_both", name), |b| {
            b.iter(|| bfs_distances(&packed, hub, Direction::Both))
        });
        // Ten walks of twenty steps from each of 1000 nodes: most steps are
        // at a hub, whose segment is decoded to pick one neighbour.
        let starts: Vec<u32> = (0..1000).map(|i| i * 97).collect();
        g.bench_function(BenchmarkId::new("random_walk", name), |b| {
            b.iter(|| random_walk(&packed, &starts, 20, 10, Some(42)))
        });
    }

    // Fifteen nodes in sixteen with no edge, as a vertex table of every user
    // gives (#326): the kernels run over the linked nodes only.
    {
        let sparse = build(16 * e.n);
        let name = "rmat-isolated/32M";
        g.bench_function(BenchmarkId::new("pagerank", name), |b| {
            b.iter(|| pagerank(&sparse, None, pr).scores)
        });
        g.bench_function(BenchmarkId::new("components_weak", name), |b| {
            b.iter(|| connected_components_weak(&sparse, None))
        });
    }
    g.finish();
}

criterion_group! {
    name = benches;
    config = config();
    targets = bench_topology, bench_interning, bench_linear, bench_traversal, bench_walks, bench_small,
        bench_rounds, bench_scale
}
criterion_main!(benches);
