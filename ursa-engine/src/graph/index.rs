//! Graph indexes, and the session's cache of them.
//!
//! A graph node builds its index (the CSR topology and the id map) from the
//! rows of its edge plan when it executes. The cache keeps built indexes for
//! the session, keyed by what the edges are:
//!
//! - **the edge plan's fingerprint**: the optimized logical plan under the
//!   node, rendered with its schema, plus, for each file table it scans, the
//!   table's paths and the options that change what is read (format, CSV
//!   parsing options, partition columns, declared order: two CSV tables over
//!   one file with different delimiters render alike but read differently).
//!   Writer options, statistics and partitioning settings are left out, and
//!   so is DataFusion's `Debug` text of the options, so an unrelated default
//!   or a DataFusion upgrade does not change it (#327). A file named in
//!   `FROM` is a table named by its path as written; in the plan its name is
//!   replaced by its place among the scans, as its paths say what it reads;
//! - **the identity of every file the plan reads**: its location, size,
//!   modification time and e-tag, from the object store's metadata when the
//!   node executes (a `HEAD` per file, not DataFusion's listing cache, which
//!   can be stale);
//! - for a graph with a vertex table, whose keys are its nodes (#311), **the
//!   keys' plan's fingerprint and the identity of the files it reads** too,
//!   so a change to the vertex table builds afresh.
//!
//! A local file's location is its path (`/a/b.csv`). In a session with a
//! database, the key is **portable**: every path inside the database's
//! directory, in the fingerprint and the file identities, is written relative
//! to it (behind a marker, [`DATABASE_DIR`]), as the catalog stores such paths
//! (#253), so a database directory moved together with its data still finds
//! its stored indexes. Paths outside it stay absolute.
//!
//! Rewriting a file changes its identity, so the next query builds afresh.
//! An edge plan that reads anything other than files, literal rows or nothing
//! (an in-memory table, which `INSERT` can change, or a volatile function such
//! as `random()`) has no stable identity and is never cached.
//!
//! Concurrent requests for one key wait on one build, so several algorithms
//! over one graph in one query share one index even when DataFusion runs
//! their nodes at the same time.
//!
//! In a session with a `.ursa` database, a miss here looks in the database's
//! stored indexes under the same full key before building
//! ([`IndexCache::get_or_build_stored`]), and an index built in a writable
//! session is stored there (`crate::database::index_store`). Loads from disk
//! are counted apart from builds ([`index_loads`], [`index_builds`]).
//! Evaluated weights are kept on the index in memory, and stored with it in
//! the database (`crate::database::index_store`), so a weighted query over a
//! stored index in a later process reads no edge rows.

use std::collections::{HashMap, HashSet};
use std::fmt::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use datafusion::arrow::array::ArrayRef;
use datafusion::arrow::buffer::BooleanBuffer;
use datafusion::catalog::default_table_source::source_as_provider;
use datafusion::catalog::TableProvider;
use datafusion::common::tree_node::{TreeNode, TreeNodeRecursion};
use datafusion::datasource::file_format::arrow::ArrowFormat;
use datafusion::datasource::file_format::csv::CsvFormat;
use datafusion::datasource::file_format::json::JsonFormat;
use datafusion::datasource::file_format::parquet::ParquetFormat;
use datafusion::datasource::file_format::FileFormat as DataFusionFileFormat;
use datafusion::datasource::listing::ListingTable;
use datafusion::datasource::physical_plan::FileScanConfig;
use datafusion::datasource::source::DataSourceExec;
use datafusion::error::{DataFusionError, Result};
use datafusion::execution::TaskContext;
use datafusion::logical_expr::LogicalPlan;
use datafusion::physical_plan::ExecutionPlan;
use datafusion::prelude::{SessionConfig, SessionContext};
use futures::future::BoxFuture;
use object_store::ObjectStoreExt;
use ursa_core::{EdgeMask, IdMap, Topology};

use super::partition_split::{PartitionRowsExec, SplitEdges};
use super::result_cache::{IndexResults, ResultCache};
use super::subgraph::{bare, with_aliases_of};
use crate::database::mapped::Unverified;
use crate::database::{database_of_config, IndexKey, IndexStore};
use crate::notices::{self, NoticeLevel, Notifier};

/// A built graph: its topology, and the map from dense node indexes back to
/// the edges' ids.
///
/// A graph with a vertex table has the vertex table's keys as its nodes, in
/// the table's order, and only the edges whose endpoints are both keys (see
/// `ursa_core::EdgeInterner`): its edge ids number the edges kept, and
/// [`Self::edge_row`] maps them back to rows of the edge table. An edge with
/// a NULL endpoint is dropped the same way, with or without a vertex table
/// (#336).
#[derive(Debug)]
pub struct GraphIndex {
    pub topology: Arc<Topology>,
    pub ids: Arc<IdMap>,
    /// Edge rows dropped because an endpoint is NULL or not a node.
    n_dropped: u64,
    /// Which edge rows were kept, one bit per row of the edge plan, when any
    /// was dropped.
    kept: Option<BooleanBuffer>,
    /// Per edge id, its row in the edge plan, when any row was dropped.
    rows: OnceLock<Vec<u64>>,
    /// Weights evaluated over the edge rows this index was built from.
    weights: WeightCache,
    /// Weights stored with the index on disk, read on first use.
    stored: Option<StoredWeights>,
    /// The checksums of a memory-mapped stored index not checked yet
    /// (`crate::database::mapped`).
    unverified: Option<Arc<Unverified>>,
    /// Whether no edge was found stored both ways ([`Self::looks_one_way`]),
    /// once asked.
    one_way: OnceLock<bool>,
    /// The filtered subgraphs answered from this index (`super::subgraph`).
    pub(super) views: super::subgraph::Views,
    /// The edges that conditions in path searches keep, per condition, the
    /// one used last at the end.
    kept_edges: Mutex<Vec<(String, Arc<KeptEdges>)>>,
    /// The results of algorithms over this index that the session keeps
    /// (`super::result_cache`), dropped with it; empty for an index the
    /// session does not keep.
    results: OnceLock<IndexResults>,
    /// The index as a graph of two sides, for an edge table between two
    /// vertex tables (`super::sides`), once a call asked. The keys and which
    /// table each is of are in the index's own key, so it is the same for
    /// every call.
    pub(super) two_sided: OnceLock<Arc<super::sides::TwoSided>>,
}

