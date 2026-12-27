//! One kernel on one R-MAT graph, for measuring a change to it (#420, #454,
//! #422).
//!
//! Prints the kernel's wall time, the CPU time it used (all threads) and a
//! hash of its result, so two builds can be compared and shown to agree. Run
//! it under `/usr/bin/time -v` for the process's peak resident memory; with
//! `--kernel none` that is the cost of the graph alone.
//!
//! ```text
//! cargo run --release -p ursa-core --example rmat_kernel -- \
//!     --kernel triangles --edges 16000000 --scale 20
//! cargo run --release -p ursa-core --example rmat_kernel -- \
//!     --kernel betweenness --edges 32000000 --scale 21 --sources 105
//! cargo run --release -p ursa-core --example rmat_kernel -- \
//!     --kernel label-propagation --edges 32000000 --scale 21 [--parallel]
//! cargo run --release -p ursa-core --example rmat_kernel -- \
//!     --kernel closeness --edges 1000000 --scale 16 [--direction both]
//! ```
//!
//! `--scale` is the log2 of the node slots (default: `edges / 16` slots, as
//! Graph500). `--vertices V` spreads the slots evenly among `V` nodes, the
//! rest isolated, as a vertex table would (#326). `--sources K` is the size of
//! the betweenness sample. The R-MAT edges are those of the Graph500 generator
//! (quadrants 0.57, 0.19, 0.19, 0.05) from a seeded stream, so every run sees
//! the same graph. The thread count is rayon's (`RAYON_NUM_THREADS`).
//!
//! `--kernel label-propagation` runs up to `--max-iter` (20) sweeps (seed 1),
//! serially or, with `--parallel`, in parallel sub-rounds (#453), and prints
//! the community count and modularity with the hash. `--planted P` replaces the R-MAT graph with a
//! planted-partition one: `edges / 16` nodes in communities of 16 to 79 nodes,
//! with P% of the edges drawn between communities.
//!
//! `--kernel louvain` is `louvain(g, seed => 1)` (resolution 1), serially or,
//! with `--parallel`, in parallel sub-rounds (#387), and prints the community
//! count and modularity with the hash, as label propagation does (#268):
//!
//! ```text
//! cargo run --release -p ursa-core --example rmat_kernel -- \
//!     --kernel louvain --edges 16000000 --scale 20
//! ```
//!
//! With `--initial`, it starts from the communities of a run with the next seed
//! that one node in twenty has lost and one in twenty changed, as `louvain(g,
//! seed => 1, initial => ...)` does, and only that is timed.
//!
//! `--kernel leiden` is `leiden(g, seed => 1)` and prints, with those, how many
//! of its communities are in more than one piece (none; URSA-202). For it and
//! louvain, `--seed S` and `--resolution R` set the two, and `--trace` prints the
//! lines the kernel says about its phases. `--local P` draws the graph's edges
//! between random nodes, P% of them less than 1,000 ids apart (0: a uniform
//! random graph):
//!
//! ```text
//! cargo run --release -p ursa-core --example rmat_kernel -- \
//!     --kernel leiden --edges 10000000 --scale 20 --trace
//! ```
//!
//! `--kernel edge-support`, `truss` and `cliques` (URSA-187) are
//! `edge_support`, `truss_number` and `maximal_cliques` (of `--min-size K`
//! nodes or more, default 3), the last giving up past `--max-cliques C` (20
//! million).
//!
//! `--kernel triads` is `triad_census` (URSA-189), its result the sixteen
//! counts.
//!
//! `--kernel label-propagation-synchronous`, `clustering-graphalytics`,
//! `clustering-fagiolo` and `brokerage-roles` (URSA-232) are
//! `label_propagation_synchronous` (`--max-iter N` rounds, default 10; a
//! weight per row with `--weighted`), the two directed clustering coefficients
//! and `brokerage_roles` (`brokerage-roles-by-chance`: its
//! `brokerage_roles_by_chance`, URSA-244), over `--groups G` groups (default 50) that every node
//! is in one of at random.
//!
//! `--kernel constraint`, `effective-size`, `local-efficiency` and
//! `local-bridges` (URSA-191) are the functions of those names; `--weighted`
//! gives the first two a weight per row.
//!
//! `--kernel coloring` (`--strategy largest_first`, `smallest_last` or
//! `dsatur`) and `independent-set` (`--seed S`) are the functions of those
//! names (URSA-200), over an undirected view already built.
//!
//! `--kernel trophic`, `trophic-incoherence`, `flow-hierarchy` and `reaching`
//! (URSA-199) are `trophic_levels`, `trophic_incoherence`, `flow_hierarchy`
//! (these three take `--weighted`) and `reaching_centrality`, along
//! `--direction` and exact with `--exact`. `--acyclic` points every edge at
//! the larger of its two node ids, for a graph without cycles. `--to-and-fro`
//! adds the reverse of every edge and drops those into node 0, so that levels
//! climb from it alone: with `--grid N --rows 1`, a path walked both ways.
//! `--residual` tells how far `trophic`'s levels are from their equations.
//!
//! `--kernel cascade`, `sir`, `voterank` and `influence` (URSA-198) are the
//! functions of the spread family along `--direction`: `cascade` and `sir` from
//! the `--sources K` nodes of `bfs`, over `--runs R` runs (1000); `cascade`
//! and `influence` with `--probability P` (0.1), or with `--per-row` a chance
//! per edge row from 0 to `2 P`; `sir` with `--beta B` (0.1),
//! `--gamma G` (0.5) and `--hops N` steps; `voterank` and `influence` for
//! `--k K` nodes (10).
//!
//! `--kernel min-node-cut` (URSA-207) is `min_node_cut` along `--direction`
//! between `--pairs P` (default 1) random pairs of nodes with an edge that no
//! edge joins, or with `--hubs` pairs of the nodes with the most edges;
//! `--set K` takes `K` such nodes at each end instead of one.
//! `--kernel global-min-cut` is the function of that name over the largest
//! component, with `--weighted` a weight per row and with `--integer` a whole
//! one, 1 to 10; `--core K` keeps the rows between nodes of core number `K`
//! or more, so the least degree is no cut of a few edges. `--torus` draws, in
//! place of R-MAT, a square grid that wraps round, `edges / 2` nodes, and
//! `--seam S` two of half the size with `S` rows between them.
//!
//! `--kernel max-flow` (URSA-241) is the value of `max_flow` along
//! `--direction` between ends picked as `min-node-cut`'s, joined or not, over
//! paths of at most `--hops K` edges (any length without it); `--weighted`
//! gives it a capacity per row.
//!
//! `--kernel rewire` (URSA-194) makes `--swaps S` attempts (default 10 an
//! edge) over the directed edges, or the pairs with `--undirected`, or with
//! `--keep-reciprocal` the edges with none the other way, or with
//! `--shuffle-reciprocal` those and the pairs with an edge each way, each
//! among themselves (URSA-242); `--copies N` makes `N` graphs in parallel
//! (URSA-232). `--kernel
//! fastrp` (URSA-196) embeds into `--dimensions D` (128) with the default
//! iteration weights, or with `--all-iterations` with four that are not 0;
//! `--weighted` gives it a weight per row, and `--direction both` the
//! undirected view, built in the first of `--repeat R` runs.
//!
//! `--kernel hits` is `hits` (`--weighted` for a weight per row), `components`
//! the weak components, and `components-without` those of the graph without
//! the `--drop K` (1) nodes of highest degree; `without-nodes` makes that
//! graph as an index of its own (URSA-249). `--shared` prints how many cores
//! the work of these was shared among, going by each thread's CPU time.
//!
//! `--by-degree` numbers the nodes by in-degree, as the engine does, and
//! prints how many of the in-edges lead to the first 16,384 of them (URSA-235).
//!
//! `--uniform` draws both ends of every edge uniformly, in place of R-MAT.
//! `--skew S` draws them toward the low ids, `n x^S` for a uniform `x`, sources
//! and targets by their own shuffles of the nodes: degrees with a heavy tail
//! (`S` 1: uniform), and with `--within P` P% of the edges stay within one of
//! `--groups G` groups of nodes, each with its own hubs. `--in-skew S` is
//! another `S` for the targets, and `--cut C` leaves out the first C ranks, so
//! that no hub has most of the edges. To any graph, `--hub P` adds a node that P% of the nodes
//! have an edge to, and `--pieces C` that many small components of 2 to 5
//! nodes, as a social network has them (URSA-246).
//! `--grid N` is the grid of `N x N` nodes instead, or `--rows R` rows of `N`
//! (`--rows 1`: a path).
//!
//! `--kernel algebraic-connectivity` and `fiedler` (URSA-201) run on the
//! graph's largest connected component, with `--max-iter` and `--tol`;
//! `fiedler --save FILE` writes the vector there, as little-endian `f64`s.
//!
//! `--kernel temporal` is `temporal_reach` (URSA-197) from each of
//! `--sources K` sources, picked as for `bfs`, over a time per edge row drawn
//! from the seconds of a year, or from `--times T` different ones (`--times
//! 1000`: days, as a follow's date).
//!
//! `--kernel scc` and `wcc` are the strongly and the weakly connected
//! components (URSA-231).
//!
//! `--edge-list FILE` reads the graph from a text file of an edge a line, its
//! two node numbers first, in place of drawing one (SNAP's format: a line that
//! starts with `#` is skipped). `--both-ways` adds the reverse of every edge
//! to any graph, and `--shuffle` numbers its nodes at random.
//!
//! `--kernel closeness` is exact unweighted closeness from every node, along
//! `--direction` (`out`, the default, `in` or `both`). `--sample K` estimates
//! it, or `closeness-weighted`, from `K` sampled nodes picked by `--seed`
//! (URSA-106), and `--compare 64,256,1024` runs the exact kernel once and
//! prints how far the estimate from each of those samples is from it (a
//! `--sample` of every node gives the same scores, sooner on a large graph):
//!
//! ```text
//! cargo run --release -p ursa-core --example rmat_kernel -- \
//!     --kernel closeness --edges 10000000 --scale 20 --sample 256
//! ```
//!
//! `--kernel harmonic` is unweighted harmonic centrality from the `--sample K`
//! nodes that closeness would pick, or from every node without it.
//!
//! `--kernel closeness-top-k` and `harmonic-top-k` (URSA-218) are the `--k K`
//! (10) nodes of highest closeness and harmonic centrality, by weight with
//! `--weighted`. They print how many nodes reach another, how many were
//! searched from and how many of those searches ran to the end.
//!
//! `--keep P` runs `closeness`, `betweenness` and their weighted forms on a
//! filtered graph: a mask that keeps P% of the edge rows, seeded (URSA-101).
//!
//! `--kernel bfs` is `bfs_distances` from `--sources K` sources (default 3: the
//! hub with the most out-edges, then nodes with an edge, evenly strided).
//! `--kernel hop --hops N` is `k_hop_distances_masked` to depth `N` from the
//! same sources (`--sources 1`: the hub alone), its rows hashed sorted, as
//! their order is not defined (and again in the order returned, which must
//! not depend on the thread count). `--kernel apl` is `avg_path_length` from
//! about `--sources K` sources. `--kernel path` is `shortest_path` from the
//! hub to each other source and to the last node id. Each follows
//! `--direction` (#452). `--kernel pairs --pairs P` is `shortest_path`
//! between `P` random pairs of nodes with an edge, searched from both ends
//! and then from the source alone, with the time and the nodes reached of
//! each (URSA-104; with `--cold` and direction `out`, both are one-ended).
//! `--cold` runs the kernel on a graph whose transpose
//! is not built, as a graph just loaded is: a search in direction `out` then
//! stays top-down (URSA-81). `--top-down-min E` reads a top-down level in
//! parallel from `E` frontier edges on, in place of the default (a number
//! above the edge count: never). `--repeat R` runs the kernel `R` times
//! on the one graph and prints each time:
//!
//! The weighted kernels (URSA-41) read a weight per edge row, drawn from a
//! seeded stream (`1.0` to `100.9`): `--kernel dijkstra` is
//! `dijkstra_distances` from the same sources as `bfs`, `--kernel distances`
//! is `distances`, which gives the paths too, `--kernel
//! path-weighted` is `shortest_path_weighted` from the hub to each other
//! source, `--kernel closeness-weighted` is weighted closeness from every
//! node, and `--kernel betweenness-weighted` is weighted Brandes from
//! `--sources K` sampled sources; each follows `--direction` where it has
//! one. The first three go on as delta-stepping once they have read enough
//! edges; `--delta-after E` fixes after how many (URSA-105; a number above
//! the edge count: never, the serial Dijkstra):
//!
//! `--kernel random-walk` is a walk of `--steps S` steps (default 20) from
//! `--walks W` nodes, evenly strided (default: every node), along
//! `--direction`, with `--return-factor P`, `--in-out-factor Q` and
//! `--weighted` (URSA-203). `--weighted` also gives `label-propagation` a
//! weight per edge (URSA-204), all 1 with `--unit-weights`. `--compressed` packs the adjacencies first,
//! and `--uniform` replaces the R-MAT edges with uniformly drawn ones. Both
//! kernels follow `--keep`:
//!
//! ```text
//! cargo run --release -p ursa-core --example rmat_kernel -- \
//!     --kernel random-walk --edges 10000000 --scale 20 --direction both \
//!     --return-factor 0.01 [--weighted] [--compressed]
//! cargo run --release -p ursa-core --example rmat_kernel -- \
//!     --kernel dijkstra --sources 3 --edges 32000000 --scale 21
//! cargo run --release -p ursa-core --example rmat_kernel -- \
//!     --kernel hop --hops 2 --sources 1 --edges 64000000 --scale 22
//! cargo run --release -p ursa-core --example rmat_kernel -- \
//!     --kernel bfs --edges 64000000 --scale 22 --cold
//! ```

