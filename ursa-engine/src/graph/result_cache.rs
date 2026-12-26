//! The numeric results of recent algorithm calls, kept for the session
//! (URSA-99).
//!
//! `pagerank(g)` run twice, or joined in two queries, used to run twice. The
//! columns the kernels compute are now kept, and the same call over the same
//! graph is answered from them. What is kept is the kernel's own output, one
//! number per node in the index's node order: never the ids, which are read
//! from the index for each result as before. So a result is the same, bit for
//! bit and row for row, with the cache on or off.
//!
//! ## What a result is kept under
//!
//! The graph index it was computed on; the [`Call`], which is the function
//! with every parameter set (floats by their bits, a seed included); the
//! weight column, if it read one; and the mask of a filtered subgraph
//! answered from this index ([`super::subgraph`]). Weights and masks are told
//! apart by where they are in memory. An entry holds a [`Weak`] of each, so
//! the address cannot be used again while the entry is there, and an entry
//! whose weights or mask are gone, which nothing can ask for again, is
//! dropped.
//!
//! ## How long
//!
//! As long as the index: a changed file, or another definition of the graph,
//! is another index ([`super::index`]), and an index takes its results with
//! it when it is dropped ([`IndexResults`]). Only an index the session keeps
//! has results kept; one built for a single query (an in-memory table) has
//! none.
//!
//! The session's results together take at most `ursa.result_cache_limit`
//! bytes; past it the least recently used go first, and a result larger than
//! that is not kept. `ursa.result_cache = false` keeps none.
//!
//! ## Which functions
//!
//! See [`keeps`]. A call that reads node values, or leaves out nodes or edges
//! (`exclude`), is computed every time: its inputs are the rows of a query,
//! which has no identity.
//!
//! ## At the same time
//!
//! The same call asked for by two parts of one query, or by two queries, is
//! computed once: the second waits for the first.

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};

use datafusion::arrow::array::{Array, ArrayRef};
use ursa_core::catalog::{Call, Caveat, DispatchError};

use super::index::ResultCacheStats;
use super::subgraph::View;

/// The most results kept, whatever they take: a statistic's is one number,
/// so bytes alone would not bound the search for the least recently used.
const MAX_RESULTS: usize = 1024;

/// What an entry takes beside its columns, about.
const ENTRY_BYTES: u64 = 256;

/// Whether the result of `call` is kept.
///
/// Kept: the results of one row per node (or fewer), and the statistics of
/// one row. All are deterministic: a call without a seed uses a fixed one,
/// and no result depends on the number of threads.
///
/// Not kept:
///
/// - `degree` and `strength`, one pass over the edges, and `density`: as
///   quick to compute as to look after, and a column of them would push out
///   one that took a minute.
/// - `describe`, which says how much is kept.
/// - One row per edge, or close to it (`edge_betweenness`, `edge_support`,
///   `truss_number`, `local_bridges`, `biconnected_components`), and
///   `fastrp`'s vector per node: many times the size of a number per node.
/// - `neighbors_agg`, which reads node values.
///
/// Listed one by one, so that a new function is a decision made here.
pub(super) fn keeps(call: &Call) -> bool {
    match call {
        Call::PageRank { .. }
        | Call::ConnectedComponents { .. }
        | Call::TriangleCount
        | Call::ClusteringCoefficient { .. }
        | Call::ArticulationPoints
        | Call::Bridges
        | Call::CoreNumber
        | Call::TrophicLevel { .. }
        | Call::ReachingCentrality { .. }
        | Call::TrophicIncoherence { .. }
        | Call::FlowHierarchy
        | Call::GlobalReachingCentrality { .. }
        | Call::Constraint
        | Call::EffectiveSize
        | Call::LocalEfficiency
        | Call::Coloring { .. }
        | Call::IndependentSet { .. }
        | Call::Closeness { .. }
        | Call::Harmonic { .. }
        | Call::Betweenness { .. }
        | Call::SpanningTree { .. }
        | Call::LabelPropagation { .. }
        | Call::Louvain { .. }
        | Call::Leiden { .. }
        | Call::LayoutFa2 { .. }
        | Call::LayoutFr { .. }
        | Call::AvgPathLength { .. }
        | Call::Diameter { .. }
        | Call::Eigenvector { .. }
        | Call::Katz { .. }
        | Call::Fiedler { .. }
        | Call::AlgebraicConnectivity { .. }
        | Call::Robustness { .. }
        | Call::Transitivity
        | Call::Assortativity { .. }
        | Call::Hits { .. }
        | Call::AvgNeighborDegree { .. }
        | Call::Efficiency { .. }
        | Call::Eccentricity { .. }
        | Call::Reciprocity
        | Call::NodeReciprocity
        | Call::DirectedTriangles => true,
        Call::Degree { .. }
        | Call::Strength { .. }
        | Call::Density { .. }
        | Call::Describe { .. }
        | Call::EdgeBetweenness { .. }
        | Call::EdgeSupport
        | Call::TrussNumber
        | Call::LocalBridges
        | Call::BiconnectedComponents
        | Call::FastRp { .. }
        | Call::NeighborAgg { .. } => false,
    }
}