/// How many conditions' edges an index holds: a bit per edge each, and for a
/// condition whose walks were counted a graph of the edges kept.
const KEPT_EDGES_CAPACITY: usize = 4;

/// The edges of an index that the condition of a path search keeps.
#[derive(Debug)]
pub(super) struct KeptEdges {
    pub(super) mask: EdgeMask,
    /// What each edge costs, by edge, when the search is for the cheapest
    /// path: above 0, or the largest number for a cost that is no such number.
    pub(super) costs: Option<Arc<Vec<f64>>>,
    topology: OnceLock<Topology>,
}

impl KeptEdges {
    pub(super) fn new(mask: EdgeMask) -> Self {
        Self {
            mask,
            costs: None,
            topology: OnceLock::new(),
        }
    }

    pub(super) fn with_costs(mut self, costs: Arc<Vec<f64>>) -> Self {
        self.costs = Some(costs);
        self
    }

    /// The graph `of`, which the edges are of, with those kept alone: every
    /// node keeps its number, and the edges are numbered anew. Built when it
    /// is first asked for.
    pub(super) fn topology(&self, of: &Topology) -> &Topology {
        self.topology.get_or_init(|| {
            let mut rows: Vec<(u32, u32, u32)> = Vec::with_capacity(self.mask.n_kept());
            for u in 0..of.n_nodes() as u32 {
                of.out().for_each_neighbor_row(u, |v, e| {
                    if self.mask.keep(e) {
                        rows.push((e, u, v));
                    }
                });
            }
            rows.sort_unstable();
            let src = rows.iter().map(|r| r.1).collect();
            let dst = rows.iter().map(|r| r.2).collect();
            Topology::build(of.n_nodes(), src, dst)
        })
    }
}

/// How many edges [`GraphIndex::looks_one_way`] looks at, at most.
pub const ONE_WAY_SAMPLE: usize = 1 << 20;

/// Reads the weight columns stored under a key, one `f64` per edge row each
/// (blocking: it reads a file). `None` if they cannot be read.
pub type WeightReader = Box<dyn Fn(&str) -> Option<Vec<Vec<f64>>> + Send + Sync>;

/// The weights stored with an index on disk: their keys, and how to read them.
struct StoredWeights {
    keys: Vec<String>,
    read: WeightReader,
}

impl fmt::Debug for StoredWeights {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "StoredWeights({} sets)", self.keys.len())
    }
}

impl GraphIndex {
    pub fn new(topology: Arc<Topology>, ids: Arc<IdMap>) -> Self {
        Self {
            topology,
            ids,
            n_dropped: 0,
            kept: None,
            rows: OnceLock::new(),
            weights: WeightCache::default(),
            stored: None,
            unverified: None,
            one_way: OnceLock::new(),
            views: Default::default(),
            kept_edges: Mutex::default(),
            results: OnceLock::new(),
            two_sided: OnceLock::new(),
        }
    }

    /// Where the results of algorithms over this index are kept, if the
    /// session keeps the index.
    pub(super) fn results(&self) -> Option<&IndexResults> {
        self.results.get()
    }

    /// Whether `weights` is a column held with this index, its own or a
    /// filtered subgraph's: one that a later call can read again.
    pub(super) fn holds_weights(&self, weights: &Arc<Vec<f64>>) -> bool {
        self.weights.holds(weights) || self.views.holds_weights(weights)
    }

    /// The edges the condition `key` keeps, if they are held.
    pub(super) fn kept_edges(&self, key: &str) -> Option<Arc<KeptEdges>> {
        let mut held = self.kept_edges.lock().unwrap_or_else(|e| e.into_inner());
        let i = held.iter().position(|(k, _)| k == key)?;
        let entry = held.remove(i);
        let kept = Arc::clone(&entry.1);
        held.push(entry);
        Some(kept)
    }

    /// Hold the edges the condition `key` keeps.
    pub(super) fn keep_edges(&self, key: String, kept: Arc<KeptEdges>) {
        let mut held = self.kept_edges.lock().unwrap_or_else(|e| e.into_inner());
        held.retain(|(k, _)| *k != key);
        if held.len() >= KEPT_EDGES_CAPACITY {
            held.remove(0);
        }
        held.push((key, kept));
    }