use std::time::Instant;

use ursa_core::algo::brokerage_roles_by_chance;
use ursa_core::algo::{
    algebraic_connectivity, betweenness, betweenness_weighted, bfs_distances, brokerage_roles,
    cascade, closeness_directed, closeness_sampled, closeness_top_k, closeness_weighted_directed,
    clustering_coefficient, clustering_fagiolo, clustering_graphalytics, coloring,
    connected_components_strong, connected_components_weak, connected_components_weak_without,
    constraint, core_number, dijkstra_distances, distances_masked, edge_support, effective_size,
    fastrp, fiedler, flow_hierarchy, global_min_cut, harmonic_sampled, harmonic_top_k, hits,
    independent_set, influence_maximization, k_hop_distances_masked, keep_community_numbers,
    kept_nodes, label_propagation, label_propagation_synchronous, label_propagation_weighted,
    leiden, local_bridges, local_efficiency, louvain, louvain_levels, max_flow_value_between,
    maximal_cliques, min_node_cut, random_walk_with, reaching_centrality, rewire_copies,
    shortest_path, shortest_path_counted, shortest_path_weighted, sir, temporal_reach, trace,
    triad_census, triangle_count, trophic_incoherence, trophic_levels, truss_number, voterank,
    without_nodes, Chance, ColoringStrategy, FastRpParams, LeidenObjective, RewireEdges, Rmat,
    SpectralParams, Timetable, WalkOptions,
};
use ursa_core::catalog::stats::avg_path_length;
use ursa_core::{Direction, EdgeMask, NodeOrder, Topology};

/// splitmix64.
fn next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// `edges` R-MAT edges over `2^scale` node slots.
fn rmat(edges: usize, scale: u32, seed: u64) -> (Vec<u32>, Vec<u32>) {
    let model = Rmat::graph500(scale);
    (0..edges as u64).map(|i| model.edge(seed, i)).unzip()
}

/// The Rayleigh quotient of the unit vector `x` under the Laplacian of the
/// rows of `t`, and the length of its residual as a share of it.
fn rayleigh(t: &Topology, w: Option<&[f64]>, x: &[f64]) -> (f64, f64) {
    let (mut lx, mut energy) = (vec![0.0; x.len()], 0.0);
    for u in 0..x.len() {
        t.out().for_each_neighbor_row(u as u32, |v, e| {
            let across = x[u] - x[v as usize];
            let flow = w.map_or(1.0, |w| w[e as usize]) * across;
            lx[u] += flow;
            lx[v as usize] -= flow;
            energy += flow * across;
        });
    }
    let left = lx.iter().zip(x).map(|(lx, x)| (lx - energy * x).powi(2));
    (energy, left.sum::<f64>().sqrt() / energy)
}

/// A planted-partition graph: `edges / 16` nodes cut into consecutive
/// communities of 16 to 79 nodes; each edge's source drawn uniformly, and its
/// destination from the whole graph for `percent`% of the edges, from the
/// source's community otherwise.
fn planted(edges: usize, percent: usize) -> (usize, Vec<u32>, Vec<u32>) {
    let n = (edges / 16).max(16);
    let mut st = 7u64;
    let mut start = vec![0u32; n];
    let mut size = vec![0u32; n];
    let mut lo = 0usize;
    while lo < n {
        let len = (16 + (next(&mut st) % 64) as usize).min(n - lo);
        for u in lo..lo + len {
            start[u] = lo as u32;
            size[u] = len as u32;
        }
        lo += len;
    }
    let (src, dst) = (0..edges)
        .map(|_| {
            let s = (next(&mut st) % n as u64) as usize;
            let d = if (next(&mut st) % 100) < percent as u64 {
                (next(&mut st) % n as u64) as u32
            } else {
                start[s] + (next(&mut st) % u64::from(size[s])) as u32
            };
            (s as u32, d)
        })
        .unzip();
    (n, src, dst)
}

/// How many of the communities `labels` are in more than one piece, over the
/// edges taken as undirected.
fn in_pieces(t: &Topology, labels: &[u32]) -> usize {
    let mut root: Vec<u32> = (0..labels.len() as u32).collect();
    fn find(root: &mut [u32], mut u: u32) -> u32 {
        while root[u as usize] != u {
            root[u as usize] = root[root[u as usize] as usize];
            u = root[u as usize];
        }
        u
    }
    for u in 0..labels.len() as u32 {
        for &v in t.out().neighbors(u) {
            if labels[u as usize] == labels[v as usize] {
                let (a, b) = (find(&mut root, u), find(&mut root, v));
                root[a.max(b) as usize] = a.min(b);
            }
        }
    }
    let mut pieces = vec![0u32; labels.len()];
    for (u, &r) in root.iter().enumerate() {
        pieces[labels[u] as usize] += u32::from(r as usize == u);
    }
    pieces.iter().filter(|&&p| p > 1).count()
}

/// Modularity at `resolution` of the communities `labels` over the edges,
/// taken as undirected.
fn modularity(t: &Topology, labels: &[u32], resolution: f64) -> f64 {
    let out = t.out();
    let (mut tot, mut intra) = (vec![0.0f64; labels.len()], 0.0f64);
    let mut buf = Vec::new();
    for u in 0..t.n_nodes() as u32 {
        for &v in out.neighbors_in(u, &mut buf) {
            let (a, b) = (labels[u as usize], labels[v as usize]);
            tot[a as usize] += 1.0;
            tot[b as usize] += 1.0;
            if a == b {
                intra += 2.0;
            }
        }
    }
    let m2 = 2.0 * t.n_edges() as f64;
    intra / m2 - resolution * tot.iter().map(|x| (x / m2) * (x / m2)).sum::<f64>()
}

