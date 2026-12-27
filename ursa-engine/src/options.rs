//! Ursa's session settings, set with `SET ursa.<name> = …` and shown with
//! `SHOW ursa.<name>`: a DataFusion config extension with the prefix `ursa`.
//!
//! Settings last for the session, as in DuckDB and Postgres (#353): `SET` and
//! `RESET` change only the current session, in any database, and nothing is
//! written to the catalog. To keep a setting, put the `SET` in `~/.ursarc` or
//! an `-init` file. (Ursa 0.8 and 0.9 stored `ursa.index_storage_limit` in a
//! writable database's catalog; such an entry is no longer applied, see
//! `ursa-sql`'s `database` module.)
//!
//! `ursa.index_storage_limit` is `auto` unless `SET`: a database then keeps
//! at most [`default_index_storage_limit`], a share of the free space on its
//! disk.

use std::fmt;

use datafusion::common::extensions_options;
use datafusion::config::{ConfigExtension, ConfigField, Visit};
use datafusion::error::{DataFusionError, Result};
use datafusion::prelude::SessionConfig;

/// The least the default `ursa.index_storage_limit` is: 4 GiB, whatever the
/// free space (the default of Ursa 0.8 and 0.9).
pub const MIN_DEFAULT_INDEX_STORAGE_LIMIT: u64 = 4 << 30;
/// The most the default `ursa.index_storage_limit` is: 64 GiB.
pub const MAX_DEFAULT_INDEX_STORAGE_LIMIT: u64 = 64 << 30;
/// The default `ursa.index_storage_limit` is a multiple of this, 4 GiB, so it
/// does not move between opens as the free space changes a little (#381).
pub const DEFAULT_INDEX_STORAGE_STEP: u64 = 4 << 30;
/// The share of the space available to indexes that the default
/// `ursa.index_storage_limit` takes, in percent.
pub const DEFAULT_INDEX_STORAGE_SHARE: u64 = 25;

/// The default `ursa.index_storage_limit` of a database whose indexes could
/// use `available` bytes (the free space on its disk plus what its stored
/// indexes already take; `None` if the free space cannot be read): 25% of
/// it, rounded down to a multiple of 4 GiB, at least 4 GiB and at most 64 GiB
/// (#353, #381).
///
/// Relative, so a large disk keeps the indexes of several large graphs (an
/// index of 95.7M edges takes about 1.3 GiB, and 2.3 GiB once an algorithm
/// adds its reverse adjacency) instead of evicting one to store another; and
/// a share, so indexes, which are a cache, never take most of a disk: three
/// quarters of it stays free for everything else. Capped, so a vast disk does
/// not keep an unbounded cache; and at least the 4 GiB earlier versions kept,
/// so no database keeps less than it did. The stored indexes count as
/// available, so storing them does not shrink the limit at the next open.
pub fn default_index_storage_limit(available: Option<u64>) -> u64 {
    let Some(available) = available else {
        return MIN_DEFAULT_INDEX_STORAGE_LIMIT;
    };
    let share = (available as u128 * DEFAULT_INDEX_STORAGE_SHARE as u128 / 100) as u64;
    (share / DEFAULT_INDEX_STORAGE_STEP * DEFAULT_INDEX_STORAGE_STEP).clamp(
        MIN_DEFAULT_INDEX_STORAGE_LIMIT,
        MAX_DEFAULT_INDEX_STORAGE_LIMIT,
    )
}

/// `ursa.index_storage_limit`: `auto` (the default, see
/// [`default_index_storage_limit`]) or a size `SET` for the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IndexStorageLimit {
    /// The database's default, relative to the free space on its disk.
    #[default]
    Auto,
    /// A size `SET` for the session.
    Bytes(ByteSize),
}

impl IndexStorageLimit {
    /// `auto` (or `default`), in any case, or a size ([`ByteSize::parse`]).
    pub fn parse(text: &str) -> Result<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "auto" | "default" => Ok(Self::Auto),
            _ => ByteSize::parse(text).map(Self::Bytes),
        }
    }

    /// The size `SET`, if one was.
    pub fn bytes(&self) -> Option<u64> {
        match self {
            Self::Auto => None,
            Self::Bytes(b) => Some(b.0),
        }
    }
}