    /// Whether the graph looks like an undirected edge list stored once per
    /// tie: it has an edge between two nodes, and no edge `u -> v` (`u != v`)
    /// also has a row `v -> u`. Such a graph
    /// gives the directed answer, not the undirected one, to a call that
    /// follows out-edges by default (URSA-149).
    ///
    /// The first [`ONE_WAY_SAMPLE`] edges, in node order, are looked at: all of
    /// a graph of that size or less, and on a larger one enough to find a tie
    /// stored both ways if ties usually are. Asked once per index.
    pub fn looks_one_way(&self) -> bool {
        *self.one_way.get_or_init(|| {
            let topology = &self.topology;
            let out = topology.out();
            let mut seen: HashSet<(u32, u32)> = HashSet::new();
            'nodes: for u in 0..topology.n_nodes() as u32 {
                let mut full = false;
                out.for_each_neighbor(u, |v| {
                    if seen.len() < ONE_WAY_SAMPLE {
                        seen.insert((u, v));
                    } else {
                        full = true;
                    }
                });
                if full {
                    break 'nodes;
                }
            }
            // A graph of self-loops only, or of none, has no direction to
            // get wrong.
            seen.iter().any(|&(u, v)| u != v)
                && !seen.iter().any(|&(u, v)| u != v && seen.contains(&(v, u)))
        })
    }

    /// The id of every node, in original (first-seen) order: the `id` column
    /// of a per-node result.
    ///
    /// An index that was not relabelled gives its id map's own column,
    /// shared. A relabelled one (#172) holds that column in its own node
    /// order, so each result that reads `id` gathers it into the original
    /// order, on every core (URSA-76). It is not kept between results: a
    /// second copy of every id, held as long as the index is (about 1.5 GB at
    /// 40M 32-byte ids), costs more than gathering it again.
    ///
    /// `LargeUtf8` for more than 2 GiB of string ids (URSA-45), which a
    /// result gives in several batches instead (`super::id_batches`).
    pub fn ids_in_original_order(&self) -> Result<ArrayRef> {
        match self.topology.nodes_in_original_order() {
            None => Ok(self.ids.user_id_array()),
            Some(order) => super::gather::column(&self.ids.user_id_array(), order),
        }
    }

    /// This index, read from a memory-mapped file whose checksums
    /// `unverified` has not checked yet.
    pub fn with_unverified(mut self, unverified: Option<Arc<Unverified>>) -> Self {
        self.unverified = unverified;
        self
    }

    /// Check the checksums of the stored index this was mapped from that
    /// were deferred (its edge arrays, and its in-adjacency once read), before
    /// something reads it whole: a whole-graph algorithm. Nothing to do for an
    /// index built in this process or read whole. `Err` says what is damaged.
    /// Blocking: it reads the arrays.
    pub fn verify_stored(&self) -> std::result::Result<(), String> {
        self.unverified.as_ref().map_or(Ok(()), |u| u.verify())
    }

    /// Whether a checksum of the stored index this was mapped from has been
    /// found not to match: it is not used again.
    pub fn is_damaged(&self) -> bool {
        self.unverified.as_ref().is_some_and(|u| u.is_damaged())
    }

    /// This index, built from edge rows of which `kept` says which were kept
    /// (`None`: all of them), `n_dropped` having been dropped.
    pub fn with_dropped(mut self, n_dropped: u64, kept: Option<BooleanBuffer>) -> Self {
        self.n_dropped = n_dropped;
        self.kept = kept.filter(|_| n_dropped > 0);
        self
    }

    /// Edge rows dropped because an endpoint is not a node of the graph's
    /// vertex table.
    pub fn n_dropped(&self) -> u64 {
        self.n_dropped
    }

    /// Which rows of the edge plan were kept, one bit per row, if any was
    /// dropped.
    pub fn kept_rows(&self) -> Option<&BooleanBuffer> {
        self.kept.as_ref()
    }

    /// The row of the edge plan edge `edge` was read from: the edge id itself
    /// when no row was dropped.
    pub fn edge_row(&self, edge: u32) -> u64 {
        match &self.kept {
            None => u64::from(edge),
            Some(kept) => self
                .rows
                .get_or_init(|| kept.set_indices().map(|i| i as u64).collect())[edge as usize],
        }
    }

    /// This index, with the weight sets stored on disk under `keys`, which
    /// `read` reads when one is first asked for.
    pub fn with_stored_weights(mut self, keys: Vec<String>, read: WeightReader) -> Self {
        if !keys.is_empty() {
            self.stored = Some(StoredWeights { keys, read });
        }
        self
    }

    /// The weight columns stored under `key` in memory, if they are.
    pub fn weights(&self, key: &str) -> Option<Weights> {
        self.weights.get(key)
    }

    /// Whether weights are stored under `key` on disk.
    pub fn has_stored_weights(&self, key: &str) -> bool {
        self.stored
            .as_ref()
            .is_some_and(|s| s.keys.iter().any(|k| k == key))
    }

    /// The weight columns stored under `key`, in memory or else on disk, if
    /// they are and have `n_columns` columns of one value per edge row. Read
    /// from disk, they are kept in memory too. Blocking: it may read a file.
    pub fn stored_weights(&self, key: &str, n_columns: usize) -> Option<Weights> {
        if let Some(weights) = self.weights(key) {
            return Some(weights);
        }
        if !self.has_stored_weights(key) {
            return None;
        }
        let columns = (self.stored.as_ref()?.read)(key)?;
        let n_edges = self.topology.n_edges();
        if columns.len() != n_columns || columns.iter().any(|c| c.len() != n_edges) {
            return None;
        }
        let weights: Weights = Arc::new(columns.into_iter().map(Arc::new).collect());
        self.store_weights(key.to_string(), Arc::clone(&weights));
        Some(weights)
    }

    /// Every set of weight columns held in memory, with its key.
    pub fn weight_sets(&self) -> Vec<(String, Weights)> {
        self.weights.all()
    }

    /// Store weight columns under `key`. They must be one per edge row of this
    /// index, in its edge-row order.
    pub fn store_weights(&self, key: String, weights: Weights) {
        self.weights.put(key, weights)
    }
}

/// Weight columns, one `f64` per edge row each, in the order of a node's
/// weight expressions.
pub type Weights = Arc<Vec<Arc<Vec<f64>>>>;

/// How many sets of weight columns an index keeps. Each column is one `f64`
/// per edge (80 MB at 10M edges), so the bound is small: enough for a few
/// weightings alternating over one graph.
const WEIGHT_CAPACITY: usize = 4;

/// Evaluated weights, held on the index so they live exactly as long as the
/// edge rows they were evaluated over. Keyed by the weighted edge plan's
/// fingerprint and file identities (see `exec`), most recently used last.
#[derive(Default)]
pub(super) struct WeightCache {
    entries: Mutex<Vec<(String, Weights)>>,
}

impl fmt::Debug for WeightCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        write!(f, "WeightCache({} entries)", entries.len())
    }
}

impl WeightCache {
    pub(super) fn get(&self, key: &str) -> Option<Weights> {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let i = entries.iter().position(|(k, _)| k == key)?;
        let entry = entries.remove(i);
        let weights = Arc::clone(&entry.1);
        entries.push(entry);
        Some(weights)
    }

    /// Whether `column` is a column of one of the sets held.
    pub(super) fn holds(&self, column: &Arc<Vec<f64>>) -> bool {
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let mut columns = entries.iter().flat_map(|(_, weights)| weights.iter());
        columns.any(|held| Arc::ptr_eq(held, column))
    }

    fn all(&self) -> Vec<(String, Weights)> {
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries
            .iter()
            .map(|(k, w)| (k.clone(), Arc::clone(w)))
            .collect()
    }

    pub(super) fn put(&self, key: String, weights: Weights) {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|(k, _)| *k != key);
        if entries.len() >= WEIGHT_CAPACITY {
            entries.remove(0);
        }
        entries.push((key, weights));
    }
}

