//! Edge ids built late are the edge ids built eagerly (#170).
//!
//! An index can build its out-adjacency's edge ids with the CSR (the eager
//! build), know them to be the identity (rows grouped by source), or read the
//! rows' sources back and build them on first read (a [`RowSource`]: in
//! memory here, or spilled to a temporary file). The in-adjacency's are then
//! the transpose's, also built late. Every kernel must give the same bytes on
//! each, plain, weighted and masked; and an unweighted, unmasked kernel must
//! never build them.
//!
//! A build may keep the rows' targets too (URSA-73), and the in-adjacency is
//! then a counting sort over them: the same arrays, on any thread count.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use ursa_core::algo::{
    betweenness, betweenness_weighted, bfs_distances, closeness_directed, closeness_weighted,
    clustering_coefficient, connected_components_strong, connected_components_weak, degree,
    dijkstra_distances, induced_edges, k_hop_distances_masked, label_propagation, louvain,
    louvain_weighted, neighbor_aggregate, pagerank, pagerank_pull, pagerank_weighted,
    random_walk_masked, symmetric_view_weighted, triangle_count, AggKind, PageRankParams,
};
use ursa_core::topology::{Direction, EdgeMask, NodeOrder, RowSource, Topology};

/// splitmix64.
fn next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// `m` skewed random rows over `n` nodes, with self-loops and parallel rows;
/// sorted by source when `sorted`.
fn rows(n: u32, m: usize, seed: u64, sorted: bool) -> (Vec<u32>, Vec<u32>) {
    let mut st = seed;
    let pick = |st: &mut u64| {
        // Squaring a uniform skews towards low ids: a few hubs.
        let x = (next(st) % n as u64) as f64 / n as f64;
        ((x * x) * n as f64) as u32
    };
    let mut pairs: Vec<(u32, u32)> = (0..m).map(|_| (pick(&mut st), pick(&mut st))).collect();
    if sorted {
        pairs.sort_by_key(|p| p.0);
    }
    pairs.into_iter().unzip()
}

/// How the out-adjacency's edge ids are had.
#[derive(Clone, Copy, Debug)]
enum Ids {
    Eager,
    InMemory,
    #[cfg(unix)]
    Spilled,
    /// In memory, the rows' targets kept too (URSA-73).
    InMemoryWithTargets,
    /// Spilled, the rows' targets too, as the engine builds a plain index.
    #[cfg(unix)]
    SpilledWithTargets,
}

fn build(n: u32, (s, d): &(Vec<u32>, Vec<u32>), order: NodeOrder, ids: Ids) -> Topology {
    let mut rows = |src: &[u32]| -> Option<Arc<dyn RowSource>> {
        match ids {
            Ids::Eager => None,
            Ids::InMemory | Ids::InMemoryWithTargets => Some(Arc::new(src.to_vec())),
            #[cfg(unix)]
            Ids::Spilled | Ids::SpilledWithTargets => Some(Arc::new(
                ursa_core::topology::SpilledRows::write(src).expect("a temporary file"),
            )),
        }
    };
    let keep_targets = match ids {
        Ids::InMemoryWithTargets => true,
        #[cfg(unix)]
        Ids::SpilledWithTargets => true,
        _ => false,
    };
    Topology::build_keeping_rows(
        n as usize,
        s.clone(),
        d.clone(),
        order,
        &mut rows,
        keep_targets,
    )
}

const LAZY: &[Ids] = &[
    Ids::InMemory,
    #[cfg(unix)]
    Ids::Spilled,
    Ids::InMemoryWithTargets,
    #[cfg(unix)]
    Ids::SpilledWithTargets,
];

