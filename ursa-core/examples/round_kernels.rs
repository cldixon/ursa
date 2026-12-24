//! The algorithms of rounds 8 and 9 (URSA-180 to 186) on R-MAT graphs, each
//! beside a kernel that does comparable work, for measuring a change to one
//! and for showing that it changed no result.
//!
//! ```text
//! cargo run --release -p ursa-core --example round_kernels -- \
//!     --edges 5000000 --scale 19 [--only spanning,components] [--repeat 3]
//! ```
//!
//! A case whose name contains one of the `--only` words runs (default: all),
//! `--repeat` times over on one graph. It prints each time in milliseconds,
//! the CPU time of the fastest, the peak memory over what the process held
//! before it (Linux), and a hash of the result. The nodes are numbered by
//! in-degree, as the engine numbers a large graph (`--plain`: not). The
//! thread count is rayon's (`RAYON_NUM_THREADS`).
//!
//! The graphs, all from one R-MAT stream (Graph500's quadrants): `g`, its
//! rows; `dag`, each row from the lower of its ends to the higher in a
//! shuffled order; `two`, each row from a source to a separate copy of its
//! destination, so two-mode. Weights are 1.0 to 100.9. `--grid` puts a square
//! grid of `2^scale` nodes in the place of the R-MAT rows.

use std::hint::black_box;
use std::time::Instant;

use ursa_core::algo::*;
use ursa_core::{Direction, EdgeMask, NodeOrder, Topology};

/// splitmix64.
fn next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn rmat(edges: usize, scale: u32, seed: u64) -> (Vec<u32>, Vec<u32>) {
    let mut st = seed;
    let (a, ab, abc) = (0.57, 0.76, 0.95);
    (0..edges)
        .map(|_| {
            let (mut s, mut d) = (0u32, 0u32);
            for _ in 0..scale {
                let r = (next(&mut st) >> 11) as f64 / (1u64 << 53) as f64;
                s = s << 1 | u32::from(r >= ab);
                d = d << 1 | u32::from((r >= a && r < ab) || r >= abc);
            }
            (s, d)
        })
        .unzip()
}

/// A grid of `n` nodes, about square, each joined to those right of it and
/// below it by a row each way.
fn grid(n: usize) -> (Vec<u32>, Vec<u32>) {
    let side = (n as f64).sqrt() as usize;
    let mut rows = Vec::new();
    for v in 0..n {
        let right = ((v + 1) % side != 0).then_some(v + 1);
        for to in [right, Some(v + side)].into_iter().flatten() {
            if to < n {
                rows.extend([(v as u32, to as u32), (to as u32, v as u32)]);
            }
        }
    }
    rows.into_iter().unzip()
}

/// FNV-1a over 64-bit words.
#[derive(Clone, Copy)]
struct Hash(u64);

impl Hash {
    fn new() -> Hash {
        Hash(0xCBF2_9CE4_8422_2325)
    }
    fn word(&mut self, w: u64) {
        self.0 = (self.0 ^ w).wrapping_mul(0x0000_0100_0000_01B3);
    }
    fn ids(mut self, xs: &[u32]) -> Hash {
        xs.iter().for_each(|&x| self.word(u64::from(x)));
        self
    }
    fn floats(mut self, xs: &[f64]) -> Hash {
        xs.iter().for_each(|x| self.word(x.to_bits()));
        self
    }
}

fn arg(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    let i = args.iter().position(|a| a == name)?;
    Some(args.get(i + 1).expect("a value").replace('_', ""))
}

fn status_kib(key: &str) -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with(key))?;
    line.split_whitespace().nth(1)?.parse().ok()
}

fn cpu_seconds() -> f64 {
    #[cfg(unix)]
    {
        extern "C" {
            fn clock() -> std::ffi::c_ulong;
        }
        // SAFETY: `clock` takes nothing and reads only the process's times.
        let ticks = unsafe { clock() };
        ticks as f64 / 1e6
    }
    #[cfg(not(unix))]
    0.0
}

struct Runner {
    only: Vec<String>,
    repeat: usize,
}

impl Runner {
    fn wants(&self, name: &str) -> bool {
        self.only.is_empty() || self.only.iter().any(|o| name.contains(o.as_str()))
    }