/// The identity of one source file, as its store reports it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct FileIdentity {
    pub store: String,
    pub location: String,
    pub size: u64,
    /// Modification time, in nanoseconds since the epoch.
    pub modified: i64,
    pub e_tag: Option<String>,
}

/// The fingerprint of an edge plan, or `None` if what it reads has no stable
/// identity (see the module docs).
pub fn fingerprint(plan: &LogicalPlan) -> Option<String> {
    let mut rendered = plan.display_indent_schema().to_string();
    let mut cacheable = true;
    let mut locations: Vec<String> = Vec::new();
    let mut scans: Vec<(String, String)> = Vec::new();
    let _ = plan.apply_with_subqueries(|node| {
        // A shared CTE hides what it reads (`crate::shared_cte`).
        if node.expressions().iter().any(|e| e.is_volatile()) || crate::shared_cte::is_shared(node)
        {
            cacheable = false;
            return Ok(TreeNodeRecursion::Stop);
        }
        if let LogicalPlan::TableScan(scan) = node {
            let listing = source_as_provider(&scan.source).ok().and_then(|p| {
                p.downcast_ref::<ListingTable>()
                    .map(listing_key)
                    .or_else(|| p.downcast_ref::<crate::hive::HiveFileTable>().map(hive_key))
                    .or_else(|| {
                        // One value's edges, read once for a `partition =>`.
                        p.downcast_ref::<SplitEdges>()?
                            .key(scan.projection.as_deref())
                    })
            });
            match listing {
                Some(listing) => {
                    let name = scan.table_name.to_string();
                    scans.push((name.clone(), listing));
                    if crate::paths::looks_like_location(&name) && !locations.contains(&name) {
                        locations.push(name);
                    }
                }
                None => {
                    cacheable = false;
                    return Ok(TreeNodeRecursion::Stop);
                }
            }
        }
        Ok(TreeNodeRecursion::Continue)
    });
    if !cacheable {
        return None;
    }
    // A file named in `FROM` is a table named by its path as written:
    // relative to the current directory in the statement that defined it,
    // absolute when a database replays it. What it reads is its paths, listed
    // after the plan, so in the plan its name is replaced by its place among
    // the scans (longest name first, as a name may be part of another).
    let placeholder = |name: &str| {
        locations
            .iter()
            .position(|l| l == name)
            .map(|i| format!("\u{0}file {i}\u{0}"))
    };
    let mut by_length: Vec<&String> = locations.iter().collect();
    by_length.sort_by_key(|name| std::cmp::Reverse(name.len()));
    for name in by_length {
        if let Some(placeholder) = placeholder(name) {
            rendered = rendered.replace(name.as_str(), &placeholder);
        }
    }
    for (name, listing) in &scans {
        let name = placeholder(name).unwrap_or_else(|| name.clone());
        let _ = write!(rendered, "\n{name}: {listing}");
    }
    Some(rendered)
}

/// What a file table reads, for the fingerprint: its paths, and only the
/// options that change which rows and values are read (the format and its
/// parsing options, partition columns, declared order). Writer options,
/// statistics and partitioning settings, and DataFusion's `Debug` text of
/// them, are left out, so an unrelated default or a DataFusion upgrade does
/// not change the key (#327).
fn listing_key(table: &ListingTable) -> String {
    let paths: Vec<String> = table.table_paths().iter().map(|p| p.to_string()).collect();
    let options = table.options();
    let partitions: Vec<String> = options
        .table_partition_cols
        .iter()
        .map(|(name, data_type)| format!("{name} {data_type}"))
        .collect();
    let order: Vec<String> = options
        .file_sort_order
        .iter()
        .map(|exprs| {
            exprs
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        })
        .collect();
    // A CSV file's columns are what the reader says they are (`read_csv(…,
    // columns => …)`): the same file with two names swapped has other edges.
    let columns = if options.format.is::<CsvFormat>() {
        let columns: Vec<String> = table
            .schema()
            .fields()
            .iter()
            .map(|f| format!("{} {}", f.name(), f.data_type()))
            .collect();
        format!("; columns {columns:?}")
    } else {
        String::new()
    };
    format!(
        "paths {paths:?}; extension {:?}; {}; partitions {partitions:?}; order {order:?}{columns}",
        options.file_extension,
        format_key(options.format.as_ref())
    )
}

/// What a list of files with partition columns from their paths reads (see
/// [`crate::hive`]): the partition columns, and each set of values with its
/// files.
fn hive_key(table: &crate::hive::HiveFileTable) -> String {
    let groups: Vec<String> = table
        .groups()
        .iter()
        .map(|(values, listing)| format!("{values:?} {}", listing_key(listing)))
        .collect();
    format!(
        "hive partitions {:?}; {}",
        table.partition_names(),
        groups.join("; ")
    )
}

/// A file format and the options of it that change what is read.
fn format_key(format: &dyn DataFusionFileFormat) -> String {
    // The footer check (#332) changes nothing that is read.
    if let Some(valid) = format.downcast_ref::<ursa_io::parquet_footer::ValidParquet>() {
        return format_key(valid.inner().as_ref());
    }
    if let Some(csv) = format.downcast_ref::<CsvFormat>() {
        let o = csv.options();
        return format!(
            "csv (header {:?}, delimiter {}, quote {}, terminator {:?}, escape {:?}, \
             double_quote {:?}, comment {:?}, null_regex {:?}, null_value {:?}, \
             truncated_rows {:?}, compression {:?}, formats {:?})",
            o.has_header,
            o.delimiter,
            o.quote,
            o.terminator,
            o.escape,
            o.double_quote,
            o.comment,
            o.null_regex,
            o.null_value,
            o.truncated_rows,
            o.compression,
            [
                &o.date_format,
                &o.datetime_format,
                &o.timestamp_format,
                &o.timestamp_tz_format,
                &o.time_format
            ],
        );
    }
    if let Some(json) = format.downcast_ref::<JsonFormat>() {
        let o = json.options();
        return format!(
            "json (newline_delimited {}, compression {:?})",
            o.newline_delimited, o.compression
        );
    }
    if let Some(parquet) = format.downcast_ref::<ParquetFormat>() {
        let o = &parquet.options().global;
        return format!(
            "parquet (binary_as_string {}, schema_force_view_types {}, coerce_int96 {:?} {:?})",
            o.binary_as_string, o.schema_force_view_types, o.coerce_int96, o.coerce_int96_tz
        );
    }
    if format.downcast_ref::<ArrowFormat>().is_some() {
        return "arrow".to_string();
    }
    // A format Ursa does not know: all of it, to be safe.
    format!("{} {format:?}", format.get_ext())
}