impl fmt::Display for IndexStorageLimit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Auto => f.write_str("auto"),
            Self::Bytes(b) => b.fmt(f),
        }
    }
}

impl ConfigField for IndexStorageLimit {
    fn visit<V: Visit>(&self, v: &mut V, key: &str, description: &'static str) {
        v.some(key, self, description)
    }

    fn set(&mut self, _key: &str, value: &str) -> Result<()> {
        *self = IndexStorageLimit::parse(value)?;
        Ok(())
    }
}

/// `ursa.build_read_ahead`: `auto` (the default: 256 MiB per partition of
/// the plan read, at most 4 GiB and at most an eighth of the memory
/// available) or a size `SET` for the session; 0 reads a build's partitions
/// one after another (#385).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReadAhead {
    /// Scaled with the partitions read, and capped by the memory available.
    #[default]
    Auto,
    /// A size `SET` for the session.
    Bytes(ByteSize),
}

impl ReadAhead {
    /// `auto` (or `default`), in any case, or a size ([`ByteSize::parse`]).
    pub fn parse(text: &str) -> Result<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "auto" | "default" => Ok(Self::Auto),
            _ => ByteSize::parse(text).map(Self::Bytes),
        }
    }

    /// The size `SET`, if one was.
    pub fn bytes(&self) -> Option<u64> {
        match self {
            Self::Auto => None,
            Self::Bytes(b) => Some(b.0),
        }
    }
}

impl fmt::Display for ReadAhead {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Auto => f.write_str("auto"),
            Self::Bytes(b) => b.fmt(f),
        }
    }
}

impl ConfigField for ReadAhead {
    fn visit<V: Visit>(&self, v: &mut V, key: &str, description: &'static str) {
        v.some(key, self, description)
    }

    fn set(&mut self, _key: &str, value: &str) -> Result<()> {
        *self = ReadAhead::parse(value)?;
        Ok(())
    }
}

/// A number of bytes, written as plain bytes (`1048576`) or with a binary
/// unit (`512KiB`, `64MiB`, `8GiB`, `1TiB`; `B` for bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteSize(pub u64);

const UNITS: [(&str, u64); 5] = [
    ("TiB", 1 << 40),
    ("GiB", 1 << 30),
    ("MiB", 1 << 20),
    ("KiB", 1 << 10),
    ("B", 1),
];

impl ByteSize {
    /// Parse `512KiB`, `8 GiB`, `1.5GiB` or `1048576`. Units are binary and
    /// matched without regard to case.
    pub fn parse(text: &str) -> Result<Self> {
        let invalid = || {
            DataFusionError::Configuration(format!(
                "'{text}' is not a size; write bytes (1048576) or a number with KiB, MiB, GiB \
                 or TiB (8GiB)"
            ))
        };
        let text = text.trim();
        let split = text
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .unwrap_or(text.len());
        let (number, unit) = (text[..split].trim(), text[split..].trim());
        let scale = match unit {
            "" => 1,
            unit => {
                UNITS
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case(unit))
                    .ok_or_else(invalid)?
                    .1
            }
        };
        if let Ok(n) = number.parse::<u64>() {
            return n.checked_mul(scale).map(ByteSize).ok_or_else(invalid);
        }
        let n: f64 = number.parse().map_err(|_| invalid())?;
        let bytes = n * scale as f64;
        if !bytes.is_finite() || bytes < 0.0 || bytes >= u64::MAX as f64 {
            return Err(invalid());
        }
        Ok(ByteSize(bytes as u64))
    }
}

impl fmt::Display for ByteSize {
    /// In the largest binary unit that divides it, as `SHOW` prints it.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (name, scale) = UNITS
            .iter()
            .find(|(_, scale)| self.0 != 0 && self.0.is_multiple_of(*scale))
            .copied()
            .unwrap_or(("B", 1));
        if name == "B" {
            write!(f, "{}", self.0)
        } else {
            write!(f, "{}{name}", self.0 / scale)
        }
    }
}

impl ConfigField for ByteSize {
    fn visit<V: Visit>(&self, v: &mut V, key: &str, description: &'static str) {
        v.some(key, self, description)
    }