/// Every kernel that reads no edge row, on `t`: none of them may build the
/// edge ids.
fn plain(t: &Topology) -> Vec<String> {
    let params = PageRankParams {
        damping: 0.85,
        max_iter: 50,
        tol: 1e-12,
    };
    vec![
        format!("{:?}", pagerank(t, None, params).scores),
        format!("{:?}", connected_components_weak(t, None)),
        format!("{:?}", connected_components_strong(t, None)),
        format!("{:?}", bfs_distances(t, 0, Direction::Out)),
        format!("{:?}", bfs_distances(t, 0, Direction::Both)),
        format!(
            "{:?}",
            k_hop_distances_masked(t, None, &[0, 3], 3, Direction::In)
        ),
        format!("{:?}", louvain(t, None, 1.0, Some(1), false)),
        format!("{:?}", louvain(t, None, 1.0, Some(1), true)),
        format!(
            "{:?}",
            label_propagation(t, None, 20, Some(1), false).labels
        ),
        format!("{:?}", label_propagation(t, None, 20, Some(1), true).labels),
        format!("{:?}", triangle_count(t, None)),
        format!("{:?}", clustering_coefficient(t, None)),
        format!("{:?}", closeness_directed(t, None, Direction::Out, true)),
        format!("{:?}", betweenness(t, None, Some(0.2), Some(7))),
        format!("{:?}", degree(t, None, Direction::Both)),
        format!(
            "{:?}",
            neighbor_aggregate(
                t,
                &(0..t.n_nodes()).map(|v| Some(v as f64)).collect::<Vec<_>>(),
                None,
                Direction::Both,
                AggKind::Sum
            )
        ),
        format!("{:?}", pagerank(t.symmetric(), None, params).scores),
    ]
}

/// Every kernel that reads edge rows (weights, a mask, the rows themselves).
fn rowed(t: &Topology) -> Vec<String> {
    let params = PageRankParams {
        damping: 0.85,
        max_iter: 50,
        tol: 1e-12,
    };
    let m = t.n_edges();
    let w: Vec<f64> = (0..m).map(|e| (e % 13) as f64 * 0.25 + 0.5).collect();
    let keep: Vec<bool> = (0..m).map(|e| e % 5 != 2).collect();
    let mask = EdgeMask::from_bools(&keep);
    let mk = Some(&mask);
    let (wsym, sw) = symmetric_view_weighted(t, &w, mk);
    let induced: Vec<u32> = (0..t.n_nodes() as u32).step_by(3).collect();
    let nodes: Vec<bool> = (0..t.n_nodes()).map(|v| v % 3 != 0).collect();
    vec![
        format!("{:?}", pagerank(t, mk, params).scores),
        format!("{:?}", pagerank_weighted(t, &w, None, params).scores),
        format!("{:?}", pagerank_weighted(t, &w, mk, params).scores),
        format!("{:?}", connected_components_weak(t, mk)),
        format!("{:?}", connected_components_strong(t, mk)),
        format!(
            "{:?}",
            k_hop_distances_masked(t, mk, &[0, 3], 3, Direction::Both)
        ),
        format!("{:?}", dijkstra_distances(t, &w, 0, Direction::Both)),
        format!("{:?}", louvain(t, mk, 1.0, Some(1), false)),
        format!("{:?}", louvain_weighted(t, &w, None, 1.0, Some(1), true)),
        format!("{:?}", label_propagation(t, mk, 20, Some(1), false).labels),
        format!("{:?}", triangle_count(t, mk)),
        format!("{:?}", closeness_weighted(t, &w, mk)),
        format!("{:?}", betweenness(t, mk, Some(0.2), Some(7))),
        format!("{:?}", betweenness_weighted(t, &w, mk, Some(0.2), Some(7))),
        format!("{:?}", degree(t, mk, Direction::Both)),
        format!(
            "{:?}",
            neighbor_aggregate(
                t,
                &(0..t.n_nodes()).map(|v| Some(v as f64)).collect::<Vec<_>>(),
                mk,
                Direction::In,
                AggKind::Max
            )
        ),
        format!(
            "{:?}",
            random_walk_masked(t, mk, &[0, 1, 2], 10, 2, Some(3)).node
        ),
        format!("{:?}", induced_edges(t, &induced)),
        format!("{:?}", EdgeMask::induced(t, &nodes, mk).words()),
        format!("{:?} {:?}", wsym.out().targets, sw),
    ]
}

/// The graphs: unsorted rows (the ids must be read back) and sorted ones
/// (the identity), over enough rows for the parallel builds, in both node
/// orders.
/// A named graph: its node count, rows and node order.
type Graph = (String, u32, (Vec<u32>, Vec<u32>), NodeOrder);