/// What a path inside the database's directory becomes in a stored key: the
/// directory is replaced by this marker, so a database moved together with
/// its data keeps its keys (#327). The NUL characters keep it from meeting
/// anything a path or a literal in a plan would hold.
pub(crate) const DATABASE_DIR: &str = "\u{0}database\u{0}";

/// The forms the absolute directory `dir` takes in a plan's text and in
/// object store locations, longest first: `file:///a/b/`, `/a/b/`. Its
/// canonical form too, if it differs (a symlinked temporary directory).
/// Empty for the root directory, whose every path would match.
fn dir_forms(dir: &Path) -> Vec<String> {
    let mut forms = Vec::new();
    let canonical = std::fs::canonicalize(dir).ok();
    for dir in std::iter::once(dir).chain(canonical.as_deref()) {
        let text = dir.to_string_lossy().replace('\\', "/");
        let text = text.trim_end_matches('/');
        if text.is_empty() {
            continue;
        }
        let url = match text.strip_prefix('/') {
            Some(rest) => format!("file:///{rest}/"),
            None => format!("file:///{text}/"),
        };
        for form in [url, format!("{text}/")] {
            if !forms.contains(&form) {
                forms.push(form);
            }
        }
    }
    forms.sort_by_key(|f| std::cmp::Reverse(f.len()));
    forms
}

/// `text` (a fingerprint or a location) with every path inside `dir` made
/// relative to it, behind [`DATABASE_DIR`].
pub(crate) fn portable(text: &str, dir: &Path) -> String {
    let mut text = text.to_string();
    for form in dir_forms(dir) {
        text = text.replace(&form, &format!("{DATABASE_DIR}/"));
    }
    text
}

/// [`portable`] against the directory of the database of the session
/// `config` belongs to; `text` as it is without one.
pub(crate) fn portable_in(text: &str, config: &SessionConfig) -> String {
    match database_of_config(config) {
        Some(db) => portable(text, db.dir()),
        None => text.to_string(),
    }
}

/// A local file's path from its object store location, as the user wrote
/// it: `/a/b.csv`, not `a/b.csv` (#327, N14).
fn local_path(location: &str) -> String {
    if cfg!(windows) || location.starts_with('/') {
        location.to_string()
    } else {
        format!("/{location}")
    }
}

/// The identity of every file `plan` reads, sorted, looked up in the object
/// store now.
pub async fn file_identities(
    plan: &Arc<dyn ExecutionPlan>,
    context: &TaskContext,
) -> Result<Vec<FileIdentity>> {
    let mut files = Vec::new();
    // Of files looked up already.
    let mut known: Vec<FileIdentity> = Vec::new();
    let _ = plan.apply(|node| {
        if let Some(rows) = node.downcast_ref::<PartitionRowsExec>() {
            known.extend_from_slice(rows.files());
        }
        if let Some(config) = node
            .downcast_ref::<DataSourceExec>()
            .and_then(|exec| exec.data_source().downcast_ref::<FileScanConfig>())
        {
            for group in &config.file_groups {
                for file in group.files() {
                    files.push((
                        config.object_store_url.clone(),
                        file.object_meta.location.clone(),
                    ));
                }
            }
        }
        Ok(TreeNodeRecursion::Continue)
    });
    files.sort();
    files.dedup();
    let database = database_of_config(context.session_config());
    // Every file's metadata at once: over object storage each is a round
    // trip (URSA-156).
    let mut heads = Vec::with_capacity(files.len());
    for (url, location) in &files {
        heads.push(head_of(context, url, location));
    }
    let mut metas = Vec::with_capacity(files.len());
    for (head, (url, location)) in futures::future::try_join_all(heads)
        .await?
        .into_iter()
        .zip(files)
    {
        metas.push((url, location, head));
    }
    let mut identities = Vec::with_capacity(metas.len());
    for (url, location, meta) in metas {
        let store = url.to_string();
        // A local file by its path, inside a database's directory relative
        // to it, so the key survives moving the two together.
        let location = if store == LOCAL_STORE {
            let path = local_path(location.as_ref());
            match &database {
                Some(db) => portable(&path, db.dir()),
                None => path,
            }
        } else {
            location.to_string()
        };
        identities.push(FileIdentity {
            store,
            location,
            size: meta.size,
            modified: meta.last_modified.timestamp_nanos_opt().unwrap_or(i64::MAX),
            e_tag: meta.e_tag,
        });
    }
    identities.extend(known);
    identities.sort();
    identities.dedup();
    Ok(identities)
}

/// The metadata of `location` in `url`'s store.
async fn head_of(
    context: &TaskContext,
    url: &datafusion::execution::object_store::ObjectStoreUrl,
    location: &object_store::path::Path,
) -> Result<object_store::ObjectMeta> {
    let store = context.runtime_env().object_store(url)?;
    Ok(store.head(location).await?)
}

/// The object store URL of the local file system.
const LOCAL_STORE: &str = "file:///";

/// How many fingerprints the cache keeps. A newer identity of a fingerprint
/// replaces the older one, so this bounds the number of distinct edge plans.
const CAPACITY: usize = 16;

/// The session's graph indexes (a session config extension).
#[derive(Debug, Default)]
pub struct IndexCache {
    slots: Mutex<HashMap<String, Slot>>,
    /// Bumped on every use, to find the least recently used slot.
    clock: AtomicU64,
    builds: AtomicU64,
    loads: AtomicU64,
    /// The stores this cache's indexes were stored in or loaded from. When
    /// the cache drops, it flushes them first, so what its indexes built
    /// since (the in-adjacency, weights) is appended whichever of the cache
    /// and the database a session drops first.
    stores: Mutex<Vec<Weak<IndexStore>>>,
    /// The results of algorithms over the indexes kept here.
    results: Arc<ResultCache>,
}