/// What the kernels gave for one call: every column of it, and what the call
/// had to say about them, said again with each answer.
#[derive(Debug, Clone)]
pub(super) struct Computed {
    pub columns: Arc<[ArrayRef]>,
    pub caveats: Vec<Caveat>,
}

impl Computed {
    fn bytes(&self) -> u64 {
        let columns = self.columns.iter().map(|c| c.get_array_memory_size());
        columns.sum::<usize>() as u64 + ENTRY_BYTES
    }
}

/// What a call reads beside the index, both alive while it is asked for.
#[derive(Clone, Copy)]
pub(super) struct Reads<'a> {
    pub weights: Option<&'a Arc<Vec<f64>>>,
    pub view: Option<&'a Arc<View>>,
}

/// The index, the call, and the addresses of the weights and of the view.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Key {
    index: u64,
    call: Call,
    weights: Option<usize>,
    view: Option<usize>,
}

type Outcome = Result<Arc<Computed>, DispatchError>;

struct Entry {
    computed: Arc<Computed>,
    bytes: u64,
    /// When it was last asked for, by [`State::clock`].
    used: u64,
    /// These keep the key's addresses from being used again.
    weights: Option<Weak<Vec<f64>>>,
    view: Option<Weak<View>>,
}

impl Entry {
    /// Whether it can be asked for again.
    fn is_live(&self) -> bool {
        self.weights.as_ref().is_none_or(|w| w.strong_count() > 0)
            && self.view.as_ref().is_none_or(|v| v.strong_count() > 0)
    }
}

#[derive(Default)]
struct State {
    entries: HashMap<Key, Entry>,
    /// The sum of the entries' bytes.
    bytes: u64,
    clock: u64,
    /// The calls being computed now. Each caller holds what its key's
    /// addresses point to.
    running: HashMap<Key, Arc<OnceLock<Outcome>>>,
}

impl State {
    fn retain(&mut self, keep: impl Fn(&Key, &Entry) -> bool) {
        self.entries.retain(|k, e| keep(k, e));
        self.bytes = self.entries.values().map(|e| e.bytes).sum();
    }

    /// Drop what can no longer be asked for, then the least recently used
    /// until at most `limit` bytes in `most` entries are left.
    fn shrink(&mut self, limit: u64, most: usize) {
        self.retain(|_, e| e.is_live());
        while self.bytes > limit || self.entries.len() > most {
            let oldest = self.entries.iter().min_by_key(|(_, e)| e.used);
            let Some(key) = oldest.map(|(k, _)| k.clone()) else {
                return;
            };
            if let Some(gone) = self.entries.remove(&key) {
                self.bytes -= gone.bytes;
            }
        }
    }
}

/// The results kept for a session, over all its graph indexes.
#[derive(Default)]
pub(super) struct ResultCache {
    state: Mutex<State>,
    indexes: AtomicU64,
    hits: AtomicU64,
    misses: AtomicU64,
}

impl fmt::Debug for ResultCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.state();
        write!(
            f,
            "ResultCache({} results, {} bytes)",
            state.entries.len(),
            state.bytes
        )
    }
}

impl ResultCache {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Keep at most `limit` bytes from now on (`None`: nothing).
    pub(super) fn obey(&self, limit: Option<u64>) {
        match limit {
            Some(limit) => self.state().shrink(limit, MAX_RESULTS),
            None => self.state().retain(|_, _| false),
        }
    }