fn graphs() -> Vec<Graph> {
    let mut out = Vec::new();
    for (sorted, m) in [(false, 70_000), (true, 70_000), (false, 3_000)] {
        for order in [NodeOrder::AsGiven, NodeOrder::InDegree] {
            let n = 1_500;
            let name = format!("sorted={sorted} m={m} {order:?}");
            out.push((name, n, rows(n, m, 0x170 + m as u64, sorted), order));
        }
    }
    out
}

#[test]
fn late_ids_are_the_eager_ids() {
    for (name, n, rows, order) in graphs() {
        let eager = build(n, &rows, order, Ids::Eager);
        let eager_in = eager.incoming().edge_ids.detached();
        for &ids in LAZY {
            let lazy = build(n, &rows, order, ids);
            assert_eq!(lazy.out().targets, eager.out().targets, "{name} {ids:?}");
            assert_eq!(lazy.out().offsets, eager.out().offsets, "{name} {ids:?}");
            // The in-adjacency before the out-adjacency's ids are built ...
            assert_eq!(lazy.incoming().targets, eager.incoming().targets);
            assert!(!lazy.out().edge_ids.is_built(), "{name} {ids:?}");
            assert_eq!(lazy.incoming().edge_ids.detached(), eager_in, "{name}");
            assert!(!lazy.incoming().edge_ids.is_built(), "{name} {ids:?}");
            // ... and the ids themselves.
            assert_eq!(
                &lazy.out().edge_ids[..],
                &eager.out().edge_ids[..],
                "{name}"
            );
            assert_eq!(&lazy.incoming().edge_ids[..], &eager_in[..], "{name}");
            // An in-adjacency transposed after the out-ids are held.
            let late = build(n, &rows, order, ids);
            let _ = late.out().edge_ids.get();
            assert_eq!(&late.incoming().edge_ids[..], &eager_in[..], "{name}");
        }
    }
}

#[test]
fn every_kernel_agrees_and_plain_kernels_build_no_ids() {
    for (name, n, rows, order) in graphs() {
        let eager = build(n, &rows, order, Ids::Eager);
        let (want_plain, want_rowed) = (plain(&eager), rowed(&eager));
        for &ids in LAZY {
            let lazy = build(n, &rows, order, ids);
            let got = plain(&lazy);
            assert!(
                !lazy.out().edge_ids.is_built() && !lazy.incoming().edge_ids.is_built(),
                "{name} {ids:?}: a kernel that reads no edge row built the edge ids"
            );
            assert_eq!(got, want_plain, "{name} {ids:?}");
            assert_eq!(rowed(&lazy), want_rowed, "{name} {ids:?}");
        }
    }
}

#[test]
fn sorted_rows_have_identity_ids_without_a_source() {
    let rows = rows(1_000, 50_000, 3, true);
    let mut asked = false;
    let t = Topology::build_with_rows(
        1_000,
        rows.0.clone(),
        rows.1.clone(),
        NodeOrder::AsGiven,
        &mut |_| {
            asked = true;
            None
        },
    );
    assert!(!asked, "grouped rows need no source");
    assert!(t.out().edge_ids.is_identity() && !t.out().edge_ids.is_built());
    assert!(t
        .out()
        .edge_ids
        .iter()
        .enumerate()
        .all(|(k, &e)| k as u32 == e));
    // The default build of sorted rows is the same.
    let plain = Topology::build(1_000, rows.0, rows.1);
    assert!(plain.out().edge_ids.is_identity());
    assert_eq!(plain.out().edge_ids, t.out().edge_ids);
}

/// The rows' sources, counting how they are read: whole (to build the
/// out-adjacency's edge ids) or streamed a block at a time (to transpose).
#[derive(Default)]
struct Counted {
    rows: Vec<u32>,
    whole: AtomicUsize,
    streamed: AtomicUsize,
}

impl RowSource for Counted {
    fn len(&self) -> usize {
        self.rows.len()
    }

    fn read(&self, start: usize, out: &mut [u32]) {
        self.streamed.fetch_add(out.len(), Ordering::Relaxed);
        out.copy_from_slice(&self.rows[start..start + out.len()]);
    }

    fn sources(&self) -> Vec<u32> {
        self.whole.fetch_add(1, Ordering::Relaxed);
        self.rows.clone()
    }
}

impl Counted {
    /// (whole reads, rows streamed).
    fn reads(&self) -> (usize, usize) {
        (
            self.whole.load(Ordering::Relaxed),
            self.streamed.load(Ordering::Relaxed),
        )
    }