    /// Time `run`, then hash what it returned with the clock stopped.
    fn case<T>(&self, name: &str, run: impl Fn() -> T, hash: impl Fn(&T) -> (usize, Hash)) {
        if !self.wants(name) {
            return;
        }
        let (mut times, mut cpu, mut peak, mut found) = (vec![], f64::MAX, 0, None);
        for _ in 0..self.repeat {
            let _ = std::fs::write("/proc/self/clear_refs", "5");
            let before = status_kib("VmRSS:").unwrap_or(0);
            let (start, c) = (Instant::now(), cpu_seconds());
            let result = black_box(run());
            times.push(start.elapsed().as_secs_f64() * 1e3);
            cpu = cpu.min((cpu_seconds() - c) * 1e3);
            peak = peak.max(status_kib("VmHWM:").unwrap_or(0).saturating_sub(before));
            let (rows, h) = hash(&result);
            assert!(
                found.is_none_or(|f| f == (rows, h.0)),
                "{name}: runs differ"
            );
            found = Some((rows, h.0));
        }
        let (rows, h) = found.expect("a run");
        let times: Vec<String> = times.iter().map(|t| format!("{t:.1}")).collect();
        println!(
            "{name:<34} {:>28} ms  cpu {cpu:>8.1}  +{:>5} MiB  {rows:>9} rows  {h:016x}",
            times.join(" "),
            peak >> 10
        );
    }
}

fn paths(found: &[SimplePath]) -> (usize, Hash) {
    let h = found.iter().fold(Hash::new(), |h, p| {
        h.ids(&[u32::MAX]).ids(&p.node).floats(&p.cost)
    });
    (found.len(), h)
}