    fn set(&mut self, _key: &str, value: &str) -> Result<()> {
        *self = ByteSize::parse(value)?;
        Ok(())
    }
}

/// A limit `SET` as a whole number, 0 for no limit (`ursa.max_paths`,
/// `ursa.graph_max_edges`): `name` is the setting, for the message when
/// `text` is not one, in the style of the other settings' messages (rather
/// than DataFusion's "Error parsing '-5' as usize").
pub fn parse_limit(name: &str, text: &str) -> Result<usize> {
    text.trim().parse::<usize>().map_err(|_| {
        DataFusionError::Configuration(format!(
            "{name} must be a non-negative integer (0 for no limit); got {text}"
        ))
    })
}

/// A setting that is a limit: a whole number, 0 for no limit, parsed with
/// [`parse_limit`] so a bad value names the setting.
macro_rules! limit_setting {
    ($(#[$doc:meta])* $ty:ident, $name:literal) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct $ty(pub usize);

        impl fmt::Display for $ty {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }

        impl ConfigField for $ty {
            fn visit<V: Visit>(&self, v: &mut V, key: &str, description: &'static str) {
                v.some(key, self, description)
            }

            fn set(&mut self, _key: &str, value: &str) -> Result<()> {
                self.0 = parse_limit($name, value)?;
                Ok(())
            }
        }
    };
}

limit_setting!(
    /// `ursa.max_paths`: the most paths one path search holds.
    MaxPaths,
    "ursa.max_paths"
);
limit_setting!(
    /// `ursa.graph_max_edges`: the most edges the graph view draws.
    GraphMaxEdges,
    "ursa.graph_max_edges"
);

/// Which notices a session prints (`ursa.notices`): one line each, to the
/// sink the host installed (`crate::notices`; the CLI's is stderr).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum NoticeLevel {
    /// None.
    Off,
    /// Index builds that take more than a second, and every stored-index
    /// decision that loses work: an index not stored, an index evicted, a
    /// failed write.
    #[default]
    On,
    /// Every index build, load and store, however quick, and the phases of a
    /// load and of a point query.
    All,
}

impl NoticeLevel {
    /// `on`, `off` or `all` (`true` and `false` too), in any case.
    pub fn parse(text: &str) -> Result<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "off" | "false" => Ok(Self::Off),
            "on" | "true" => Ok(Self::On),
            "all" => Ok(Self::All),
            _ => Err(DataFusionError::Configuration(format!(
                "'{text}' is not a notice level; use 'on', 'off' or 'all'"
            ))),
        }
    }
}

impl fmt::Display for NoticeLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Off => "off",
            Self::On => "on",
            Self::All => "all",
        })
    }
}

impl ConfigField for NoticeLevel {
    fn visit<V: Visit>(&self, v: &mut V, key: &str, description: &'static str) {
        v.some(key, self, description)
    }

    fn set(&mut self, _key: &str, value: &str) -> Result<()> {
        *self = NoticeLevel::parse(value)?;
        Ok(())
    }
}

/// How a new graph index lays out its adjacency (`ursa.index_layout`,
/// #173).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum IndexLayout {
    /// Each node's neighbours as 4-byte ids, in edge-row order: the fastest
    /// to read.
    #[default]
    Plain,
    /// Each node's neighbours sorted and stored as varint-coded gaps
    /// (`ursa_core::packed`): about 1.5 to 2 bytes a neighbour once the
    /// nodes are numbered for locality, against 4, in both directions, for
    /// a slower read.
    Compressed,
}

impl IndexLayout {
    /// `plain` (or `default`) or `compressed`, in any case.
    pub fn parse(text: &str) -> Result<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "plain" | "default" => Ok(Self::Plain),
            "compressed" => Ok(Self::Compressed),
            _ => Err(DataFusionError::Configuration(format!(
                "'{text}' is not an index layout; use 'plain' or 'compressed'"
            ))),
        }
    }
}

impl fmt::Display for IndexLayout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Plain => "plain",
            Self::Compressed => "compressed",
        })
    }
}