    /// The build is over, and what it read is not counted from here on: a
    /// build that relabels lets go of the rows it kept and streams them back
    /// once, for its scatter (URSA-231); one that does not reads nothing.
    fn built(&self, order: NodeOrder) {
        let once = match order {
            NodeOrder::InDegree => self.rows.len(),
            NodeOrder::AsGiven => 0,
        };
        assert_eq!(self.reads(), (0, once), "{order:?}");
        self.streamed.store(0, Ordering::Relaxed);
    }
}

fn counted(n: u32, (s, d): &(Vec<u32>, Vec<u32>), order: NodeOrder) -> (Topology, Arc<Counted>) {
    let source = Arc::new(Counted {
        rows: s.clone(),
        ..Counted::default()
    });
    let kept = Arc::clone(&source);
    let t = Topology::build_with_rows(n as usize, s.clone(), d.clone(), order, &mut |_| {
        Some(Arc::clone(&kept) as Arc<dyn RowSource>)
    });
    source.built(order);
    (t, source)
}

/// [`counted`], the rows' targets kept too (URSA-73): (topology, sources,
/// targets as the build kept them, after any relabel).
fn counted_with_targets(
    n: u32,
    (s, d): &(Vec<u32>, Vec<u32>),
    order: NodeOrder,
) -> (Topology, Arc<Counted>, Arc<Counted>) {
    let sources = Arc::new(Counted {
        rows: s.clone(),
        ..Counted::default()
    });
    let targets: Arc<std::sync::Mutex<Option<Arc<Counted>>>> = Arc::default();
    let (kept, kept_targets) = (Arc::clone(&sources), Arc::clone(&targets));
    let mut calls = 0;
    let t = Topology::build_keeping_rows(
        n as usize,
        s.clone(),
        d.clone(),
        order,
        &mut |rows| {
            calls += 1;
            if calls == 1 {
                return Some(Arc::clone(&kept) as Arc<dyn RowSource>);
            }
            let rows = Arc::new(Counted {
                rows: rows.to_vec(),
                ..Counted::default()
            });
            *kept_targets.lock().unwrap() = Some(Arc::clone(&rows));
            Some(rows as Arc<dyn RowSource>)
        },
        true,
    );
    assert_eq!(calls, 2, "the sources, then the targets");
    let targets = targets
        .lock()
        .unwrap()
        .take()
        .expect("the targets were kept");
    sources.built(order);
    targets.built(order);
    (t, sources, targets)
}

fn no_ids(t: &Topology) -> bool {
    !t.out().edge_ids.is_built() && t.incoming_if_built().is_none_or(|i| !i.edge_ids.is_built())
}