    pub(super) fn stats(&self) -> ResultCacheStats {
        let mut state = self.state();
        state.retain(|_, e| e.is_live());
        ResultCacheStats {
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
            bytes: state.bytes,
        }
    }
}

/// An index's place in the session's results: what is kept for the index goes
/// when this does, with the index.
#[derive(Debug)]
pub(super) struct IndexResults {
    cache: Arc<ResultCache>,
    index: u64,
}

impl Drop for IndexResults {
    fn drop(&mut self) {
        let index = self.index;
        self.cache.state().retain(|k, _| k.index != index);
    }
}

impl IndexResults {
    pub(super) fn new(cache: &Arc<ResultCache>) -> Self {
        Self {
            index: cache.indexes.fetch_add(1, Ordering::Relaxed),
            cache: Arc::clone(cache),
        }
    }

    /// The session's, which this is a part of.
    pub(super) fn session(&self) -> &ResultCache {
        &self.cache
    }

    /// The bytes held for this index; for one of its views, if given.
    pub(super) fn bytes(&self, view: Option<&Arc<View>>) -> u64 {
        let view = view.map(address);
        let mut state = self.cache.state();
        state.retain(|_, e| e.is_live());
        let of_this = |k: &Key| k.index == self.index && (view.is_none() || k.view == view);
        let entries = state.entries.iter().filter(|(k, _)| of_this(k));
        entries.map(|(_, e)| e.bytes).sum()
    }

    /// The result of `call`: the one kept, or what `compute` gives, which is
    /// then kept if it fits in `limit` bytes, making room for it. The flag
    /// says whether it was here already. Blocking: the same call being
    /// computed elsewhere is waited for.
    pub(super) fn get_or_compute(
        &self,
        call: &Call,
        reads: Reads<'_>,
        limit: u64,
        compute: impl FnOnce() -> Result<Computed, DispatchError>,
    ) -> Result<(Arc<Computed>, bool), DispatchError> {
        let cache = &*self.cache;
        let key = Key {
            index: self.index,
            call: *call,
            weights: reads.weights.map(address),
            view: reads.view.map(address),
        };
        let cell = {
            let mut state = cache.state();
            state.clock += 1;
            let now = state.clock;
            if let Some(entry) = state.entries.get_mut(&key) {
                entry.used = now;
                let computed = Arc::clone(&entry.computed);
                cache.hits.fetch_add(1, Ordering::Relaxed);
                return Ok((computed, true));
            }
            Arc::clone(state.running.entry(key.clone()).or_default())
        };
        // Not under the lock. If `compute` panics the cell stays empty, and
        // the next to ask computes.
        let mut hit = true;
        let outcome = cell.get_or_init(|| {
            hit = false;
            cache.misses.fetch_add(1, Ordering::Relaxed);
            compute().map(Arc::new)
        });
        if hit {
            cache.hits.fetch_add(1, Ordering::Relaxed);
            return outcome.clone().map(|computed| (computed, true));
        }
        let mut state = cache.state();
        state.running.remove(&key);
        let computed = outcome.clone()?;
        let bytes = computed.bytes();
        if bytes <= limit {
            state.shrink(limit - bytes, MAX_RESULTS - 1);
            state.clock += 1;
            let entry = Entry {
                computed: Arc::clone(&computed),
                bytes,
                used: state.clock,
                weights: reads.weights.map(Arc::downgrade),
                view: reads.view.map(Arc::downgrade),
            };
            state.bytes += bytes;
            state.entries.insert(key, entry);
        }
        Ok((computed, false))
    }
}