impl ConfigField for IndexLayout {
    fn visit<V: Visit>(&self, v: &mut V, key: &str, description: &'static str) {
        v.some(key, self, description)
    }

    fn set(&mut self, _key: &str, value: &str) -> Result<()> {
        *self = IndexLayout::parse(value)?;
        Ok(())
    }
}

/// How a result names string node ids (`ursa.id_output`, URSA-78 spike).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum IdOutput {
    /// `Utf8`, every id's bytes copied into the result: today's output.
    #[default]
    Utf8,
    /// `Utf8View`: a 16-byte view per row into the graph index's id store.
    View,
    /// `Dictionary(UInt32, Utf8)` over the whole id store, the keys the
    /// nodes' numbers (per-node results only; a path search gives `Utf8`).
    Dictionary,
}

impl IdOutput {
    /// `utf8` (or `default`), `view` or `dictionary`, in any case.
    pub fn parse(text: &str) -> Result<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "utf8" | "default" => Ok(Self::Utf8),
            "view" => Ok(Self::View),
            "dictionary" => Ok(Self::Dictionary),
            _ => Err(DataFusionError::Configuration(format!(
                "'{text}' is not an id output; use 'utf8', 'view' or 'dictionary'"
            ))),
        }
    }
}

impl fmt::Display for IdOutput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Utf8 => "utf8",
            Self::View => "view",
            Self::Dictionary => "dictionary",
        })
    }
}

impl ConfigField for IdOutput {
    fn visit<V: Visit>(&self, v: &mut V, key: &str, description: &'static str) {
        v.some(key, self, description)
    }

    fn set(&mut self, _key: &str, value: &str) -> Result<()> {
        *self = IdOutput::parse(value)?;
        Ok(())
    }
}