#[test]
fn plain_kernels_never_build_ids_or_read_the_rows_whole() {
    let params = PageRankParams {
        damping: 0.85,
        max_iter: 20,
        tol: 0.0,
    };
    for (name, n, rows, order) in graphs() {
        let m = rows.0.len();
        if rows.0.windows(2).all(|w| w[0] <= w[1]) {
            continue; // identity ids: no source at all
        }
        let eager = build(n, &rows, order, Ids::Eager);

        // Out-adjacency kernels, and the undirected view: the rows are not
        // read at all, and no in-adjacency is built. Unmasked PageRank is
        // one of them since URSA-69.
        let (t, source) = counted(n, &rows, order);
        assert_eq!(
            triangle_count(&t, None),
            triangle_count(&eager, None),
            "{name}"
        );
        assert_eq!(
            connected_components_weak(&t, None),
            connected_components_weak(&eager, None)
        );
        assert_eq!(
            k_hop_distances_masked(&t, None, &[0, 3], 3, Direction::Out),
            k_hop_distances_masked(&eager, None, &[0, 3], 3, Direction::Out)
        );
        assert_eq!(
            louvain(&t, None, 1.0, Some(1), true),
            louvain(&eager, None, 1.0, Some(1), true)
        );
        assert_eq!(
            format!("{:?}", pagerank(&t, None, params).scores),
            format!("{:?}", pagerank(&eager, None, params).scores),
            "{name}"
        );
        assert!(t.incoming_if_built().is_none(), "{name}");
        assert_eq!(source.reads(), (0, 0), "{name}");
        assert!(no_ids(&t), "{name}");

        // The first in-direction kernel transposes: it streams the rows
        // (three passes) once and builds no ids; later ones read nothing.
        // PageRank's pull is the kernel that transposed before URSA-69.
        for first in ["pagerank pull", "bfs in", "bfs both"] {
            let (t, source) = counted(n, &rows, order);
            let run = |t: &Topology, which: &str| match which {
                "pagerank" => format!("{:?}", pagerank(t, None, params).scores),
                "pagerank pull" => format!("{:?}", pagerank_pull(t, params).scores),
                "bfs in" => format!("{:?}", bfs_distances(t, 0, Direction::In)),
                _ => format!("{:?}", bfs_distances(t, 0, Direction::Both)),
            };
            assert_eq!(run(&t, first), run(&eager, first), "{name} {first}");
            assert_eq!(source.reads(), (0, 3 * m), "{name} {first}");
            for then in ["pagerank", "pagerank pull", "bfs in", "bfs both"] {
                assert_eq!(run(&t, then), run(&eager, then), "{name} {then}");
            }
            assert_eq!(triangle_count(&t, None), triangle_count(&eager, None));
            assert_eq!(source.reads(), (0, 3 * m), "{name} {first}");
            assert!(no_ids(&t), "{name} {first}");
            assert_eq!(t.incoming().targets, eager.incoming().targets, "{name}");
            // The in-ids, read now, are streamed too: the out-ids are still
            // not built.
            assert_eq!(&t.incoming().edge_ids[..], &eager.incoming().edge_ids[..]);
            assert_eq!(source.reads(), (0, 5 * m), "{name} {first}");
            assert!(!t.out().edge_ids.is_built(), "{name} {first}");
        }
    }
}

/// URSA-73: the in-adjacency's edge ids derived from the out-adjacency's
/// (how a stored in-adjacency, which leaves them out, has them) are the
/// transpose's, whether the out-ids are held, the identity or read back,
/// and on the compressed layout.
#[test]
fn edge_ids_of_the_transpose_are_the_in_adjacencys() {
    use ursa_core::topology::EdgeIds;
    for (name, n, rows, order) in graphs() {
        let eager = build(n, &rows, order, Ids::Eager);
        let want = eager.incoming().edge_ids.detached();
        for ids in [Ids::Eager, Ids::InMemory, Ids::InMemoryWithTargets] {
            let t = build(n, &rows, order, ids);
            let derived = EdgeIds::of_transpose(t.out(), t.n_nodes());
            assert!(!derived.is_built(), "{name} {ids:?}");
            assert_eq!(&derived[..], &want[..], "{name} {ids:?}");
            // Once the out-ids are held, too.
            let _ = t.out().edge_ids.get();
            let derived = EdgeIds::of_transpose(t.out(), t.n_nodes());
            assert_eq!(&derived[..], &want[..], "{name} {ids:?}, held");
        }
        let compressed = build(n, &rows, order, Ids::Eager).compressed(None);
        let derived = EdgeIds::of_transpose(compressed.out(), compressed.n_nodes());
        assert_eq!(derived, compressed.incoming().edge_ids, "{name} compressed");
    }
}

/// URSA-73: with the rows' targets kept, the first in-direction kernel
/// transposes by one counting sort over them (the targets read twice, the
/// sources once, no gather through the out-adjacency); its in-ids read the
/// targets twice more and the sources not at all. Every array, and every
/// result, is the one the sources alone give.
#[test]
fn kept_targets_transpose_by_counting_and_give_the_same_arrays() {
    for (name, n, rows, order) in graphs() {
        let m = rows.0.len();
        if rows.0.windows(2).all(|w| w[0] <= w[1]) {
            continue; // identity ids: no source at all
        }
        let (reference, _) = counted(n, &rows, order);
        let (t, sources, targets) = counted_with_targets(n, &rows, order);
        assert_eq!(t.out().targets, reference.out().targets, "{name}");
        assert_eq!(
            format!("{:?}", bfs_distances(&t, 0, Direction::In)),
            format!("{:?}", bfs_distances(&reference, 0, Direction::In)),
            "{name}"
        );
        assert_eq!(sources.reads(), (0, m), "{name}");
        assert_eq!(targets.reads(), (0, 2 * m), "{name}");
        assert_eq!(t.incoming().offsets, reference.incoming().offsets, "{name}");
        assert_eq!(t.incoming().targets, reference.incoming().targets, "{name}");
        assert!(no_ids(&t), "{name}");
        assert_eq!(
            &t.incoming().edge_ids[..],
            &reference.incoming().edge_ids[..],
            "{name}"
        );
        assert_eq!(sources.reads(), (0, m), "{name}");
        assert_eq!(targets.reads(), (0, 4 * m), "{name}");
        assert!(!t.out().edge_ids.is_built(), "{name}");
    }
}