fn address<T>(of: &Arc<T>) -> usize {
    Arc::as_ptr(of) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use datafusion::arrow::array::Float64Array;
    use std::sync::atomic::AtomicUsize;

    const NONE: Reads<'static> = Reads {
        weights: None,
        view: None,
    };

    fn katz(alpha: f64) -> Call {
        Call::Katz {
            alpha,
            max_iter: 10,
            tol: 1e-6,
            direction: ursa_core::topology::Direction::Out,
        }
    }

    fn column(rows: usize) -> Result<Computed, DispatchError> {
        let column: ArrayRef = Arc::new(Float64Array::from(vec![1.0; rows]));
        Ok(Computed {
            columns: Arc::from([column]),
            caveats: Vec::new(),
        })
    }

    /// Whether `call` was held; it is afterwards, if it fits.
    fn ask(results: &IndexResults, call: &Call, reads: Reads<'_>, limit: u64) -> bool {
        results
            .get_or_compute(call, reads, limit, || column(1000))
            .unwrap()
            .1
    }

    #[test]
    fn the_least_recently_used_result_makes_room() {
        let cache = Arc::new(ResultCache::default());
        let results = IndexResults::new(&cache);
        let one = column(1000).unwrap().bytes();
        let limit = 2 * one;
        let [a, b, c] = [katz(0.1), katz(0.2), katz(0.3)];
        assert!(!ask(&results, &a, NONE, limit));
        assert!(!ask(&results, &b, NONE, limit));
        assert!(ask(&results, &a, NONE, limit));
        // `b` was used longest ago.
        assert!(!ask(&results, &c, NONE, limit));
        assert_eq!(cache.stats().bytes, limit);
        assert!(ask(&results, &a, NONE, limit));
        assert!(ask(&results, &c, NONE, limit));
        assert!(!ask(&results, &b, NONE, limit));
        // One that is too large on its own pushes nothing out.
        assert!(!ask(&results, &katz(0.4), NONE, one - 1));
        assert_eq!(cache.stats().bytes, limit);
        // A lower limit is obeyed at once, and none at all.
        cache.obey(Some(one));
        assert_eq!(cache.stats().bytes, one);
        assert!(ask(&results, &b, NONE, limit));
        cache.obey(None);
        assert_eq!(cache.stats().bytes, 0);
    }

    #[test]
    fn an_index_takes_its_results_with_it() {
        let cache = Arc::new(ResultCache::default());
        let (one, two) = (IndexResults::new(&cache), IndexResults::new(&cache));
        assert!(!ask(&one, &katz(0.1), NONE, u64::MAX));
        assert!(!ask(&two, &katz(0.1), NONE, u64::MAX), "another index");
        let bytes = two.bytes(None);
        assert_eq!(cache.stats().bytes, 2 * bytes);
        drop(one);
        assert_eq!(cache.stats().bytes, bytes);
        assert!(ask(&two, &katz(0.1), NONE, u64::MAX));
    }

    #[test]
    fn results_go_with_the_weights_they_read() {
        let cache = Arc::new(ResultCache::default());
        let results = IndexResults::new(&cache);
        let weights = [Arc::new(vec![1.0]), Arc::new(vec![1.0])];
        let reads = |i: usize| Reads {
            weights: Some(&weights[i]),
            view: None,
        };
        let call = katz(0.1);
        assert!(!ask(&results, &call, NONE, u64::MAX));
        assert!(!ask(&results, &call, reads(0), u64::MAX));
        assert!(!ask(&results, &call, reads(1), u64::MAX));
        assert!(ask(&results, &call, reads(0), u64::MAX));
        let three = cache.stats().bytes;
        drop(weights);
        assert_eq!(cache.stats().bytes, three / 3);
    }

    #[test]
    fn the_same_call_at_once_is_computed_once() {
        let cache = Arc::new(ResultCache::default());
        let results = IndexResults::new(&cache);
        let runs = AtomicUsize::new(0);
        let start = std::sync::Barrier::new(4);
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    start.wait();
                    let compute = || {
                        runs.fetch_add(1, Ordering::Relaxed);
                        std::thread::sleep(std::time::Duration::from_millis(200));
                        column(10)
                    };
                    let (got, _) = results
                        .get_or_compute(&katz(0.1), NONE, u64::MAX, compute)
                        .unwrap();
                    assert_eq!(got.columns[0].len(), 10);
                });
            }
        });
        assert_eq!(runs.load(Ordering::Relaxed), 1);
        let stats = cache.stats();
        assert_eq!((stats.hits, stats.misses), (3, 1));
        assert!(cache.state().running.is_empty());
    }

    #[test]
    fn a_panic_leaves_the_call_to_be_computed_again() {
        let cache = Arc::new(ResultCache::default());
        let results = IndexResults::new(&cache);
        let run = std::panic::AssertUnwindSafe(|| {
            let _ = results.get_or_compute(&katz(0.1), NONE, u64::MAX, || panic!("a kernel"));
        });
        assert!(std::panic::catch_unwind(run).is_err());
        assert!(!ask(&results, &katz(0.1), NONE, u64::MAX));
        assert!(ask(&results, &katz(0.1), NONE, u64::MAX));
    }
}