extensions_options! {
    /// Ursa's settings (`SET ursa.<name> = …`).
    pub struct UrsaOptions {
        /// The most bytes of graph indexes a `.ursa` database keeps on disk:
        /// a new index is stored only within it, removing the least recently
        /// used to make room. Lowering it removes nothing. Default auto: 25%
        /// of the free space on the database's disk (counting its stored
        /// indexes), at least 4GiB and at most 64GiB. Lasts for the session.
        pub index_storage_limit: IndexStorageLimit, default = IndexStorageLimit::Auto
        /// Which notices to print on stderr: 'on' (slow index builds, and
        /// indexes not stored or evicted), 'all' (every index build, load
        /// and store) or 'off'. Default on.
        pub notices: NoticeLevel, default = NoticeLevel::On
        /// The most paths one GRAPH_TABLE path search holds before it stops
        /// with an error; 0 for no limit. Under ANY SHORTEST (and SHORTEST
        /// k) it counts the paths kept, never fewer than one (k) per node of
        /// the graph; otherwise the paths and prefixes held. Default
        /// 10000000.
        pub max_paths: MaxPaths, default = MaxPaths(crate::graph::path_search::MAX_PATHS)
        /// The most bytes of decoded rows an index build reads ahead of the
        /// rows it is interning, so the partitions of its edge and vertex
        /// tables decode in parallel.
        /// Default auto: 256MiB per partition read, at most 1GiB and at most
        /// an eighth of the memory available. 0 reads the partitions one
        /// after another.
        pub build_read_ahead: ReadAhead, default = ReadAhead::Auto
        /// The most edges the graph view draws (`.graph`): a result or a
        /// graph with more is refused, with a message that names this
        /// setting. 0 for no limit. Default 5000000, which a desktop
        /// browser draws; the web shell sets 500000 on a phone.
        pub graph_max_edges: GraphMaxEdges, default = GraphMaxEdges(crate::graph::view::MAX_EDGES)
        /// How a new graph index lays out its adjacency: 'plain' (each
        /// neighbour a 4-byte id) or 'compressed' (each node's neighbours
        /// sorted and stored as varint-coded gaps, about 1.5 to 2 bytes a
        /// neighbour on a large graph, in exchange for slower algorithms).
        /// An index is cached and stored under its layout, so a query after
        /// a change builds or loads the index in the new one. Results are
        /// the same in either, but for the last bits of floating-point sums
        /// and the choice among equally short paths. Default plain.
        pub index_layout: IndexLayout, default = IndexLayout::Plain
        /// Whether the numeric results of recent algorithm calls are kept in
        /// memory, so the same call over the same graph is not computed
        /// again (URSA-99). Results are the same either way. false drops
        /// what is kept. Default true.
        pub result_cache: bool, default = true
        /// The most memory the kept results take together, over every graph
        /// of the session; past it the least recently used are dropped, and
        /// a result that would not fit is not kept. Default 512MiB.
        pub result_cache_limit: ByteSize, default = ByteSize(DEFAULT_RESULT_CACHE_LIMIT)
        /// Whether reads of remote files (https://, s3://, gs://, az://) go
        /// through Ursa's local cache: their size and ETag, and the bytes
        /// read, are kept on disk, so a second query, or a new process, does
        /// not ask for them again. The directory is URSA_CACHE_DIR, else
        /// ursa/remote under the user's cache directory. Default true.
        pub remote_cache: bool, default = true
        /// The most bytes of remote file data the cache keeps on disk; past
        /// it the least recently used blocks are removed. Default 2GiB.
        pub remote_cache_limit: ByteSize, default = ByteSize(2 << 30)
        /// How many seconds a remote file's size and ETag are trusted before
        /// it is asked again, by this process or another. A file that
        /// changes within that time is an error naming it, never a mix of
        /// the two versions. 0 asks on every query. Default 300.
        pub remote_metadata_ttl: u64, default = 300
        /// Internal, for diagnosis: false builds a new graph index with its
        /// nodes in first-seen order instead of relabelled by in-degree for
        /// locality (#172), to compare the two. An index is cached and
        /// stored under its order. Default true.
        pub relabel: bool, default = true
        /// Internal, for diagnosis: false gives every graph over a filtered
        /// edge table an index of its own, instead of answering the
        /// functions that can be from the index of the unfiltered table,
        /// when the session holds it, through a mask of its edges
        /// (URSA-46). Results are the same. Default true.
        pub subgraph_mask: bool, default = true
        /// Experimental (URSA-78 spike): how a per-node result's `id`
        /// column and a GRAPH_TABLE path search's node keys give string
        /// ids: 'utf8' (a copy of each id), 'view' (`Utf8View`, views into
        /// the graph index's ids) or 'dictionary' (`Dictionary(UInt32,
        /// Utf8)` over every id; per-node results only). The values are the
        /// same; only the column type changes. Default utf8.
        pub id_output: IdOutput, default = IdOutput::Utf8
        /// Internal, for diagnosis: false plans a GRAPH_TABLE triangle as
        /// joins, and counts the walks of a quantified edge by listing them
        /// (within ursa.max_paths), to compare with matching and counting
        /// them on the graph index. The results are the same. Default true.
        pub match_kernels: bool, default = true
        /// Internal, for diagnosis: false runs a GRAPH_TABLE pattern's
        /// chain of edges from a known node as a search per edge, hash-joined
        /// on ids, instead of as one operator (URSA-79), to compare the two.
        /// The rows are the same. Default true.
        pub pattern_expand: bool, default = true
    }
}

impl ConfigExtension for UrsaOptions {
    const PREFIX: &'static str = "ursa";
}

/// `config` with Ursa's settings, unless it has them.
pub(crate) fn with_options(mut config: SessionConfig) -> SessionConfig {
    if config.options().extensions.get::<UrsaOptions>().is_none() {
        config
            .options_mut()
            .extensions
            .insert(UrsaOptions::default());
    }
    config
}

/// The session's `ursa.notices`.
pub fn notice_level(config: &SessionConfig) -> NoticeLevel {
    config
        .options()
        .extensions
        .get::<UrsaOptions>()
        .map_or(NoticeLevel::default(), |o| o.notices)
}

/// The session's `ursa.max_paths`: `None` when it is 0, no limit.
pub fn max_paths(config: &SessionConfig) -> Option<usize> {
    let n = config
        .options()
        .extensions
        .get::<UrsaOptions>()
        .map_or(crate::graph::path_search::MAX_PATHS, |o| o.max_paths.0);
    (n > 0).then_some(n)
}