/// URSA-73: the counting sort over kept targets gives the same in-adjacency
/// serially (a build on a pool's worker is serial) as in parallel (the eager
/// reference, and every other test, build on the global pool).
#[cfg(feature = "rayon")]
#[test]
fn kept_targets_transpose_the_same_on_any_thread_count() {
    for (name, n, rows, order) in graphs() {
        let want = build(n, &rows, order, Ids::Eager);
        let want_in = want.incoming();
        for threads in [1, 4] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap();
            let (offsets, targets, ids) = pool.install(|| {
                let t = build(n, &rows, order, Ids::InMemoryWithTargets);
                let inc = t.incoming();
                (
                    inc.offsets.clone(),
                    inc.targets.clone(),
                    inc.edge_ids.detached(),
                )
            });
            assert_eq!(offsets, want_in.offsets, "{name} {threads}");
            assert_eq!(targets, want_in.targets, "{name} {threads}");
            assert_eq!(&ids[..], &want_in.edge_ids[..], "{name} {threads}");
        }
    }
}

#[cfg(unix)]
#[test]
fn a_spill_that_cannot_be_written_is_an_error_and_the_ids_stay_in_memory() {
    let dir = std::env::temp_dir().join("ursa-no-such-dir-170");
    assert!(!dir.exists());
    let err = ursa_core::topology::SpilledRows::write_in(&dir, &[1, 2, 3]).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
    assert!(!dir.exists());
    // A build that cannot spill keeps its ids in memory: the eager build.
    let rows = rows(500, 80_000, 9, false);
    let t = Topology::build_with_rows(
        500,
        rows.0.clone(),
        rows.1.clone(),
        NodeOrder::InDegree,
        &mut |src| {
            ursa_core::topology::SpilledRows::write_in(&dir, src)
                .ok()
                .map(|r| Arc::new(r) as Arc<dyn RowSource>)
        },
    );
    assert!(t.out().edge_ids.is_built());
    let eager = build(500, &rows, NodeOrder::InDegree, Ids::Eager);
    assert_eq!(t.out().edge_ids, eager.out().edge_ids);
}

/// The ends of the rows read a range at a time are the rows built from,
/// whether they are read back or taken from the adjacency, in both layouts
/// (URSA-231).
#[test]
fn row_ends_read_in_ranges_are_the_rows() {
    let m = 150_000;
    for sorted in [false, true] {
        let given = rows(3_000, m, 23, sorted);
        for order in [NodeOrder::AsGiven, NodeOrder::InDegree] {
            for &ids in LAZY.iter().chain(&[Ids::Eager]) {
                for compressed in [false, true] {
                    let mut t = build(3_000, &given, order, ids);
                    if compressed {
                        t = t.compressed(Some(Arc::new(given.1.clone())));
                    }
                    let what = format!("{sorted} {order:?} {ids:?} {compressed}");
                    let reader = t.out().row_ends_reader();
                    assert_eq!(reader.len(), m, "{what}");
                    let whole = t.out().row_ends();
                    for (lo, hi) in [(0, 0), (0, 1), (7, 70_000), (70_000, m)] {
                        let (s, d) = reader.read(lo..hi);
                        assert!(*s == whole.0[lo..hi] && *d == whole.1[lo..hi], "{what}");
                        let same = |ends: &[u32], given: &[u32]| {
                            let mut ends = ends.iter().map(|&v| t.original_id(v));
                            given.iter().all(|&o| ends.next() == Some(o))
                        };
                        assert!(same(&s, &given.0[lo..hi]), "{what}");
                        assert!(same(&d, &given.1[lo..hi]), "{what}");
                    }
                }
            }
        }
    }
}