/// `k` search sources: the node with the most out-edges (the lowest such id),
/// then nodes with an edge, evenly strided over the ids.
fn search_sources(t: &Topology, k: usize) -> Vec<u32> {
    let n = t.n_nodes() as u32;
    let degree = |u: u32| t.out().degree(u) + t.incoming().degree(u);
    let hub = (0..n).max_by_key(|&u| (t.out().degree(u), std::cmp::Reverse(u)));
    let mut out: Vec<u32> = hub.into_iter().collect();
    let step = (n as usize / k.max(1)).max(1);
    let mut u = 0usize;
    while out.len() < k && u < n as usize {
        if degree(u as u32) > 0 && !out.contains(&(u as u32)) {
            out.push(u as u32);
            u += step;
        } else {
            u += 1;
        }
    }
    out
}

/// The edges of the largest connected component, its nodes numbered in order.
fn largest_component(n: usize, src: Vec<u32>, dst: Vec<u32>) -> (usize, Vec<u32>, Vec<u32>) {
    let labels = connected_components_weak(&Topology::build(n, src.clone(), dst.clone()), None);
    let mut size = vec![0usize; n];
    labels.iter().for_each(|&l| size[l as usize] += 1);
    let largest = (0..n).max_by_key(|&l| size[l]).unwrap_or(0) as u32;
    let mut number = vec![u32::MAX; n];
    let mut count = 0;
    for (v, &label) in labels.iter().enumerate() {
        if label == largest {
            number[v] = count;
            count += 1;
        }
    }
    let (src, dst): (Vec<u32>, Vec<u32>) = src
        .iter()
        .zip(&dst)
        .map(|(&s, &d)| (number[s as usize], number[d as usize]))
        .filter(|e| e.0 != u32::MAX)
        .unzip();
    println!("largest component: {count} nodes, {} edges", src.len());
    (count as usize, src, dst)
}

/// The graph of the text file at `path`: an edge a line, its two node numbers
/// first; a line that starts with `#` is a comment.
fn read_edges(path: &str) -> (usize, Vec<u32>, Vec<u32>) {
    let text = std::fs::read_to_string(path).expect("a readable edge list");
    let edge = |line: &str| {
        let mut ends = line.split_ascii_whitespace();
        let mut end = || ends.next()?.parse::<u32>().ok();
        Some((end()?, end()?))
    };
    let lines = text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty());
    let (src, dst): (Vec<u32>, Vec<u32>) = lines
        .map(|l| edge(l).unwrap_or_else(|| panic!("not an edge: {l}")))
        .unzip();
    let n = src.iter().chain(&dst).max().map_or(0, |&v| v as usize + 1);
    (n, src, dst)
}

fn arg(args: &[String], name: &str) -> Option<String> {
    let i = args.iter().position(|a| a == name)?;
    Some(args.get(i + 1).expect("a value").replace('_', ""))
}

/// The process's CPU time so far, user plus system, on every thread, in
/// seconds: C's `clock()`, which counts microseconds on Linux and on macOS
/// alike (`/proc/self/stat`, read before, is Linux's only, so a Mac printed
/// 0.0 CPU-s). Elsewhere it is not known.
/// A line of `/proc/self/status` in KiB (`VmRSS:`, `VmHWM:`), where there is
/// one.
fn status_kib(key: &str) -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with(key))?;
    line[key.len()..]
        .trim()
        .trim_end_matches("kB")
        .trim()
        .parse()
        .ok()
}

/// Resets the process's peak resident memory to what it holds now (Linux:
/// `clear_refs` 5) and returns that, so `VmHWM` after a kernel is its own
/// peak. `None` where that cannot be done.
fn reset_peak() -> Option<u64> {
    std::fs::write("/proc/self/clear_refs", "5").ok()?;
    status_kib("VmRSS:")
}

fn cpu_seconds() -> Option<f64> {
    #[cfg(unix)]
    {
        extern "C" {
            fn clock() -> std::ffi::c_ulong;
        }
        // SAFETY: `clock` takes nothing and reads only the process's times.
        let ticks = unsafe { clock() };
        // `(clock_t)-1` says the time is not available.
        if ticks != std::ffi::c_ulong::MAX {
            return Some(ticks as f64 / 1e6);
        }
    }
    None
}

/// The CPU seconds each thread of the process has used so far, by thread id,
/// the main thread first (Linux; empty elsewhere).
fn thread_seconds() -> Vec<(u32, f64)> {
    let tasks = std::fs::read_dir("/proc/self/task").into_iter().flatten();
    let mut threads: Vec<(u32, f64)> = tasks
        .filter_map(|task| {
            let task = task.ok()?;
            let id = task.file_name().to_str()?.parse().ok()?;
            let stat = std::fs::read_to_string(task.path().join("schedstat")).ok()?;
            let nanos: u64 = stat.split(' ').next()?.parse().ok()?;
            Some((id, nanos as f64 / 1e9))
        })
        .collect();
    threads.sort_unstable_by_key(|t| t.0);
    threads
}

/// The cores a run from `before` to `after` could have kept busy: its CPU
/// time over that of the main thread and the busiest pool thread, which wait
/// for each other. Unlike CPU over wall time, it says how evenly the work is
/// shared on a machine busy with something else too (URSA-249).
fn shared_among(before: &[(u32, f64)], after: &[(u32, f64)]) -> Option<f64> {
    let used: Vec<f64> = after
        .iter()
        .map(|(id, s)| s - before.iter().find(|b| b.0 == *id).map_or(0.0, |b| b.1))
        .collect();
    let (main, pool) = used.split_first()?;
    let longest = main + pool.iter().copied().fold(0.0, f64::max);
    (longest > 0.0).then(|| used.iter().sum::<f64>() / longest)
}

/// One probability per edge row, if there are any, or `p` for every edge.
fn chance(rows: &[f64], p: f64) -> Chance<'_> {
    match rows {
        [] => Chance::Same(p),
        rows => Chance::PerRow(rows),
    }
}

/// FNV-1a over 64-bit words.
fn fnv(words: impl Iterator<Item = u64>) -> u64 {
    words.fold(0xCBF2_9CE4_8422_2325, |h, w| {
        (h ^ w).wrapping_mul(0x0000_0100_0000_01B3)
    })
}