/// The session's `ursa.graph_max_edges`: the most edges the graph view
/// draws; `usize::MAX` when it is 0, no limit.
pub fn graph_max_edges(config: &SessionConfig) -> usize {
    let n = config
        .options()
        .extensions
        .get::<UrsaOptions>()
        .map_or(crate::graph::view::MAX_EDGES, |o| o.graph_max_edges.0);
    if n == 0 {
        usize::MAX
    } else {
        n
    }
}

/// The session's `ursa.index_layout`.
pub fn index_layout(config: &SessionConfig) -> IndexLayout {
    config
        .options()
        .extensions
        .get::<UrsaOptions>()
        .map_or(IndexLayout::default(), |o| o.index_layout)
}

/// The session's `ursa.match_kernels`: whether a triangle is matched, and
/// walks are counted, on the graph index (URSA-80).
pub fn match_kernels(options: &datafusion::config::ConfigOptions) -> bool {
    options
        .extensions
        .get::<UrsaOptions>()
        .is_none_or(|o| o.match_kernels)
}

/// The default `ursa.result_cache_limit`: a PageRank of 40M nodes is 320 MB.
const DEFAULT_RESULT_CACHE_LIMIT: u64 = 512 << 20;

/// The most bytes of algorithm results the session keeps
/// (`ursa.result_cache_limit`); `None` when it keeps none
/// (`ursa.result_cache = false`, or a limit of 0).
pub fn result_cache_limit(config: &SessionConfig) -> Option<u64> {
    let limit = config
        .options()
        .extensions
        .get::<UrsaOptions>()
        .map_or(DEFAULT_RESULT_CACHE_LIMIT, |o| {
            o.result_cache_limit.0 * u64::from(o.result_cache)
        });
    (limit > 0).then_some(limit)
}

/// The session's `ursa.relabel`: whether a new graph index of enough edges
/// numbers its nodes by in-degree (#172).
pub fn relabel(config: &SessionConfig) -> bool {
    config
        .options()
        .extensions
        .get::<UrsaOptions>()
        .is_none_or(|o| o.relabel)
}

/// The session's `ursa.subgraph_mask`: whether a graph over a filtered edge
/// table may be answered from the unfiltered table's index (URSA-46).
pub fn subgraph_mask(config: &SessionConfig) -> bool {
    config
        .options()
        .extensions
        .get::<UrsaOptions>()
        .is_none_or(|o| o.subgraph_mask)
}

/// The session's `ursa.id_output`.
pub fn id_output(options: &datafusion::config::ConfigOptions) -> IdOutput {
    options
        .extensions
        .get::<UrsaOptions>()
        .map_or(IdOutput::default(), |o| o.id_output)
}

/// The session's `ursa.pattern_expand`: whether a pattern's anchored chain
/// of edges is one operator (URSA-79).
pub(crate) fn pattern_expand(options: &datafusion::config::ConfigOptions) -> bool {
    options
        .extensions
        .get::<UrsaOptions>()
        .is_none_or(|o| o.pattern_expand)
}

/// The session's `ursa.build_read_ahead`, if it was `SET`; `None` when it
/// is `auto` (see `graph::in_order`).
pub fn build_read_ahead_set(config: &SessionConfig) -> Option<u64> {
    config
        .options()
        .extensions
        .get::<UrsaOptions>()
        .and_then(|o| o.build_read_ahead.bytes())
}

/// The session's remote cache settings: `ursa.remote_cache`,
/// `ursa.remote_cache_limit` and `ursa.remote_metadata_ttl`.
pub fn remote_cache(config: &SessionConfig) -> (bool, u64, u64) {
    config
        .options()
        .extensions
        .get::<UrsaOptions>()
        .map_or((true, 2 << 30, 300), |o| {
            (
                o.remote_cache,
                o.remote_cache_limit.0,
                o.remote_metadata_ttl,
            )
        })
}

