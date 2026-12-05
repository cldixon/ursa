//! A top-down BFS level read on every thread is the level one thread reads
//! (URSA-81).
//!
//! A large top-down level is cut into blocks of frontier nodes and read in
//! parallel (`ursa-core/src/algo/frontier.rs`, `top_down_parallel`). The step
//! must find the same nodes in the same order as the serial loop, each from
//! the same frontier node: `k_hop` returns its rows in that order, and
//! `shortest_path` returns the path those parents spell. Here the parallel
//! step is forced onto every level with an edge, on skewed multigraphs
//! (hubs, self-loops, repeated edges, nodes with no edge), plain and
//! compressed, masked and not, in each direction, on 1, 2, 3 and 8 threads
//! and at several block counts. Every output must equal the one-thread
//! run's, and those are checked against searches written here.
//!
//! One test function: the threshold and the block count are process-wide.
#![cfg(feature = "rayon")]

use rayon::ThreadPoolBuilder;
use ursa_core::algo::{
    bfs_distances, k_hop_distances_masked, k_hop_reached_masked, shortest_path_masked,
};
use ursa_core::{Direction, EdgeMask, Topology};

/// splitmix64.
fn next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// About `m` rows over `n` node slots, skewed towards a few hubs scattered
/// over the ids, with self-loops and edges repeated three times; an eighth
/// of the slots are never used.
fn rows(n: u32, m: usize, seed: u64) -> (Vec<u32>, Vec<u32>) {
    let mut st = seed;
    let pick = |st: &mut u64| {
        let x = (next(st) % (1 << 20)) as f64 / (1 << 20) as f64;
        let rank = (x * x * x * (n - n / 8) as f64) as u64;
        (rank.wrapping_mul(0x9E37_79B9) % u64::from(n)) as u32
    };
    let (mut src, mut dst) = (Vec::new(), Vec::new());
    while src.len() < m {
        let (s, d) = (pick(&mut st), pick(&mut st));
        match next(&mut st) % 16 {
            0 => {
                src.push(s);
                dst.push(s);
            }
            1 => {
                src.extend([s, s, s]);
                dst.extend([d, d, d]);
            }
            _ => {
                src.push(s);
                dst.push(d);
            }
        }
    }
    (src, dst)
}

fn on_pool<T: Send>(threads: usize, f: impl FnOnce() -> T + Send) -> T {
    ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .expect("thread pool builds")
        .install(f)
}

struct Graph {
    n: u32,
    src: Vec<u32>,
    dst: Vec<u32>,
    mask: EdgeMask,
    /// The node with the most out-edges.
    hub: u32,
}

impl Graph {
    fn new(n: u32, m: usize, seed: u64) -> Graph {
        let (src, dst) = rows(n, m, seed);
        let keep: Vec<bool> = (0..src.len()).map(|e| e % 5 != 2).collect();
        let mut degree = vec![0u32; n as usize];
        for &s in &src {
            degree[s as usize] += 1;
        }
        let hub = (0..n).max_by_key(|&u| degree[u as usize]).unwrap();
        Graph {
            n,
            src,
            dst,
            mask: EdgeMask::from_bools(&keep),
            hub,
        }
    }

    /// The graph, built afresh: no transpose yet, so a search in direction
    /// `Out` stays top-down.
    fn topology(&self, packed: bool) -> Topology {
        let t = Topology::build(self.n as usize, self.src.clone(), self.dst.clone());
        if packed {
            t.compressed(None)
        } else {
            t
        }
    }

    fn masks(&self) -> [Option<&EdgeMask>; 2] {
        [None, Some(&self.mask)]
    }

    /// Sources and seeds: the hub, both ends of the ids, some in between.
    fn sources(&self) -> Vec<u32> {
        vec![self.hub, 0, self.n - 1, self.n / 3, self.n / 2 + 1]
    }
}

const DIRECTIONS: [Direction; 3] = [Direction::Out, Direction::In, Direction::Both];

/// One top-down search from `seeds`, as a queue on one thread: each node's
/// level (-1: not reached), each node's parent plus one, and the nodes in the
/// order found, to depth `k`.
fn queue_search(
    t: &Topology,
    mask: Option<&EdgeMask>,
    seeds: &[u32],
    k: u32,
    dir: Direction,
) -> (Vec<i32>, Vec<u32>, Vec<u32>) {
    let n = t.n_nodes();
    let mut level = vec![-1i32; n];
    let mut parent = vec![0u32; n];
    let mut order = Vec::new();
    let mut frontier = Vec::new();
    for &s in seeds {
        if (s as usize) < n && level[s as usize] < 0 {
            level[s as usize] = 0;
            parent[s as usize] = s + 1;
            frontier.push(s);
        }
    }
    for depth in 1..=k {
        let mut found = Vec::new();
        for &u in &frontier {
            t.for_each_neighbor(u, dir, mask, |v| {
                if level[v as usize] < 0 {
                    level[v as usize] = depth as i32;
                    parent[v as usize] = u + 1;
                    found.push(v);
                }
            });
        }
        if found.is_empty() {
            break;
        }
        order.extend_from_slice(&found);
        frontier = found;
    }
    (level, parent, order)
}