fn main() {
    let number = |name: &str| arg(name).map(|v| v.parse::<usize>().expect("a number"));
    let edges = number("--edges").unwrap_or(1_000_000);
    let scale = number("--scale").map_or_else(|| (edges / 16).ilog2(), |s| s as u32);
    let r = Runner {
        only: arg("--only").map_or(vec![], |o| o.split(',').map(String::from).collect()),
        repeat: number("--repeat").unwrap_or(3),
    };
    let order = match std::env::args().any(|a| a == "--plain") {
        true => NodeOrder::AsGiven,
        false => NodeOrder::InDegree,
    };
    let n = 1usize << scale;
    let (src, dst) = match std::env::args().any(|a| a == "--grid") {
        true => grid(n),
        false => rmat(edges, scale, 42),
    };
    let edges = src.len();
    let mut st = 41u64;
    let row_weights: Vec<f64> = (0..edges)
        .map(|_| 1.0 + (next(&mut st) % 1000) as f64 / 10.0)
        .collect();
    let w = Some(&row_weights[..]);
    let keep: Vec<bool> = (0..edges)
        .map(|_| !next(&mut st).is_multiple_of(4))
        .collect();
    let mask = EdgeMask::from_bools(&keep);
    let mask = Some(&mask);
    println!(
        "{edges} edges, 2^{scale} nodes, {} threads",
        rayon_threads()
    );
    let ready = |t: Topology| {
        t.out().edge_ids(0);
        t.incoming().edge_ids(0);
        t.nodes_in_original_order();
        t
    };
    use Direction::{Both, In, Out};

    if r.only.is_empty()
        || !r
            .only
            .iter()
            .all(|o| o.starts_with("dag") || o.starts_with("two"))
    {
        let g = ready(Topology::build_ordered(n, src.clone(), dst.clone(), order));
        // Nodes with an edge, spread over the ids.
        let linked: Vec<u32> = (0..n as u32).filter(|&v| g.out().degree(v) > 0).collect();
        let some = |k: usize| -> Vec<u32> {
            linked
                .iter()
                .copied()
                .step_by((linked.len() / k).max(1))
                .take(k)
                .collect()
        };
        let hub = (0..n as u32).max_by_key(|&v| g.out().degree(v)).unwrap();
        for (what, seeds) in [("1", vec![hub]), ("100", some(100)), ("10k", some(10_000))] {
            for (d, dir) in [("out", Out), ("both", Both)] {
                r.case(
                    &format!("hop-set-{what}-{d}"),
                    || k_hop_from_set_masked(&g, None, &seeds, 10, dir),
                    |(v, d)| (v.len(), Hash::new().ids(v).ids(d)),
                );
                let (v, dist) = k_hop_from_set_masked(&g, None, &seeds, 10, dir);
                r.case(
                    &format!("nearest-seeds-{what}-{d}"),
                    || nearest_seeds_masked(&g, None, &seeds, &v, &dist, dir),
                    |x| (x.len(), Hash::new().ids(x)),
                );
            }
            for (kind, w) in [("unweighted", None), ("weighted", w)] {
                r.case(
                    &format!("distances-{kind}-{what}"),
                    || distances_from_set_masked(&g, None, w, &seeds, None, Out),
                    |d| {
                        let p: Vec<u32> = d
                            .predecessor
                            .iter()
                            .map(|p| p.unwrap_or(u32::MAX))
                            .collect();
                        let h = Hash::new().ids(&d.node).floats(&d.distance);
                        (d.len(), h.ids(&d.hops).ids(&p))
                    },
                );
            }
        }
        r.case(
            "bfs-hub",
            || bfs_distances(&g, hub, Out),
            |d| (d.len(), Hash::new()),
        );

        let labels = |l: &Vec<u32>| (l.len(), Hash::new().ids(l));
        r.case(
            "components-weak",
            || connected_components_weak(&g, None),
            labels,
        );
        r.case(
            "components-strong",
            || connected_components_strong(&g, None),
            labels,
        );
        let tree = |t: &EdgeScores| (t.edge.len(), Hash::new().ids(&t.edge).floats(&t.score));
        for (name, w, mask) in [
            ("spanning-tree", None, None),
            ("spanning-tree-weighted", w, None),
            ("spanning-tree-weighted-masked", w, mask),
        ] {
            r.case(name, || spanning_tree(&g, w, mask, Objective::Min), tree);
        }
        let max = || spanning_tree(&g, w, None, Objective::Max);
        r.case("spanning-tree-weighted-max", max, tree);
        let cycle = |c: &Cycle| (c.edge.len(), Hash::new().ids(&c.edge));
        r.case("find-cycle-cyclic", || find_cycle(&g, None, None), cycle);
        r.case("find-cycle-from", || find_cycle(&g, None, Some(hub)), cycle);

        if [
            "modularity",
            "modularity-masked",
            "modularity-weighted",
            "louvain",
        ]
        .iter()
        .any(|n| r.wants(n))
        {
            r.case("louvain", || louvain(&g, None, 1.0, Some(1), false), labels);
            let l = louvain(&g, None, 1.0, Some(1), true);
            let k = l.iter().max().map_or(0, |&m| m as usize + 1);
            for (name, w, mask) in [
                ("modularity", None, None),
                ("modularity-masked", None, mask),
                ("modularity-weighted", w, None),
            ] {
                r.case(
                    name,
                    || community_totals(&g, w, mask, &l, k),
                    |t| {
                        let q = [t.modularity(1.0).unwrap(), t.coverage().unwrap()];
                        let h = Hash::new().floats(&t.internal).floats(&t.cut).floats(&q);
                        (k, h)
                    },
                );
            }
        }
        r.case(
            "degree-both",
            || degree(&g, None, Both),
            |d| (d.len(), Hash::new()),
        );

        let sims = |s: &Similarities| {
            let h = Hash::new().ids(&s.node).ids(&s.other).floats(&s.similarity);
            (s.node.len(), h.ids(&s.shared))
        };
        use SimilarityMetric::{AdamicAdar, Cosine, Jaccard};
        r.case(
            "triangles",
            || triangle_count(&g, None),
            |t| (t.len(), Hash::new()),
        );
        let hundred = some(100);
        for (name, metric, w, seeds, cutoff, dir) in [
            ("sim-seeds100", Jaccard, None, Some(&hundred), None, Both),
            (
                "sim-seeds100-weighted",
                Cosine,
                w,
                Some(&hundred),
                None,
                Both,
            ),
            ("sim-all-cutoff100-out", Jaccard, None, None, Some(100), Out),
            ("sim-all-cutoff100", Jaccard, None, None, Some(100), Both),
            ("sim-all-out", Jaccard, None, None, None, Out),
            ("sim-all-adamic", AdamicAdar, None, None, None, Both),
            ("sim-all-weighted", Jaccard, w, None, None, Both),
        ] {
            let limits = SimilarityLimits {
                top_k: Some(10),
                min_similarity: None,
                degree_cutoff: cutoff,
            };
            let run = || node_similarity(&g, None, w, seeds.map(|s| &s[..]), metric, limits, dir);
            r.case(name, run, sims);
        }
        let few: Vec<(u32, u32)> = some(100).into_iter().map(|a| (a, hub)).collect();
        let mut any = || linked[(next(&mut st) % linked.len() as u64) as usize];
        let many: Vec<(u32, u32)> = (0..1_000_000).map(|_| (any(), any())).collect();
        for (name, pairs, w, metric) in [
            ("pairs-100", &few, None, Jaccard),
            ("pairs-100-adamic", &few, None, AdamicAdar),
            ("pairs-1m", &many, None, Jaccard),
            ("pairs-1m-adamic", &many, None, AdamicAdar),
            ("pairs-1m-weighted", &many, w, Jaccard),
        ] {
            for (d, dir) in [("", Both), ("-out", Out)] {
                let run = || pair_similarity(&g, None, w, pairs, metric, dir);
                r.case(&format!("{name}{d}"), run, sims);
            }
        }

        // From the hub's reach, a target far from it by the sum of weights.
        let d = distances_from_set_masked(&g, None, w, &[hub], None, Out);
        let far = d.node[d.len() * 9 / 10];
        let from = linked[linked.len() / 2];
        for (kind, w) in [("unweighted", None), ("weighted", w)] {
            for (what, s, t) in [("hub-far", hub, far), ("mid-hub", from, hub)] {
                r.case(
                    &format!("one-path-{kind}-{what}"),
                    || match w {
                        None => shortest_path(&g, s, t, Out),
                        Some(w) => shortest_path_weighted(&g, w, s, t, Out),
                    },
                    |p| (p.as_ref().map_or(0, Vec::len), Hash::new()),
                );
                for k in [3, 20] {
                    r.case(
                        &format!("k-paths-{kind}-{what}-{k}"),
                        || k_shortest_paths(&g, None, w, s, t, k, Out),
                        |p| paths(p),
                    );
                }
                r.case(
                    &format!("all-paths-{kind}-{what}"),
                    || all_shortest_paths(&g, None, w, s, t, 1000, Out),
                    |p| paths(&p.paths),
                );
            }
        }
    }

    if r.only.is_empty() || r.only.iter().any(|o| o.starts_with("dag")) {
        // Each node's place in a shuffled order, so that a node's degree
        // says nothing of its layer.
        let mut place: Vec<u32> = (0..n as u32).collect();
        for i in (1..n).rev() {
            place.swap(i, (next(&mut st) % (i as u64 + 1)) as usize);
        }
        let mut from = Vec::with_capacity(edges);
        let mut to = Vec::with_capacity(edges);
        let mut wd = Vec::with_capacity(edges);
        for e in 0..edges {
            let (a, b) = (src[e], dst[e]);
            if a != b {
                let up = place[a as usize] < place[b as usize];
                from.push(if up { a } else { b });
                to.push(if up { b } else { a });
                wd.push(row_weights[e]);
            }
        }
        let g = ready(Topology::build_ordered(n, from, to, order));
        for (d, dir) in [("out", Out), ("in", In)] {
            r.case(
                &format!("dag-topological-sort-{d}"),
                || topological_sort(&g, None, dir).unwrap(),
                |o| {
                    let layers = *o.layer.last().unwrap() as usize + 1;
                    (layers, Hash::new().ids(&o.node).ids(&o.layer))
                },
            );
        }
        for (name, w) in [
            ("dag-longest-path", None),
            ("dag-longest-path-weighted", Some(&wd[..])),
        ] {
            r.case(
                name,
                || longest_path(&g, None, w, Out).unwrap(),
                |p| (p.node.len(), Hash::new().ids(&p.node).floats(&p.cost)),
            );
        }
        r.case(
            "dag-find-cycle",
            || find_cycle(&g, None, None),
            |c| (c.edge.len(), Hash::new()),
        );
        r.case(
            "dag-components-strong",
            || connected_components_strong(&g, None),
            |l| (l.len(), Hash::new()),
        );
    }

    if r.only.is_empty() || r.only.iter().any(|o| o.starts_with("two")) {
        let to = dst.iter().map(|&d| d + n as u32).collect();
        let g = ready(Topology::build_ordered(2 * n, src, to, order));
        r.case(
            "two-sets",
            || bipartite_sets(&g, None).unwrap(),
            |s| {
                (
                    s.len(),
                    s.iter().fold(Hash::new(), |h, &x| h.ids(&[u32::from(x)])),
                )
            },
        );
        r.case(
            "two-components-weak",
            || connected_components_weak(&g, None),
            |l| (l.len(), Hash::new()),
        );
        r.case(
            "two-matching",
            || max_matching(&g, None).unwrap(),
            |m| (m.edge.len(), Hash::new().ids(&m.edge)),
        );
        for (name, metric, cutoff, least) in [
            (
                "two-projection-cutoff50",
                ProjectionMetric::Count,
                Some(50),
                1,
            ),
            (
                "two-projection-newman-cutoff50",
                ProjectionMetric::Newman,
                Some(50),
                1,
            ),
            ("two-projection-shared5", ProjectionMetric::Jaccard, None, 5),
        ] {
            r.case(
                name,
                || bipartite_projection(&g, None, metric, least, cutoff, Out),
                |p| {
                    let h = Hash::new().ids(&p.src).ids(&p.dst).floats(&p.weight);
                    (p.src.len(), h.ids(&p.shared))
                },
            );
        }
    }
}

fn rayon_threads() -> String {
    std::env::var("RAYON_NUM_THREADS").unwrap_or_else(|_| {
        std::thread::available_parallelism().map_or("?".into(), |n| n.to_string())
    })
}