/// The session's `ursa.index_storage_limit`, if it was `SET`; `None` when it
/// is `auto`, the database's default (`Database::index_storage_limit` gives
/// the limit in effect).
pub fn index_storage_limit_set(config: &SessionConfig) -> Option<u64> {
    config
        .options()
        .extensions
        .get::<UrsaOptions>()
        .and_then(|o| o.index_storage_limit.bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_parse_or_name_their_setting() {
        assert_eq!(parse_limit("ursa.max_paths", "1000").unwrap(), 1000);
        assert_eq!(parse_limit("ursa.max_paths", " 0 ").unwrap(), 0);
        for bad in ["-5", "lots", "1.5", ""] {
            let e = parse_limit("ursa.max_paths", bad).unwrap_err().to_string();
            assert!(
                e.ends_with(&format!(
                    "ursa.max_paths must be a non-negative integer (0 for no limit); got {bad}"
                )),
                "{e}"
            );
        }
    }

    #[test]
    fn layouts_parse_and_print() {
        assert_eq!(IndexLayout::default().to_string(), "plain");
        for (text, layout) in [
            ("plain", IndexLayout::Plain),
            ("DEFAULT", IndexLayout::Plain),
            (" Compressed ", IndexLayout::Compressed),
        ] {
            assert_eq!(IndexLayout::parse(text).unwrap(), layout, "{text}");
        }
        let e = IndexLayout::parse("zipped").unwrap_err().to_string();
        assert!(
            e.ends_with("'zipped' is not an index layout; use 'plain' or 'compressed'"),
            "{e}"
        );
        assert_eq!(IndexLayout::Compressed.to_string(), "compressed");
    }

    #[test]
    fn sizes_parse_and_print() {
        for (text, bytes) in [
            ("0", 0),
            ("1048576", 1 << 20),
            ("512KiB", 512 << 10),
            ("64 MiB", 64 << 20),
            ("8GiB", 8 << 30),
            ("8gib", 8 << 30),
            ("1.5GiB", 3 << 29),
            ("2TiB", 2 << 40),
            ("100B", 100),
        ] {
            assert_eq!(ByteSize::parse(text).unwrap(), ByteSize(bytes), "{text}");
        }
        for bad in [
            "",
            "GiB",
            "8GB",
            "-1",
            "8 gigabytes",
            "1e3",
            "99999999999TiB",
        ] {
            assert!(ByteSize::parse(bad).is_err(), "{bad}");
        }
        assert_eq!(ByteSize(4 << 30).to_string(), "4GiB");
        assert_eq!(ByteSize(1536 << 20).to_string(), "1536MiB");
        assert_eq!(ByteSize(1000).to_string(), "1000");
        assert_eq!(ByteSize(0).to_string(), "0");
    }

    #[test]
    fn the_limit_is_auto_or_a_size() {
        assert_eq!(IndexStorageLimit::default().to_string(), "auto");
        for auto in ["auto", "AUTO", "default"] {
            assert_eq!(
                IndexStorageLimit::parse(auto).unwrap(),
                IndexStorageLimit::Auto
            );
        }
        let set = IndexStorageLimit::parse("50MiB").unwrap();
        assert_eq!(set.to_string(), "50MiB");
        assert_eq!(set.bytes(), Some(50 << 20));
        assert!(IndexStorageLimit::parse("lots").is_err());
    }

    #[test]
    fn the_default_limit_is_a_quarter_of_the_space_within_bounds() {
        let gib = 1u64 << 30;
        assert_eq!(default_index_storage_limit(None), 4 * gib);
        assert_eq!(default_index_storage_limit(Some(0)), 4 * gib);
        assert_eq!(default_index_storage_limit(Some(10 * gib)), 4 * gib);
        // 25%, rounded down to a multiple of 4 GiB.
        assert_eq!(default_index_storage_limit(Some(100 * gib)), 24 * gib);
        assert_eq!(default_index_storage_limit(Some(103 * gib)), 24 * gib);
        assert_eq!(default_index_storage_limit(Some(87 * gib)), 20 * gib);
        assert_eq!(default_index_storage_limit(Some(95 * gib)), 20 * gib);
        assert_eq!(default_index_storage_limit(Some(96 * gib)), 24 * gib);
        assert_eq!(default_index_storage_limit(Some(1 << 50)), 64 * gib);
        assert_eq!(default_index_storage_limit(Some(u64::MAX)), 64 * gib);
    }
}