/// Every search's output on `g`, each on a graph built afresh.
fn run(g: &Graph) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for packed in [false, true] {
        for dir in DIRECTIONS {
            let name = |what: &str| format!("{what} {dir:?} packed={packed}");
            let t = g.topology(packed);
            let dists: Vec<Vec<i32>> = g
                .sources()
                .iter()
                .map(|&s| bfs_distances(&t, s, dir))
                .collect();
            out.push((name("bfs_distances"), format!("{dists:?}")));
            for (m, mask) in g.masks().into_iter().enumerate() {
                let name = |what: &str| format!("{what} {dir:?} packed={packed} mask={m}");
                // Paths first, on a graph with no transpose built.
                let t = g.topology(packed);
                let mut paths = Vec::new();
                for &s in &g.sources() {
                    for &d in &g.sources() {
                        paths.push(shortest_path_masked(&t, mask, s, d, dir));
                    }
                    // Out of range.
                    paths.push(shortest_path_masked(&t, mask, s, g.n, dir));
                }
                out.push((name("shortest_path"), format!("{paths:?}")));
                let t = g.topology(packed);
                for k in [1, 2, 3, 1000] {
                    // One seed (its levels may be split) and several.
                    let one = k_hop_distances_masked(&t, mask, &[g.hub], k, dir);
                    out.push((name(&format!("hop {k} hub")), format!("{one:?}")));
                    let mut seeds = g.sources();
                    seeds.extend([g.hub, g.n + 7]);
                    let many = k_hop_distances_masked(&t, mask, &seeds, k, dir);
                    out.push((name(&format!("hop {k} seeds")), format!("{many:?}")));
                    let reached = k_hop_reached_masked(&t, mask, &g.sources(), k, dir);
                    out.push((name(&format!("reached {k}")), format!("{reached:?}")));
                }
            }
        }
    }
    out
}

/// The one-thread outputs against the queue searches above, where a queue
/// says what they are: distances and reached sets everywhere, paths
/// everywhere (the path search is always top-down), and `k_hop`'s row order
/// in direction `Out`, where a graph with no transpose stays top-down.
fn check_reference(g: &Graph) {
    for packed in [false, true] {
        let t = g.topology(packed);
        for dir in DIRECTIONS {
            for &s in &g.sources() {
                let (level, _, _) = queue_search(&t, None, &[s], u32::MAX, dir);
                assert_eq!(bfs_distances(&g.topology(packed), s, dir), level);
            }
            for mask in g.masks() {
                for &s in &g.sources() {
                    let (level, parent, _) = queue_search(&t, mask, &[s], u32::MAX, dir);
                    for &d in &g.sources() {
                        let want = (level[d as usize] >= 0).then(|| {
                            let mut path = vec![d];
                            while *path.last().unwrap() != s {
                                path.push(parent[*path.last().unwrap() as usize] - 1);
                            }
                            path.reverse();
                            path
                        });
                        let got = shortest_path_masked(&g.topology(packed), mask, s, d, dir);
                        assert_eq!(got, want, "path {s}->{d} {dir:?} packed={packed}");
                    }
                }
                for k in [1, 2, 3, 1000] {
                    let (level, _, order) = queue_search(&t, mask, &[g.hub], k, dir);
                    let cold = g.topology(packed);
                    let (seeds, reached, hops) =
                        k_hop_distances_masked(&cold, mask, &[g.hub], k, dir);
                    assert!(seeds.iter().all(|&s| s == g.hub));
                    let want_hops: Vec<u32> =
                        reached.iter().map(|&v| level[v as usize] as u32).collect();
                    assert_eq!(hops, want_hops, "hop {k} {dir:?} packed={packed}");
                    if dir == Direction::Out {
                        assert_eq!(reached, order, "hop {k} order, packed={packed}");
                    } else {
                        let (mut a, mut b) = (reached, order);
                        a.sort_unstable();
                        b.sort_unstable();
                        assert_eq!(a, b, "hop {k} {dir:?} packed={packed}");
                    }
                    let (level, _, _) = queue_search(&t, mask, &g.sources(), k, dir);
                    let want: Vec<bool> = level.iter().map(|&l| l >= 0).collect();
                    let cold = g.topology(packed);
                    assert_eq!(
                        k_hop_reached_masked(&cold, mask, &g.sources(), k, dir),
                        want
                    );
                }
            }
        }
    }
}

#[test]
fn a_parallel_top_down_level_is_the_serial_one() {
    for g in [Graph::new(300, 2500, 0xA), Graph::new(6000, 50_000, 0xB)] {
        ursa_core::set_top_down_parallel_min_edges(None);
        ursa_core::set_block_count(None);
        // One thread takes every step serially.
        let reference = on_pool(1, || run(&g));
        on_pool(1, || check_reference(&g));
        for threads in [1, 2, 3, 8] {
            for blocks in [None, Some(1), Some(3), Some(64), Some(g.n as usize)] {
                // Every level with an edge is read in parallel.
                ursa_core::set_top_down_parallel_min_edges(Some(1));
                ursa_core::set_block_count(blocks);
                let got = on_pool(threads, || run(&g));
                ursa_core::set_block_count(None);
                ursa_core::set_top_down_parallel_min_edges(None);
                assert_eq!(got.len(), reference.len());
                for ((name, want), (_, got)) in reference.iter().zip(&got) {
                    assert!(
                        want == got,
                        "{name} differs at {threads} threads with blocks {blocks:?} (n={})",
                        g.n
                    );
                }
            }
        }
    }
}