impl Drop for IndexCache {
    /// Append what the cached indexes built to the stores they came from,
    /// while the cache still holds them. The database flushes again when it
    /// drops; by then the work is done, or the cache is still alive.
    fn drop(&mut self) {
        let stores = std::mem::take(self.stores.get_mut().unwrap_or_else(|e| e.into_inner()));
        for store in stores.iter().filter_map(Weak::upgrade) {
            store.flush();
        }
    }
}

#[derive(Debug)]
struct Slot {
    files: Vec<FileIdentity>,
    cell: Arc<tokio::sync::OnceCell<Arc<GraphIndex>>>,
    used: u64,
}

impl IndexCache {
    /// Note `store` as one to flush when the cache drops.
    fn remember_store(&self, store: &Arc<IndexStore>) {
        let mut stores = self.stores.lock().unwrap_or_else(|e| e.into_inner());
        stores.retain(|s| s.strong_count() > 0);
        if !stores
            .iter()
            .any(|s| std::ptr::eq(s.as_ptr(), Arc::as_ptr(store)))
        {
            stores.push(Arc::downgrade(store));
        }
    }

    /// How many indexes this cache has built.
    pub fn builds(&self) -> u64 {
        self.builds.load(Ordering::Relaxed)
    }

    /// How many indexes this cache has loaded from the database's stored
    /// indexes instead of building them.
    pub fn loads(&self) -> u64 {
        self.loads.load(Ordering::Relaxed)
    }

    /// Count a build made outside the cache (an index that cannot be shared).
    pub fn record_build(&self) {
        self.builds.fetch_add(1, Ordering::Relaxed);
    }