/// Says how far the closeness `estimate` is from the `exact` one: the relative
/// error of the nodes above zero, of those not far below the highest and of the
/// 100 highest, and Spearman's rank
/// correlation over those 100.
fn say_errors(exact: &[f64], estimate: &ursa_core::algo::ClosenessSample) {
    let errors = |nodes: &[usize]| {
        let of = |&v: &usize| (estimate.scores[v] / exact[v] - 1.0).abs();
        let max = nodes.iter().map(of).fold(0.0, f64::max);
        (nodes.iter().map(of).sum::<f64>() / nodes.len() as f64, max)
    };
    let mut nodes: Vec<usize> = (0..exact.len()).filter(|&v| exact[v] > 0.0).collect();
    let all = errors(&nodes);
    // Those that reach much of the graph: a node that reaches a handful has
    // too few distances in any sample.
    let top = nodes.iter().map(|&v| exact[v]).fold(0.0, f64::max);
    let far: Vec<usize> = nodes
        .iter()
        .copied()
        .filter(|&v| exact[v] >= top / 4.0)
        .collect();
    let far_errors = errors(&far);
    let order = |xs: &[f64], nodes: &mut [usize]| {
        nodes.sort_by(|&a, &b| xs[b].total_cmp(&xs[a]).then(a.cmp(&b)));
    };
    order(&estimate.scores, &mut nodes);
    let highest = nodes[..nodes.len().min(100)].to_vec();
    order(exact, &mut nodes);
    let top = &nodes[..nodes.len().min(100)];
    let kept = top.iter().filter(|v| highest.contains(v)).count();
    // Ranks from 0, tied scores at their mean rank.
    let ranks = |xs: &[f64]| -> Vec<f64> {
        let below = |v: usize| top.iter().filter(|&&u| xs[u] > xs[v]).count();
        let tied = |v: usize| top.iter().filter(|&&u| xs[u] == xs[v]).count();
        let rank = |&v: &usize| below(v) as f64 + (tied(v) - 1) as f64 / 2.0;
        top.iter().map(rank).collect()
    };
    let (a, b) = (ranks(exact), ranks(&estimate.scores));
    let mid = (top.len() - 1) as f64 / 2.0;
    let dot =
        |a: &[f64], b: &[f64]| -> f64 { a.iter().zip(b).map(|(x, y)| (x - mid) * (y - mid)).sum() };
    let rank = dot(&a, &b) / (dot(&a, &a) * dot(&b, &b)).sqrt();
    let top = errors(top);
    println!(
        "{} sampled, {} reachable: relative error mean {:.4}, max {:.4} over {} nodes above 0, \
         mean {:.4}, max {:.4} over the {} at a quarter of the highest or more; of the top 100 mean \
         {:.4}, max {:.4}, {kept} found, rank correlation {rank:.3}; longest {}, bound {:.3} of it",
        estimate.sources,
        estimate.reachable,
        all.0,
        all.1,
        nodes.len(),
        far_errors.0,
        far_errors.1,
        far.len(),
        top.0,
        top.1,
        estimate.longest,
        ursa_core::algo::ClosenessSample::error(estimate.reachable, exact.len()),
    );
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let number = |name: &str| arg(&args, name).map(|v| v.parse::<usize>().expect("a number"));
    let kernel = arg(&args, "--kernel").unwrap_or_else(|| "triangles".into());
    let edges = number("--edges").unwrap_or(5_000_000);
    let scale = number("--scale").map_or_else(
        || ((edges / 16).max(2) as f64).log2().round() as u32,
        |s| s as u32,
    );
    let slots = 1usize << scale;
    let vertices = number("--vertices").unwrap_or(slots);
    assert!(
        vertices >= slots,
        "--vertices is below the {slots} node slots"
    );
    let sources = number("--sources").unwrap_or(105);
    let parallel = args.iter().any(|a| a == "--parallel");
    let cold = args.iter().any(|a| a == "--cold");
    if let Some(edges) = number("--delta-after") {
        ursa_core::set_delta_stepping_min_edges(Some(edges as u64));
    }
    if let Some(edges) = number("--top-down-min") {
        ursa_core::set_top_down_parallel_min_edges(Some(edges as u64));
    }
    let flag = |name: &str| args.iter().any(|a| a == name);
    let factor = |name: &str| arg(&args, name).map_or(1.0, |v| v.parse().expect("a number"));
    let seed = number("--seed").unwrap_or(1) as u64;
    // As written: `arg` drops underscores.
    let edge_list = args.iter().position(|a| a == "--edge-list");
    let edge_list = edge_list.map(|i| args.get(i + 1).expect("a file").clone());
    let resolution =
        arg(&args, "--resolution").map_or(1.0, |v| v.parse::<f64>().expect("a number"));
    let tracing = args.iter().any(|a| a == "--trace");
    let hops = number("--hops").unwrap_or(2) as u32;
    let dir = match arg(&args, "--direction").as_deref() {
        None | Some("out") => Direction::Out,
        Some("in") => Direction::In,
        Some("both") => Direction::Both,
        Some(other) => panic!("--direction is out, in or both, not {other}"),
    };

    let (vertices, src, dst) = if let Some(file) = &edge_list {
        read_edges(file)
    } else if let Some(percent) = number("--planted") {
        planted(edges, percent)
    } else if let Some(side) = number("--grid") {
        let (side, rows) = (side as u32, number("--rows").unwrap_or(side) as u32);
        let across = (0..side * rows).filter(|v| v % side + 1 < side);
        let down = 0..side * (rows - 1);
        let (src, dst) = across
            .map(|v| (v, v + 1))
            .chain(down.map(|v| (v, v + side)))
            .unzip();
        ((side * rows) as usize, src, dst)
    } else if args.iter().any(|a| a == "--torus") {
        let seam = number("--seam").unwrap_or(0);
        let grids = 1 + usize::from(seam > 0);
        let side = ((edges / 2 / grids) as f64).sqrt() as u32;
        let cells = (0..side).flat_map(|r| (0..side).map(move |c| (r, c)));
        let at = |r: u32, c: u32| (r % side) * side + c % side;
        let (mut src, mut dst): (Vec<u32>, Vec<u32>) = cells
            .flat_map(|(r, c)| [(at(r, c), at(r, c + 1)), (at(r, c), at(r + 1, c))])
            .unzip();
        let n = side * side;
        if seam > 0 {
            for e in 0..src.len() {
                src.push(src[e] + n);
                dst.push(dst[e] + n);
            }
            for s in 0..seam as u32 {
                src.push(s * (n / seam as u32));
                dst.push(n + s * (n / seam as u32) + 1);
            }
        }
        (n as usize * grids, src, dst)
    } else if flag("--uniform") {
        let mut st = 42u64;
        let mut end = |_| (next(&mut st) % vertices as u64) as u32;
        let src: Vec<u32> = (0..edges).map(&mut end).collect();
        let dst = (0..edges).map(end).collect();
        (vertices, src, dst)
    } else if let Some(skew) = arg(&args, "--skew") {
        let skew: f64 = skew.parse().expect("a number");
        let mut st = 42u64;
        // Odd factors shuffle the nodes of a power of two.
        let (percent, groups) = (number("--within").unwrap_or(0), number("--groups"));
        let groups = groups.unwrap_or(50) as u64;
        let in_skew = arg(&args, "--in-skew").map_or(skew, |s| s.parse().expect("a number"));
        let cut = number("--cut").unwrap_or(0) as f64;
        let (src, dst) = (0..edges)
            .map(|_| {
                let mut end = |skew: f64, factor: u64| {
                    let least = (cut / slots as f64).powf(1.0 / skew);
                    let x = (next(&mut st) >> 11) as f64 / (1u64 << 53) as f64;
                    let x = least + (1.0 - least) * x;
                    let rank = (x.powf(skew) * slots as f64 - cut) as u64;
                    rank.wrapping_mul(factor) % slots as u64
                };
                let (u, v) = (end(skew, 0x9E37_79B1), end(in_skew, 0x85EB_CA77));
                let near = next(&mut st) % 100 < percent as u64;
                // The group of a node is its id's remainder.
                let v = if near { v - v % groups + u % groups } else { v };
                (u as u32, v.min(slots as u64 - 1) as u32)
            })
            .unzip();
        (vertices, src, dst)
    } else if let Some(percent) = number("--local") {
        let (mut st, n) = (42u64, vertices as u64);
        let (src, dst) = (0..edges)
            .map(|_| {
                let (s, d) = (next(&mut st) % n, next(&mut st) % n);
                let near = next(&mut st) % 100 < percent as u64;
                (s as u32, if near { (s + d % 1000) % n } else { d } as u32)
            })
            .unzip();
        (vertices, src, dst)
    } else {
        let (mut src, mut dst) = rmat(edges, scale, 42);
        let step = (vertices / slots) as u32;
        if step > 1 {
            src.iter_mut()
                .chain(dst.iter_mut())
                .for_each(|v| *v *= step);
        }
        (vertices, src, dst)
    };
    let (vertices, src, dst) = if flag("--hub") || flag("--pieces") {
        let (mut n, mut src, mut dst): (usize, Vec<u32>, Vec<u32>) = (vertices, src, dst);
        let mut st = 246u64;
        if let Some(percent) = number("--hub") {
            let to = n as u32;
            let from = (0..to).filter(|_| next(&mut st) % 100 < percent as u64);
            src.extend(from);
            dst.resize(src.len(), to);
            n += 1;
        }
        for _ in 0..number("--pieces").unwrap_or(0) {
            let size = 2 + (next(&mut st) % 4) as usize;
            for v in n + 1..n + size {
                src.push(v as u32);
                dst.push((n + (next(&mut st) % (v - n) as u64) as usize) as u32);
            }
            n += size;
        }
        (n, src, dst)
    } else {
        (vertices, src, dst)
    };
    let (src, dst) = if args.iter().any(|a| a == "--acyclic") {
        let pairs = src.iter().zip(&dst);
        pairs.map(|(&u, &v)| (u.min(v), u.max(v))).unzip()
    } else {
        (src, dst)
    };
    let (src, dst) = if args.iter().any(|a| a == "--to-and-fro") {
        let back = src.iter().zip(&dst).filter(|e| *e.0 != 0);
        let (from, to): (Vec<u32>, Vec<u32>) = back.map(|(&u, &v)| (v, u)).unzip();
        let ahead = src.iter().zip(&dst).filter(|e| *e.1 != 0);
        let ahead = ahead.map(|(&u, &v)| (u, v));
        ahead.chain(from.into_iter().zip(to)).unzip()
    } else {
        (src, dst)
    };
    let (mut src, mut dst) = (src, dst);
    if flag("--both-ways") {
        let ahead = src.len();
        src.extend_from_slice(&dst);
        dst.extend_from_slice(&src[..ahead]);
    }
    if flag("--shuffle") {
        let mut st = 59u64;
        let mut number: Vec<u32> = (0..vertices as u32).collect();
        for i in (1..number.len()).rev() {
            number.swap(i, (next(&mut st) % (i as u64 + 1)) as usize);
        }
        for v in src.iter_mut().chain(&mut dst) {
            *v = number[*v as usize];
        }
    }
    let edges = src.len();
    let spectral = matches!(kernel.as_str(), "algebraic-connectivity" | "fiedler");
    let (vertices, src, dst) = match spectral {
        true => largest_component(vertices, src, dst),
        false => (vertices, src, dst),
    };
    // The weights of the weighted kernels, one per edge row.
    let weighted = matches!(
        kernel.as_str(),
        "dijkstra" | "distances" | "path-weighted" | "closeness-weighted" | "betweenness-weighted"
    ) || flag("--weighted");
    let spread = if flag("--unit-weights") { 0.0 } else { 1.0 };
    let w: Vec<f64> = if weighted {
        let mut st = 41u64;
        (0..src.len())
            .map(|_| 1.0 + (next(&mut st) % 1000) as f64 / 10.0 * spread)
            .collect()
    } else {
        Vec::new()
    };
    // `--per-row`: the chances of `cascade` and `influence`, one per edge row,
    // uniform from 0 to twice `--probability`.
    let probabilities: Vec<f64> = if args.iter().any(|a| a == "--per-row") {
        let p = arg(&args, "--probability").map_or(0.1, |p| p.parse::<f64>().expect("a number"));
        let mut st = 53u64;
        (0..src.len())
            .map(|_| (next(&mut st) % 1000) as f64 / 500.0 * p)
            .collect()
    } else {
        Vec::new()
    };
    // The times of `temporal`, one per edge row.
    let at: Vec<i64> = if kernel == "temporal" {
        let mut st = 47u64;
        let times = number("--times").unwrap_or(31_536_000) as u64;
        (0..src.len())
            .map(|_| (next(&mut st) % times) as i64)
            .collect()
    } else {
        Vec::new()
    };
    let w: Vec<f64> = match args.iter().any(|a| a == "--integer") {
        true => w.iter().map(|x| (x / 10.0).floor().max(1.0)).collect(),
        false => w,
    };
    // `--keep P`: a filtered graph, P% of the edge rows kept (seeded), for
    // the centrality kernels (URSA-101).
    let mask = number("--keep").map(|percent| {
        let mut st = 43u64;
        let keep: Vec<bool> = (0..src.len())
            .map(|_| next(&mut st) % 100 < percent as u64)
            .collect();
        EdgeMask::from_bools(&keep)
    });
    let mask = mask.as_ref();
    // `--cold` builds the graph again below, after the sources are picked.
    let again = cold.then(|| (src.clone(), dst.clone()));
    let mut t = match flag("--by-degree") {
        true => {
            let t = Topology::build_ordered(vertices, src, dst, NodeOrder::InDegree);
            let first =
                (0..vertices.min(1 << 14) as u32).map(|v| u64::from(t.incoming().degree(v)));
            println!(
                "{} of the in-edges are the first 2^14 nodes'",
                first.sum::<u64>()
            );
            t
        }
        false => Topology::build(vertices, src, dst),
    };
    // Built before timing, as an index read from storage has them.
    // Not for `--cold` triangles or clustering: their graph is read with
    // neither the transpose nor the undirected view built.
    let triangle_family = kernel == "triangles" || kernel == "clustering";
    if !(cold && triangle_family) {
        t.incoming();
        if triangle_family || kernel == "coloring" || kernel == "independent-set" {
            t.undirected();
        }
    }
    if flag("--compressed") {
        t = t.compressed(None);
        t.incoming();
    }
    // The sources of `bfs` and `hop`, picked before the clock starts.
    let picked = search_sources(&t, sources);
    // The pairs of `pairs`: random nodes with an edge.
    let mut pairs = Vec::new();
    if kernel == "pairs" {
        let n = t.n_nodes() as u64;
        let has_edge = |u: u32| t.out().degree(u) + t.incoming().degree(u) > 0;
        let mut st = 104u64;
        while pairs.len() < number("--pairs").unwrap_or(200) {
            let (s, d) = ((next(&mut st) % n) as u32, (next(&mut st) % n) as u32);
            if has_edge(s) && has_edge(d) {
                pairs.push((s, d));
            }
        }
    }
    // The sources and targets of `min-node-cut` and `max-flow`.
    let mut ends: Vec<(Vec<u32>, Vec<u32>)> = Vec::new();
    if kernel == "min-node-cut" || kernel == "max-flow" {
        let n = t.n_nodes() as u32;
        let size = number("--set").unwrap_or(1);
        let degree = |u: u32| t.out().degree(u) + t.incoming().degree(u);
        let mut top: Vec<u32> = (0..n).collect();
        top.sort_by_key(|&u| std::cmp::Reverse(degree(u)));
        let mut hub = 0;
        let mut st = 207u64;
        // An edge between the ends leaves no node cut.
        let cut = kernel == "min-node-cut";
        let hubs = args.iter().any(|a| a == "--hubs");
        while ends.len() < number("--pairs").unwrap_or(1) {
            let mut one = |other: &[u32]| loop {
                let u = if hubs {
                    hub += 1;
                    top[hub - 1]
                } else {
                    (next(&mut st) % u64::from(n)) as u32
                };
                let joined = |v: &u32| {
                    *v == u
                        || cut && t.out().neighbors(u).contains(v)
                        || cut && t.incoming().neighbors(u).contains(v)
                };
                if degree(u) > 0 && !other.iter().any(joined) {
                    break u;
                }
            };
            let from: Vec<u32> = (0..size).map(|_| one(&[])).collect();
            let to = (0..size).map(|_| one(&from)).collect();
            ends.push((from, to));
        }
    }
    // The rows and nodes of `global-min-cut`.
    let mut part = (None, Vec::new());
    if kernel == "global-min-cut" {
        let core = number("--core").unwrap_or(0) as u32;
        let cores = core_number(&t, None);
        let deep: Vec<bool> = cores.iter().map(|&c| c >= core).collect();
        let rows = EdgeMask::induced(&t, &deep, mask);
        let labels = connected_components_weak(&t, Some(&rows));
        let mut size = vec![0usize; vertices];
        labels.iter().for_each(|&l| size[l as usize] += 1);
        let largest = (0..vertices).max_by_key(|&l| size[l]).unwrap_or(0);
        let keep: Vec<bool> = labels.iter().map(|&l| l as usize == largest).collect();
        let rows = EdgeMask::induced(&t, &keep, Some(&rows));
        println!("{} nodes, {} rows kept", size[largest], rows.n_kept());
        part = (Some(rows), keep);
    }
    let inc_degree: Vec<u32> = match kernel.contains("without") {
        true => (0..vertices as u32)
            .map(|v| t.incoming().degree(v))
            .collect(),
        false => Vec::new(),
    };
    if let Some((src, dst)) = again {
        // The same graph with no transpose built.
        t = match flag("--by-degree") {
            true => Topology::build_ordered(vertices, src, dst, NodeOrder::InDegree),
            false => Topology::build(vertices, src, dst),
        };
        if flag("--compressed") {
            t = t.compressed(None);
        }
    }
    let real = |name: &str, default: f64| {
        arg(&args, name).map_or(default, |v| v.parse::<f64>().expect("a number"))
    };
    let runs = number("--runs").unwrap_or(1000) as u32;
    let k = number("--k").unwrap_or(10) as u32;
    let solver = SpectralParams {
        max_iter: number("--max-iter").unwrap_or(1000) as u32,
        tol: arg(&args, "--tol").map_or(1e-6, |t| t.parse().expect("a number")),
        seed: number("--seed").map(|s| s as u64),
    };
    // `--repeat R`: the kernel R times over on the same graph, each timed.
    // Closeness from `k` sampled nodes, and against the exact scores.
    let sampled = |k: usize| {
        let weights = (kernel == "closeness-weighted").then_some(&w[..]);
        let share = (k as f64 - 0.5) / vertices as f64;
        closeness_sampled(&t, weights, mask, dir, true, share, Some(seed))
    };
    let compare = |exact: &[f64]| {
        let Some(counts) = arg(&args, "--compare") else {
            return;
        };
        for k in counts.split(',') {
            say_errors(exact, &sampled(k.parse().expect("a number")));
        }
    };
    // The nodes `components-without` and `without-nodes` keep: all but the
    // `--drop K` (1) with the most in- and out-edges.
    let mut kept = vec![true; t.n_nodes()];
    if kernel.contains("without") {
        let degree = |v: &u32| t.out().degree(*v) + inc_degree[*v as usize];
        let mut by_degree: Vec<u32> = (0..t.n_nodes() as u32).collect();
        by_degree.sort_by_key(|v| (std::cmp::Reverse(degree(v)), *v));
        for &v in &by_degree[..number("--drop").unwrap_or(1)] {
            kept[v as usize] = false;
        }
    }
    for _ in 0..number("--repeat").unwrap_or(1) {
        let mut communities = None;
        // Where `bfs` and `hop` stop the clock: before hashing their output.
        let mut stop = None;
        // Each thread's CPU time then, for the kernels that `--shared` is for.
        let mut busy = None;
        let mut rss_before = reset_peak();
        let threads = thread_seconds();
        let (mut start, mut cpu) = (Instant::now(), cpu_seconds());
        let mut result = match kernel.as_str() {
            "none" => String::new(),
            "triangles" => {
                let counts = triangle_count(&t, None);
                let total: u64 = counts.iter().sum();
                let hash = fnv(counts.iter().copied());
                format!("{} triangles, result hash {hash:016x}", total / 3)
            }
            "hits" => {
                let w = weighted.then_some(&w[..]);
                let run = hits(&t, w, mask, 100, 1e-8);
                stop = Some((start.elapsed().as_secs_f64(), cpu_seconds()));
                busy = Some(thread_seconds());
                let both = run.hubs.iter().chain(&run.authorities);
                let hash = fnv(both.map(|x| x.to_bits()));
                format!(
                    "{} iterations, converged {}, result hash {hash:016x}",
                    run.iterations, run.converged
                )
            }
            "components" => {
                let labels = connected_components_weak(&t, mask);
                stop = Some((start.elapsed().as_secs_f64(), cpu_seconds()));
                busy = Some(thread_seconds());
                let hash = fnv(labels.iter().map(|&l| u64::from(l)));
                format!("result hash {hash:016x}")
            }
            "components-without" => {
                let labels = connected_components_weak_without(&t, &kept, mask);
                let nodes = kept_nodes(&t, &kept);
                let labels: Vec<u32> = nodes.iter().map(|&v| labels[v as usize]).collect();
                stop = Some((start.elapsed().as_secs_f64(), cpu_seconds()));
                busy = Some(thread_seconds());
                let hash = fnv(labels.iter().map(|&l| u64::from(l)));
                format!("{} nodes, result hash {hash:016x}", labels.len())
            }
            "without-nodes" => {
                let sub = without_nodes(&t, &kept, mask);
                stop = Some((start.elapsed().as_secs_f64(), cpu_seconds()));
                busy = Some(thread_seconds());
                let out = sub.topology.out();
                let hash = fnv(out.offsets.iter().copied());
                let targets = fnv(out.targets.iter().map(|&v| u64::from(v)));
                let ids = fnv(out.edge_ids.iter().map(|&e| u64::from(e)));
                let rows = fnv(sub.edges().iter().map(|&e| u64::from(e)));
                format!(
                    "{} nodes, {} edges, result hash {hash:016x} {targets:016x} {ids:016x} \
                     {rows:016x}",
                    sub.topology.n_nodes(),
                    sub.topology.n_edges()
                )
            }
            "edge-support" | "truss" => {
                let rows = match kernel.as_str() {
                    "truss" => truss_number(&t, mask),
                    _ => edge_support(&t, mask),
                };
                let most = rows.count.iter().max().copied().unwrap_or(0);
                stop = Some((start.elapsed().as_secs_f64(), cpu_seconds()));
                let columns = [&rows.count, &rows.edge, &rows.src, &rows.dst];
                let hash = fnv(columns.into_iter().flatten().map(|&c| u64::from(c)));
                let m = rows.edge.len();
                format!("{m} edges, the largest {most}, result hash {hash:016x}")
            }
            "constraint" | "effective-size" => {
                let w = weighted.then_some(&w[..]);
                let scores = match kernel.as_str() {
                    "constraint" => constraint(&t, w, mask),
                    _ => {
                        let both = effective_size(&t, w, mask);
                        [both.size, both.efficiency].concat()
                    }
                };
                stop = Some((start.elapsed().as_secs_f64(), cpu_seconds()));
                let hash = fnv(scores.iter().map(|x| x.map_or(0, f64::to_bits)));
                let sum: f64 = scores.iter().flatten().sum();
                format!("sum {sum}, result hash {hash:016x}")
            }
            "coloring" => {
                let strategy = match arg(&args, "--strategy").as_deref() {
                    // `arg` drops underscores.
                    None | Some("largestfirst") => ColoringStrategy::LargestFirst,
                    Some("smallestlast") => ColoringStrategy::SmallestLast,
                    Some("dsatur") => ColoringStrategy::Dsatur,
                    Some(other) => panic!("no strategy {other}"),
                };
                let color = coloring(&t, mask, strategy);
                let hash = fnv(color.iter().map(|&c| u64::from(c)));
                let colors = color.iter().max().map_or(0, |c| c + 1);
                format!("{colors} colors, result hash {hash:016x}")
            }
            "cascade" => {
                let chance = chance(&probabilities, real("--probability", 0.1));
                let c = cascade(&t, mask, chance, &picked, dir, runs, None);
                let hash = fnv(c.steps.iter().copied());
                let hits = fnv(c.reached.iter().map(|&x| u64::from(x)));
                let reached: u64 = c.reached.iter().map(|&x| u64::from(x)).sum();
                let mean = reached as f64 / f64::from(runs);
                format!(
                    "{dir:?}, {runs} runs, mean size {mean}, result hash {hash:016x} {hits:016x}"
                )
            }
            "sir" => {
                let (beta, gamma) = (real("--beta", 0.1), real("--gamma", 0.5));
                let e = sir(&t, mask, beta, gamma, &picked, dir, hops, runs, None);
                let hash = fnv(e.infections.iter().chain(&e.recoveries).copied());
                let mean = e.infections.iter().sum::<u64>() as f64 / f64::from(runs);
                format!("{dir:?}, {runs} runs, {mean} infected, result hash {hash:016x}")
            }
            "closeness-top-k" | "harmonic-top-k" => {
                let (w, k) = (weighted.then_some(&w[..]), k as usize);
                let top = match kernel.as_str() {
                    "harmonic-top-k" => harmonic_top_k(&t, w, mask, k, dir),
                    _ => closeness_top_k(&t, w, mask, k, dir, true),
                };
                let score = top.score.iter().map(|s| s.to_bits());
                let hash = fnv(top.node.iter().map(|&v| u64::from(v)).chain(score));
                format!("{dir:?}, k {k}, {:?}, result hash {hash:016x}", top.work)
            }
            "voterank" => {
                let found = voterank(&t, mask, vertices, Some(k), dir);
                let hash = fnv(found.iter().map(|&v| u64::from(v)));
                format!("{dir:?}, {} nodes, result hash {hash:016x}", found.len())
            }
            "influence" => {
                let chance = chance(&probabilities, real("--probability", 0.1));
                let found = influence_maximization(&t, mask, |_| true, chance, k, dir, runs, None);
                let found = found.expect("the memory");
                let spread = found.gain.iter().sum::<u64>() as f64 / f64::from(runs);
                let hash = fnv(found.node.iter().map(|&v| u64::from(v)));
                let gains = fnv(found.gain.iter().copied());
                format!(
                    "{dir:?}, {runs} runs, spread {spread}, result hash {hash:016x} {gains:016x}"
                )
            }
            "independent-set" => {
                let set = independent_set(&t, mask, number("--seed").map(|s| s as u64));
                let hash = fnv(set.iter().map(|&x| u64::from(x)));
                let size = set.iter().filter(|&&x| x).count();
                format!("{size} nodes, result hash {hash:016x}")
            }
            "trophic" => {
                let run = trophic_levels(&t, weighted.then_some(&w[..]), mask, 1000, 1e-12);
                let hash = fnv(run.levels.iter().map(|x| x.map_or(0, f64::to_bits)));
                let most = run.levels.iter().flatten().fold(0.0f64, |m, &x| m.max(x));
                let without = run.levels.iter().filter(|x| x.is_none()).count();
                let mut said = format!(
                    "largest {most}, {without} without, {} iterations, converged {}, result \
                     hash {hash:016x}",
                    run.iterations, run.converged
                );
                if args.iter().any(|a| a == "--residual") {
                    let mut worst = 0.0f64;
                    for v in 0..t.n_nodes() as u32 {
                        let (mut total, mut sum) = (0.0, 0.0);
                        t.incoming().for_each_neighbor_row(v, |u, e| {
                            let w = if weighted { w[e as usize] } else { 1.0 };
                            total += w;
                            sum += w * run.levels[u as usize].unwrap_or(f64::NAN);
                        });
                        let mean = if total > 0.0 { sum / total } else { 0.0 };
                        let level = run.levels[v as usize];
                        worst = level.map_or(worst, |x| worst.max((1.0 + mean - x).abs()));
                    }
                    said += &format!(", largest residual {worst:.2e}");
                }
                said
            }
            "trophic-incoherence" => {
                let w = weighted.then_some(&w[..]);
                format!("{:?}", trophic_incoherence(&t, w, mask, 1000, 1e-12))
            }
            "flow-hierarchy" => {
                let w = weighted.then_some(&w[..]);
                format!("{:?}", flow_hierarchy(&t, w, mask))
            }
            "reaching" => {
                let sample = args.iter().any(|a| a == "--exact").then_some(1.0);
                let run = reaching_centrality(&t, mask, dir, sample);
                let hash = fnv(run.scores.iter().map(|x| x.to_bits()));
                format!(
                    "{dir:?}, {} targets, global {}, result hash {hash:016x}",
                    run.targets,
                    run.global()
                )
            }
            "algebraic-connectivity" => {
                let w = weighted.then_some(&w[..]);
                let run = algebraic_connectivity(&t, w, mask, solver);
                let value = run.value.unwrap_or(f64::NAN);
                let (rounds, done) = (run.iterations, run.converged);
                format!("{value:e}, {rounds} iterations, converged: {done}")
            }
            "fiedler" => {
                let w = weighted.then_some(&w[..]);
                let run = fiedler(&t, w, mask, solver);
                stop = Some((start.elapsed().as_secs_f64(), cpu_seconds()));
                let hash = fnv(run.vector.iter().map(|x| x.map_or(0, f64::to_bits)));
                let positive = run.vector.iter().flatten().filter(|x| **x > 0.0).count();
                let (rounds, done) = (run.iterations, run.converged);
                let x: Vec<f64> = run.vector.iter().map(|x| x.unwrap_or(0.0)).collect();
                if let Some(file) = arg(&args, "--save") {
                    let bytes: Vec<u8> = x.iter().flat_map(|x| x.to_le_bytes()).collect();
                    std::fs::write(file, bytes).expect("the --save file");
                }
                let (value, residual) = rayleigh(&t, w, &x);
                format!(
                    "{positive} nodes positive, {rounds} iterations, converged: {done}, \
                     quotient {value:e}, residual {residual:.1e} of it, result hash {hash:016x}"
                )
            }
            "local-efficiency" => {
                let scores = local_efficiency(&t, mask);
                let hash = fnv(scores.iter().map(|x| x.to_bits()));
                let mean = scores.iter().sum::<f64>() / vertices as f64;
                format!("mean {mean}, result hash {hash:016x}")
            }
            "local-bridges" => {
                let rows = local_bridges(&t, mask);
                let spans = rows.span.iter().map(|s| u64::from(s.unwrap_or(0)));
                let ids = [&rows.src, &rows.dst, &rows.edge].into_iter().flatten();
                let hash = fnv(spans.chain(ids.map(|&v| u64::from(v))));
                let most = rows.span.iter().flatten().max().copied().unwrap_or(0);
                let only = rows.span.iter().filter(|s| s.is_none()).count();
                let m = rows.edge.len();
                format!("{m} edges, {only} bridges, span up to {most}, result hash {hash:016x}")
            }
            "rewire" => {
                let undirected = args.iter().any(|a| a == "--undirected");
                let swaps = number("--swaps").map(|s| s as u64);
                let shuffle = args.iter().any(|a| a == "--shuffle-reciprocal");
                let edges_as = match args.iter().any(|a| a == "--keep-reciprocal") {
                    true => RewireEdges::KeepReciprocal,
                    false if shuffle => RewireEdges::ShuffleReciprocal,
                    false if undirected => RewireEdges::Undirected,
                    false => RewireEdges::Directed,
                };
                let copies = number("--copies").unwrap_or(1) as u32;
                let (src, dst) =
                    rewire_copies(&t, mask, edges_as, swaps, copies, 42).expect("memory");
                stop = Some((start.elapsed().as_secs_f64(), cpu_seconds()));
                let hash = fnv(src.iter().chain(&dst).map(|&v| u64::from(v)));
                format!("{} edges, result hash {hash:016x}", src.len())
            }
            "fastrp" => {
                let params = FastRpParams {
                    dimensions: number("--dimensions").unwrap_or(128),
                    iteration_weights: match args.iter().any(|a| a == "--all-iterations") {
                        true => &[0.5, 1.0, 1.0, 1.0],
                        false => &[0.0, 1.0, 1.0],
                    },
                    normalization_strength: 0.0,
                    seed: Some(42),
                };
                let w = weighted.then_some(&w[..]);
                let graph = match dir {
                    Direction::Out => &t,
                    Direction::In => panic!("--direction is out or both for fastrp"),
                    // Its undirected view, built here the first time.
                    Direction::Both => t.symmetric(),
                };
                let rows = fastrp(graph, w, mask, params);
                stop = Some((start.elapsed().as_secs_f64(), cpu_seconds()));
                let hash = fnv(rows.iter().map(|x| u64::from(x.to_bits())));
                format!("result hash {hash:016x}")
            }
            "cliques" => {
                let least = number("--min-size").unwrap_or(3);
                let cap = number("--max-cliques").unwrap_or(20_000_000) as u64;
                match maximal_cliques(&t, mask, |_| true, least, cap) {
                    Ok(found) => {
                        stop = Some((start.elapsed().as_secs_f64(), cpu_seconds()));
                        let ends = found.offsets.iter().map(|&o| o as u64);
                        let hash = fnv(ends.chain(found.members.iter().map(|&v| u64::from(v))));
                        let (n, rows) = (found.len(), found.members.len());
                        format!(
                            "{n} cliques of {least} or more, {rows} rows, result hash {hash:016x}"
                        )
                    }
                    Err(_) => format!("more than {cap} cliques of {least} or more"),
                }
            }
            "triads" => {
                let census = triad_census(&t, mask, vertices);
                let hash = fnv(census.iter().flat_map(|&c| [c as u64, (c >> 64) as u64]));
                format!("{census:?}, result hash {hash:016x}")
            }
            "min-node-cut" => {
                let cuts: Vec<Vec<u32>> = (ends.iter())
                    .map(|(s, d)| min_node_cut(&t, mask, s, d, dir).expect("no edge between"))
                    .collect();
                let sizes: Vec<usize> = cuts.iter().map(Vec::len).collect();
                let hash = fnv(cuts.iter().flat_map(|c| {
                    let nodes = c.iter().map(|&v| u64::from(v));
                    nodes.chain([u64::MAX])
                }));
                let shown = &sizes[..sizes.len().min(8)];
                format!("{dir:?}, cuts of {shown:?}, result hash {hash:016x}")
            }
            "max-flow" => {
                let w = weighted.then_some(&w[..]);
                let steps = number("--hops").map(|k| k as u32);
                let flows: Vec<String> = (ends.iter())
                    .map(
                        |(s, d)| match max_flow_value_between(&t, mask, w, s, d, dir, steps) {
                            Ok(value) => value.to_string(),
                            Err(e) => e.to_string(),
                        },
                    )
                    .collect();
                let hash = fnv(flows.iter().flat_map(|f| f.bytes().map(u64::from)));
                format!("{dir:?}, flows {flows:?}, result hash {hash:016x}")
            }
            "global-min-cut" => {
                let w = weighted.then_some(&w[..]);
                let keep = |v: u32| part.1[v as usize];
                match global_min_cut(&t, part.0.as_ref(), w, keep, 10_000_000_000) {
                    Ok(cut) => {
                        let weight = cut.weight.unwrap_or(-1.0);
                        let words = cut.side.iter().map(|&s| u64::from(s));
                        let hash = fnv(words.chain([weight.to_bits()]));
                        let other: usize = cut.side.iter().map(|&s| s as usize).sum();
                        format!("weight {weight}, {other} on side 1, result hash {hash:016x}")
                    }
                    Err(e) => format!("too much work: {e:?}"),
                }
            }
            "clustering" => {
                let c = clustering_coefficient(&t, None);
                let hash = fnv(c.iter().map(|x| x.to_bits()));
                format!("result hash {hash:016x}")
            }
            "clustering-graphalytics" | "clustering-fagiolo" => {
                let c = match kernel.as_str() {
                    "clustering-fagiolo" => clustering_fagiolo(&t, mask),
                    _ => clustering_graphalytics(&t, mask),
                };
                let hash = fnv(c.iter().map(|x| x.to_bits()));
                format!("result hash {hash:016x}")
            }
            "brokerage-roles" | "brokerage-roles-by-chance" => {
                let count = number("--groups").unwrap_or(50).max(1) as u64;
                let mut st = 5u64;
                let groups: Vec<Option<u32>> = (0..vertices)
                    .map(|_| Some((next(&mut st) % count) as u32))
                    .collect();
                if kernel == "brokerage-roles-by-chance" {
                    let chance = brokerage_roles_by_chance(&t, mask, &groups);
                    let bits = chance.iter().flat_map(|c| c.mean.iter().chain(&c.sd));
                    let hash = fnv(bits.map(|x| x.to_bits()));
                    format!("result hash {hash:016x}")
                } else {
                    let roles = brokerage_roles(&t, mask, &groups);
                    let mut sums = [0u64; 5];
                    for (i, &c) in roles.iter().flat_map(|r| r.iter().enumerate()) {
                        sums[i] += c;
                    }
                    let hash = fnv(roles.iter().flatten().copied());
                    format!("{sums:?}, result hash {hash:016x}")
                }
            }
            "label-propagation-synchronous" => {
                let rounds = number("--max-iter").unwrap_or(10) as u32;
                let w = weighted.then_some(&w[..]);
                let run = label_propagation_synchronous(&t, w, mask, rounds, None);
                let hash = fnv(run.labels.iter().map(|&l| u64::from(l)));
                let (sweeps, converged) = (run.sweeps, run.converged);
                format!("{sweeps} rounds, converged {converged}, result hash {hash:016x}")
            }
            "betweenness" => {
                // A fraction that samples exactly `sources` nodes.
                let frac = (sources as f64 - 0.5) / vertices as f64;
                let bc = betweenness(&t, mask, Some(frac), Some(42));
                let hash = fnv(bc.iter().map(|x| x.to_bits()));
                format!("{sources} sources, result hash {hash:016x}")
            }
            "label-propagation" => {
                // Described after the clock stops: the modularity takes a pass.
                let sweeps = number("--max-iter").unwrap_or(20) as u32;
                let run = match flag("--weighted") {
                    true => label_propagation_weighted(&t, &w, mask, sweeps, Some(1), parallel),
                    false => label_propagation(&t, mask, sweeps, Some(1), parallel),
                };
                communities = Some(run.labels);
                format!("{} sweeps, converged {}", run.sweeps, run.converged)
            }
            "random-walk" => {
                let walks = number("--walks").unwrap_or(vertices).max(1);
                let starts: Vec<u32> = (0..walks)
                    .map(|i| (i as u64 * vertices as u64 / walks as u64) as u32)
                    .collect();
                let steps = number("--steps").unwrap_or(20) as u32;
                let options = WalkOptions {
                    direction: dir,
                    return_factor: factor("--return-factor"),
                    in_out_factor: factor("--in-out-factor"),
                    restart: 0.0,
                };
                let weights = flag("--weighted").then_some(&w[..]);
                let walked = random_walk_with(&t, mask, weights, &starts, steps, 1, None, options);
                stop = Some((start.elapsed().as_secs_f64(), cpu_seconds()));
                let hash = fnv(walked.node.iter().map(|&v| u64::from(v)));
                format!(
                    "{dir:?}, {walks} walks, {} rows, result hash {hash:016x}",
                    walked.node.len()
                )
            }
            "louvain" => {
                let given: Option<Vec<Option<u32>>> = flag("--initial").then(|| {
                    let from = louvain(&t, None, resolution, Some(seed + 1), parallel);
                    let other = |i: usize| from[(i * 7919 + 1) % from.len()];
                    let given = from.iter().enumerate().map(|(i, &c)| match i % 20 {
                        3 => None,
                        11 => Some(other(i)),
                        _ => Some(c),
                    });
                    given.collect()
                });
                if given.is_some() {
                    rss_before = reset_peak();
                    (start, cpu) = (Instant::now(), cpu_seconds());
                }
                let run = || match &given {
                    None => louvain(&t, None, resolution, Some(seed), parallel),
                    Some(given) => {
                        let levels = louvain_levels(
                            &t,
                            None,
                            None,
                            resolution,
                            Some(seed),
                            parallel,
                            Some(given),
                        );
                        let mut labels = levels.labels(usize::MAX);
                        keep_community_numbers(&mut labels, given);
                        labels
                    }
                };
                communities = Some(match tracing {
                    true => trace::traced(Box::new(|l| println!("  {l}")), run),
                    false => run(),
                });
                String::new()
            }
            "leiden" => {
                let q = LeidenObjective::Modularity;
                let run = || leiden(&t, None, None, q, resolution, Some(seed));
                communities = Some(match tracing {
                    true => trace::traced(Box::new(|l| println!("  {l}")), run),
                    false => run(),
                });
                String::new()
            }
            "bfs" => {
                let dists: Vec<Vec<i32>> =
                    picked.iter().map(|&s| bfs_distances(&t, s, dir)).collect();
                stop = Some((start.elapsed().as_secs_f64(), cpu_seconds()));
                let reached: usize = dists.iter().flatten().filter(|&&x| x > 0).count();
                let hash = fnv(dists.iter().flatten().map(|&x| x as i64 as u64));
                format!("{dir:?}, {sources} sources, {reached} reached, result hash {hash:016x}")
            }
            "hop" => {
                let seeds = &picked;
                let (s, r, d) = k_hop_distances_masked(&t, None, seeds, hops, dir);
                stop = Some((start.elapsed().as_secs_f64(), cpu_seconds()));
                let mut rows: Vec<(u32, u32, u32)> =
                    (0..s.len()).map(|i| (s[i], r[i], d[i])).collect();
                rows.sort_unstable();
                let hash = fnv(rows
                    .iter()
                    .map(|&(s, r, d)| (u64::from(s) << 32 | u64::from(r)) ^ (u64::from(d) << 56)));
                let in_order = fnv((0..s.len())
                    .map(|i| (u64::from(s[i]) << 32 | u64::from(r[i])) ^ (u64::from(d[i]) << 56)));
                format!(
                    "{dir:?}, n={hops}, {} seeds, {} rows, result hash {hash:016x}, \
                 in order {in_order:016x}",
                    seeds.len(),
                    rows.len()
                )
            }
            "path" => {
                // The last node id is often isolated: a search that ends nowhere.
                let last = vertices as u32 - 1;
                let targets = picked[1..].iter().copied().chain([last]);
                let paths: Vec<Option<Vec<u32>>> = targets
                    .map(|d| shortest_path(&t, picked[0], d, dir))
                    .collect();
                stop = Some((start.elapsed().as_secs_f64(), cpu_seconds()));
                let found = paths.iter().flatten().count();
                // A path's nodes, then a mark for its end (or for no path).
                let hash = fnv(paths.iter().flat_map(|p| {
                    let nodes = p.iter().flatten().map(|&v| u64::from(v));
                    nodes.chain([u64::MAX - u64::from(p.is_some())])
                }));
                format!(
                    "{dir:?}, {} targets, {found} found, result hash {hash:016x}",
                    paths.len()
                )
            }
            "pairs" => {
                // `--pairs P` random pairs of nodes with an edge, searched
                // from both ends and then from the source alone (URSA-104):
                // the same paths, the time and the nodes reached of each.
                let run = |two: bool| {
                    let start = Instant::now();
                    let got: Vec<_> = pairs
                        .iter()
                        .map(|&(s, d)| shortest_path_counted(&t, None, s, d, dir, two))
                        .collect();
                    (start.elapsed().as_secs_f64(), got)
                };
                let (t2, two) = run(true);
                let (t1, one) = run(false);
                stop = Some((start.elapsed().as_secs_f64(), cpu_seconds()));
                let same = two.iter().zip(&one).all(|(a, b)| a.0 == b.0);
                let found = one.iter().filter(|r| r.0.is_some()).count();
                let reached =
                    |r: &[(Option<Vec<u32>>, usize)]| r.iter().map(|x| x.1).sum::<usize>();
                format!(
                    "{dir:?}, {} pairs, {found} connected, same paths {same}; two-ended \
                     {:.3} ms/pair, {} nodes reached; one-ended {:.3} ms/pair, {} reached",
                    pairs.len(),
                    t2 * 1e3 / pairs.len() as f64,
                    reached(&two),
                    t1 * 1e3 / pairs.len() as f64,
                    reached(&one),
                )
            }
            "apl" => {
                let frac = (sources as f64 - 0.5) / vertices as f64;
                let apl = avg_path_length(&t, None, Some(frac), dir);
                format!("{dir:?}, {sources} sources, avg path length {apl}")
            }
            "dijkstra" => {
                let dists: Vec<Vec<f64>> = picked
                    .iter()
                    .map(|&s| dijkstra_distances(&t, &w, s, dir))
                    .collect();
                stop = Some((start.elapsed().as_secs_f64(), cpu_seconds()));
                let reached = dists.iter().flatten().filter(|x| x.is_finite()).count();
                let hash = fnv(dists.iter().flatten().map(|x| x.to_bits()));
                format!("{dir:?}, {sources} sources, {reached} reached, result hash {hash:016x}")
            }
            "distances" => {
                let found: Vec<_> = picked
                    .iter()
                    .map(|&s| distances_masked(&t, mask, Some(&w), s, None, dir))
                    .collect();
                stop = Some((start.elapsed().as_secs_f64(), cpu_seconds()));
                let reached: usize = found.iter().map(|d| d.len()).sum();
                let hash = fnv(found.iter().flat_map(|d| {
                    (0..d.len()).flat_map(|i| {
                        let before = d.predecessor[i].map_or(u64::MAX, u64::from);
                        let step = u64::from(d.node[i]) << 32 | u64::from(d.hops[i]);
                        [d.distance[i].to_bits(), step, before]
                    })
                }));
                format!("{dir:?}, {sources} sources, {reached} reached, result hash {hash:016x}")
            }
            "scc" | "wcc" => {
                let labels = match kernel.as_str() {
                    "scc" => connected_components_strong(&t, mask),
                    _ => connected_components_weak(&t, mask),
                };
                stop = Some((start.elapsed().as_secs_f64(), cpu_seconds()));
                let mut size = vec![0u32; labels.len()];
                labels.iter().for_each(|&l| size[l as usize] += 1);
                let count = size.iter().filter(|&&s| s > 0).count();
                let largest = size.iter().max().copied().unwrap_or(0);
                let hash = fnv(labels.iter().map(|&l| u64::from(l)));
                format!("{count} components, the largest {largest}, result hash {hash:016x}")
            }
            "temporal" => {
                let table = Timetable {
                    times: |e: u32| (at[e as usize], at[e as usize]),
                    ready: |t| t,
                    start: None,
                    end: None,
                };
                let found: Vec<_> = picked
                    .iter()
                    .map(|&s| temporal_reach(&t, mask, &[s], dir, &table))
                    .collect();
                stop = Some((start.elapsed().as_secs_f64(), cpu_seconds()));
                let reached: usize = found.iter().map(|d| d.node.len()).sum();
                let hash = fnv(found.iter().flat_map(|d| {
                    (0..d.node.len()).flat_map(|i| {
                        let before = d.predecessor[i].map_or(u64::MAX, u64::from);
                        let step = u64::from(d.node[i]) << 32 | u64::from(d.hops[i]);
                        [d.arrival[i] as u64, step, before]
                    })
                }));
                format!("{dir:?}, {sources} sources, {reached} reached, result hash {hash:016x}")
            }
            "path-weighted" => {
                let paths: Vec<Option<Vec<u32>>> = picked[1..]
                    .iter()
                    .map(|&d| shortest_path_weighted(&t, &w, picked[0], d, dir))
                    .collect();
                stop = Some((start.elapsed().as_secs_f64(), cpu_seconds()));
                let found = paths.iter().flatten().count();
                let hash = fnv(paths.iter().flat_map(|p| {
                    let nodes = p.iter().flatten().map(|&v| u64::from(v));
                    nodes.chain([u64::MAX - u64::from(p.is_some())])
                }));
                format!(
                    "{dir:?}, {} targets, {found} found, result hash {hash:016x}",
                    paths.len()
                )
            }
            "closeness" | "closeness-weighted" if number("--sample").is_some() => {
                let k = number("--sample").unwrap();
                let c = sampled(k);
                stop = Some((start.elapsed().as_secs_f64(), cpu_seconds()));
                // With every node sampled these are the exact scores.
                compare(&c.scores);
                let hash = fnv(c.scores.iter().map(|x| x.to_bits()));
                format!(
                    "{dir:?}, {} sampled, longest {}, result hash {hash:016x}",
                    c.sources, c.longest
                )
            }
            "harmonic" => {
                let k = number("--sample").unwrap_or(vertices);
                let share = (k as f64 - 0.5) / vertices as f64;
                let c = harmonic_sampled(&t, None, mask, dir, share, Some(seed));
                stop = Some((start.elapsed().as_secs_f64(), cpu_seconds()));
                let hash = fnv(c.scores.iter().map(|x| x.to_bits()));
                format!("{dir:?}, {} sampled, result hash {hash:016x}", c.sources)
            }
            "closeness-weighted" => {
                let c = closeness_weighted_directed(&t, &w, mask, dir, true);
                stop = Some((start.elapsed().as_secs_f64(), cpu_seconds()));
                compare(&c);
                let hash = fnv(c.iter().map(|x| x.to_bits()));
                format!("{dir:?}, result hash {hash:016x}")
            }
            "betweenness-weighted" => {
                let frac = (sources as f64 - 0.5) / vertices as f64;
                let bc = betweenness_weighted(&t, &w, mask, Some(frac), Some(42));
                let hash = fnv(bc.iter().map(|x| x.to_bits()));
                format!("{sources} sources, result hash {hash:016x}")
            }
            "closeness" => {
                let c = closeness_directed(&t, mask, dir, true);
                stop = Some((start.elapsed().as_secs_f64(), cpu_seconds()));
                compare(&c);
                let hash = fnv(c.iter().map(|x| x.to_bits()));
                format!("{dir:?}, result hash {hash:016x}")
            }
            other => {
                panic!(
                    "--kernel is triangles, betweenness, label-propagation, louvain, leiden, closeness, harmonic, \
                 random-walk, bfs, hop, apl, path, dijkstra, distances, path-weighted, closeness-weighted, \
                 betweenness-weighted, scc, wcc, temporal or none, not {other}"
                )
            }
        };
        let (wall, cpu_end) =
            stop.unwrap_or_else(|| (start.elapsed().as_secs_f64(), cpu_seconds()));
        let shared = shared_among(&threads, &busy.unwrap_or_else(thread_seconds));
        let cpu = cpu
            .zip(cpu_end)
            .map_or_else(|| "?".into(), |(a, b)| format!("{:.2}", b - a));
        if let Some(labels) = communities {
            let hash = fnv(labels.iter().map(|&l| u64::from(l)));
            let mut distinct = labels.clone();
            distinct.sort_unstable();
            distinct.dedup();
            result = format!(
                "{}, {} communities, modularity {:.5}, result hash {hash:016x}",
                if parallel { "parallel" } else { "serial" },
                distinct.len(),
                modularity(&t, &labels, resolution)
            );
            if kernel == "leiden" {
                result += &format!(", {} in pieces", in_pieces(&t, &labels));
            }
        }
        println!("{kernel}: {edges} edges, {vertices} nodes: {wall:.2} s wall, {cpu} CPU-s");
        if let Some(cores) = shared.filter(|_| flag("--shared")) {
            println!("shared among {cores:.2} cores");
        }
        if let (Some(before), Some(peak)) = (rss_before, status_kib("VmHWM:")) {
            // The kernel's own peak, above what the process held before it.
            println!(
                "peak RSS during the kernel: {} MiB ({} MiB before it, +{:.2} B/edge)",
                peak / 1024,
                before / 1024,
                (peak.saturating_sub(before) * 1024) as f64 / edges as f64
            );
        }
        println!("{result}");
    }
}