    /// Uncount a load whose index turned out damaged (a checksum checked
    /// after it loaded, see `crate::database::mapped`): it is built instead.
    pub fn record_damaged_load(&self) {
        let _ = self
            .loads
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1));
    }

    /// The index for `key`, if it is built and cached; nothing is built.
    pub fn get(&self, key: &(String, Vec<FileIdentity>)) -> Option<Arc<GraphIndex>> {
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        let slot = slots.get_mut(&key.0).filter(|s| s.files == key.1)?;
        let index = slot.cell.get().filter(|i| !i.is_damaged()).cloned()?;
        slot.used = self.clock.fetch_add(1, Ordering::Relaxed);
        Some(index)
    }

    /// Where the index for `key` is kept, if it is: in this cache, or stored
    /// in the database of the session `config` belongs to. Nothing is built
    /// or loaded (for `EXPLAIN`, #351).
    pub fn holds(
        &self,
        config: &SessionConfig,
        key: &(String, Vec<FileIdentity>),
    ) -> Option<IndexHeld> {
        let cached = {
            let slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
            slots
                .get(&key.0)
                .filter(|s| s.files == key.1)
                .is_some_and(|s| s.cell.get().is_some_and(|i| !i.is_damaged()))
        };
        if cached {
            return Some(IndexHeld::Cached);
        }
        let db = database_of_config(config)?;
        let stored = IndexKey::new(portable(&key.0, db.dir()), key.1.clone());
        db.index_store()
            .contains(&stored)
            .then_some(IndexHeld::Stored)
    }

    /// Whether an index of the edge plan `fingerprint` is kept, here or in
    /// the session's database, whatever aliases the plan has
    /// ([`super::subgraph::bare`]) and whatever else is in its key (its files,
    /// its vertex keys, its layout): a check worth making before planning
    /// what [`Self::held`] needs.
    pub(super) fn holds_like(&self, config: &SessionConfig, fingerprint: &str) -> bool {
        let like = bare(fingerprint);
        let cached = {
            let slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
            slots
                .iter()
                .any(|(k, s)| s.cell.get().is_some() && bare(k).starts_with(&like))
        };
        cached
            || database_of_config(config).is_some_and(|db| {
                let like = bare(&portable(fingerprint, db.dir()));
                db.index_store()
                    .entries()
                    .iter()
                    .any(|e| bare(&e.key.fingerprint).starts_with(&like))
            })
    }

    /// The index for `key`, whatever aliases its edge plan has, if it is built
    /// and cached here; the session's database is not looked in.
    pub(super) fn held_here(&self, key: &(String, Vec<FileIdentity>)) -> Option<Arc<GraphIndex>> {
        let like = bare(&key.0);
        let fingerprint = {
            let slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
            slots
                .iter()
                .find(|(k, s)| {
                    s.files == key.1
                        && s.cell.get().is_some_and(|i| !i.is_damaged())
                        && bare(k) == like
                })
                .map(|(k, _)| k.clone())?
        };
        self.get(&(fingerprint, key.1.clone()))
    }

    /// The index for `key`, whatever aliases its edge plan has, if it is kept
    /// here or in the session's database, from which it is loaded; nothing
    /// is built.
    pub(super) async fn held(
        &self,
        config: &SessionConfig,
        key: &(String, Vec<FileIdentity>),
        info: &BuildInfo,
    ) -> Option<Arc<GraphIndex>> {
        if let Some(index) = self.held_here(key) {
            return Some(index);
        }
        let db = database_of_config(config)?;
        let like = bare(&portable(&key.0, db.dir()));
        let stored = db
            .index_store()
            .entries()
            .into_iter()
            .find(|e| e.key.files == key.1 && bare(&e.key.fingerprint) == like)?;
        // Cached under the key its own graph's queries look for.
        let key = (
            with_aliases_of(&stored.key.fingerprint, &key.0),
            key.1.clone(),
        );
        let missing = async {
            // Listed, but its file does not read back.
            self.builds.fetch_sub(1, Ordering::Relaxed);
            Err(DataFusionError::Execution(
                "a stored index is missing".to_string(),
            ))
        };
        self.get_or_build_for(config, Some(key), info, Box::pin(missing))
            .await
            .ok()
    }

    /// The index for `key` (a fingerprint and file identities), built by
    /// `build` if it is not cached. With no fingerprint, always built. The
    /// database's stored indexes are not consulted: see
    /// [`Self::get_or_build_stored`].
    pub async fn get_or_build(
        &self,
        key: Option<(String, Vec<FileIdentity>)>,
        build: BoxFuture<'_, Result<GraphIndex>>,
    ) -> Result<Arc<GraphIndex>> {
        self.get_or_build_in(None, &Notifier::silent(), &BuildInfo::default(), key, build)
            .await
    }

    /// As [`Self::get_or_build`], and on a miss, the index stored under the
    /// same full key in the database of the session `config` belongs to, if
    /// it has one. An index built in a writable database is stored there, in
    /// the background, within the session's `ursa.index_storage_limit`.
    pub async fn get_or_build_stored(
        &self,
        config: &SessionConfig,
        key: Option<(String, Vec<FileIdentity>)>,
        build: BoxFuture<'_, Result<GraphIndex>>,
    ) -> Result<Arc<GraphIndex>> {
        self.get_or_build_for(config, key, &BuildInfo::default(), build)
            .await
    }

    /// As [`Self::get_or_build_stored`], with notices about the build
    /// (`crate::notices`) naming the graph in `info`.
    pub async fn get_or_build_for(
        &self,
        config: &SessionConfig,
        key: Option<(String, Vec<FileIdentity>)>,
        info: &BuildInfo,
        build: BoxFuture<'_, Result<GraphIndex>>,
    ) -> Result<Arc<GraphIndex>> {
        let stored = database_of_config(config).map(|db| {
            // The session's limit: what it SET, or the database's default.
            db.use_index_storage_limit(config);
            (db.index_store(), db.dir().to_path_buf())
        });
        let notifier = Notifier::of(config);
        self.get_or_build_in(stored, &notifier, info, key, build)
            .await
    }

    async fn get_or_build_in(
        &self,
        stored: Option<(Arc<IndexStore>, PathBuf)>,
        notifier: &Notifier,
        info: &BuildInfo,
        key: Option<(String, Vec<FileIdentity>)>,
        build: BoxFuture<'_, Result<GraphIndex>>,
    ) -> Result<Arc<GraphIndex>> {
        let Some((fingerprint, files)) = key else {
            self.builds.fetch_add(1, Ordering::Relaxed);
            return build_noticed(notifier, info, build, Kept::Never).await;
        };
        // The stored key is portable: paths inside the database's directory
        // relative to it (the file identities already are).
        let stored = stored.map(|(store, dir)| {
            self.remember_store(&store);
            (
                store,
                IndexKey::new(portable(&fingerprint, &dir), files.clone()),
            )
        });
        let cell = {
            let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
            let used = self.clock.fetch_add(1, Ordering::Relaxed);
            match slots.get_mut(&fingerprint) {
                // A stored index found damaged is built again.
                Some(slot)
                    if slot.files == files && !slot.cell.get().is_some_and(|i| i.is_damaged()) =>
                {
                    slot.used = used;
                    Arc::clone(&slot.cell)
                }
                _ => {
                    if !slots.contains_key(&fingerprint) && slots.len() >= CAPACITY {
                        if let Some(oldest) = slots
                            .iter()
                            .min_by_key(|(_, s)| s.used)
                            .map(|(k, _)| k.clone())
                        {
                            slots.remove(&oldest);
                        }
                    }
                    let cell = Arc::new(tokio::sync::OnceCell::new());
                    slots.insert(
                        fingerprint,
                        Slot {
                            files,
                            cell: Arc::clone(&cell),
                            used,
                        },
                    );
                    cell
                }
            }
        };
        // A failed build leaves the cell empty, so the next query tries again.
        let (builds, loads) = (&self.builds, &self.loads);
        let results = &self.results;
        cell.get_or_try_init(|| async move {
            if let Some((store, key)) = &stored {
                let (store, key) = (Arc::clone(store), key.clone());
                let started = clock(notifier, NoticeLevel::All);
                let reader = notifier.clone();
                // Reading a file and checking it is blocking work.
                let loaded = crate::run_blocking(move || {
                    let loaded = IndexStore::load(&store, &key, &reader);
                    loaded.map(|(index, size, times)| (index, size, times, store))
                })
                .await
                .ok()
                .flatten();
                if let Some((index, size, times, store)) = loaded {
                    loads.fetch_add(1, Ordering::Relaxed);
                    notifier.say(NoticeLevel::All, || {
                        format!(
                            "loaded the index for {} ({} edges) from {} ({}){}{}",
                            info.graph(),
                            notices::count(index.topology.n_edges() as u64),
                            store.database(),
                            notices::size(size),
                            took(started),
                            // Where the load spent its time (URSA-100).
                            times.map_or(String::new(), |t| format!(": {t}"))
                        )
                    });
                    let _ = index.results.set(IndexResults::new(results));
                    return Ok(index);
                }
            }
            builds.fetch_add(1, Ordering::Relaxed);
            let kept = match &stored {
                Some((store, key)) => Kept::Stored(Arc::clone(store), key.clone()),
                None => Kept::InMemory,
            };
            let index = build_noticed(notifier, info, build, kept).await?;
            let _ = index.results.set(IndexResults::new(results));
            Ok(index)
        })
        .await
        .cloned()
    }
}

/// Where a session keeps an index ([`IndexCache::holds`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexHeld {
    /// Built or loaded in this session.
    Cached,
    /// Stored in the session's database.
    Stored,
}

impl fmt::Display for IndexHeld {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            IndexHeld::Cached => "cached",
            IndexHeld::Stored => "stored",
        })
    }
}

/// What a build is for, as notices describe it.
#[derive(Debug, Clone, Default)]
pub struct BuildInfo {
    /// The graph, as the query names it.
    pub graph: Option<String>,
    /// How much the build reads, if the plan's statistics say.
    pub size: Option<BuildSize>,
}

/// How much a build reads, as its first notice says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildSize {
    /// About this many edge rows, or exactly this many if the flag is set.
    Edges(u64, bool),
    /// About this many rows, read from scans whose filter the statistics
    /// cannot settle: how many edges they give is not known.
    Reads(u64),
}

impl BuildInfo {
    fn graph(&self) -> &str {
        self.graph.as_deref().unwrap_or("a graph")
    }

    /// The notice that announces the build: `building the index for g
    /// (95.7M edges)…`, or `reading about 2.4B rows to build the index for
    /// g…` when only the rows read are known.
    fn announcement(&self) -> String {
        let graph = self.graph();
        match self.size {
            Some(BuildSize::Edges(n, true)) if n > 0 => {
                format!(
                    "building the index for {graph} ({} edges)…",
                    notices::count(n)
                )
            }
            Some(BuildSize::Edges(n, false)) if n > 0 => format!(
                "building the index for {graph} (about {} edges)…",
                notices::count(n)
            ),
            Some(BuildSize::Reads(n)) if n > 0 => format!(
                "reading about {} rows to build the index for {graph}…",
                notices::count(n)
            ),
            _ => format!("building the index for {graph}…"),
        }
    }
}

/// Where a built index is kept, for its notice.
enum Kept {
    /// In the session's cache, and the database's stored indexes under this
    /// key.
    Stored(Arc<IndexStore>, IndexKey),
    /// In the session's cache only: the session has no database.
    InMemory,
    /// Nowhere: what its edges read has no stable identity.
    Never,
}

/// Now, if notices at `level` are said (the browser has no clock to read
/// otherwise).
fn clock(notifier: &Notifier, level: NoticeLevel) -> Option<Instant> {
    (notifier.level() >= level).then(Instant::now)
}

/// ` in 30.7 s`, since `started`, if it was read.
fn took(started: Option<Instant>) -> String {
    started
        .map(|s| format!(" in {}", notices::duration(s.elapsed())))
        .unwrap_or_default()
}

/// Run `build`, announcing it once it has run for a second (at once at
/// `ursa.notices = all`), then keep the index as `kept` says (storing it in
/// the database), and say what became of it: always at `all`, and at `on` if
/// the build was announced or the index could not be stored (see
/// `crate::notices`).
async fn build_noticed(
    notifier: &Notifier,
    info: &BuildInfo,
    build: BoxFuture<'_, Result<GraphIndex>>,
    kept: Kept,
) -> Result<Arc<GraphIndex>> {
    let started = clock(notifier, NoticeLevel::On);
    let delay = match notifier.level() {
        NoticeLevel::All => Duration::ZERO,
        _ => notices::BUILD_NOTICE_AFTER,
    };
    let announcement = notifier.announce_after(delay, info.announcement());
    let built = build.await;
    let announced = announcement.finish();
    let index = Arc::new(built?);
    let (outcome, loses_work) = match kept {
        Kept::Stored(store, key) => {
            let saved = store.save(key, Arc::clone(&index), info.graph(), notifier);
            (
                format!("; {}", saved.describe(store.database())),
                saved.loses_work(),
            )
        }
        Kept::InMemory => (
            "; kept for this session only (open a .ursa database to store it)".to_string(),
            false,
        ),
        Kept::Never => (
            "; not kept: what its edges read can change (an in-memory table, or a volatile \
             function such as random())"
                .to_string(),
            false,
        ),
    };
    let level = if announced || loses_work {
        NoticeLevel::On
    } else {
        NoticeLevel::All
    };
    let text = || {
        format!(
            "built the {}index for {} ({} edges){}{outcome}",
            match index.topology.is_compressed() {
                true => "compressed ",
                false => "",
            },
            info.graph(),
            notices::count(index.topology.n_edges() as u64),
            took(started)
        )
    };
    match announced {
        true => notifier.say_now(level, text),
        false => notifier.say(level, text),
    }
    Ok(index)
}

/// Install an empty index cache on `config`.
pub(crate) fn with_index_cache(config: SessionConfig) -> SessionConfig {
    config.with_extension(Arc::new(IndexCache::default()))
}

/// How many graph indexes `ctx` has built: for tests of the cache.
pub fn index_builds(ctx: &SessionContext) -> u64 {
    ctx.state()
        .config()
        .get_extension::<IndexCache>()
        .map(|c| c.builds())
        .unwrap_or(0)
}

/// How many graph indexes `ctx` has loaded from its database's stored
/// indexes instead of building them: for tests of stored indexes.
pub fn index_loads(ctx: &SessionContext) -> u64 {
    ctx.state()
        .config()
        .get_extension::<IndexCache>()
        .map(|c| c.loads())
        .unwrap_or(0)
}

/// What a session's results of algorithms (`super::result_cache`) have done
/// so far, and hold.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ResultCacheStats {
    /// The calls answered from a result held.
    pub hits: u64,
    /// The calls computed for want of one, of the functions whose results
    /// are held.
    pub misses: u64,
    /// The bytes held, over every graph.
    pub bytes: u64,
}

/// The results of algorithms `ctx` holds: for tests of the cache.
pub fn result_cache_stats(ctx: &SessionContext) -> ResultCacheStats {
    ctx.state()
        .config()
        .get_extension::<IndexCache>()
        .map(|c| c.results.stats())
        .unwrap_or_default()
}

/// Have the results `ctx` keeps obey `ursa.result_cache` and
/// `ursa.result_cache_limit` now, after a `SET` of either, and not only at the
/// next algorithm.
pub fn obey_result_cache_settings(ctx: &SessionContext) {
    let state = ctx.state();
    if let Some(cache) = state.config().get_extension::<IndexCache>() {
        cache
            .results
            .obey(crate::options::result_cache_limit(state.config()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_inside_the_database_directory_are_portable() {
        let dir = Path::new("/home/me/proj");
        let text =
            "TableScan: /home/me/proj/edges.csv\npaths [\"file:///home/me/proj/edges.csv\"] \
                    /home/me/project2/x.csv /home/me/proj";
        assert_eq!(
            portable(text, dir),
            format!(
                "TableScan: {DATABASE_DIR}/edges.csv\npaths [\"{DATABASE_DIR}/edges.csv\"] \
                 /home/me/project2/x.csv /home/me/proj"
            )
        );
        // The root directory: nothing is replaced.
        assert_eq!(portable("/a/b.csv", Path::new("/")), "/a/b.csv");
        // Moved, the same file has the same portable form.
        assert_eq!(
            portable("/home/me/proj/edges.csv", dir),
            portable("/mnt/elsewhere/edges.csv", Path::new("/mnt/elsewhere/"))
        );
    }

    #[test]
    fn local_locations_keep_their_leading_slash() {
        #[cfg(not(windows))]
        assert_eq!(local_path("home/me/a.csv"), "/home/me/a.csv");
        assert_eq!(local_path("/home/me/a.csv"), "/home/me/a.csv");
    }
}
