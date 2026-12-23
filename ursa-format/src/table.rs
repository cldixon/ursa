//! A graph table: a set of immutable segment files and a chain of small
//! manifests that say which of them make up the graph at each snapshot.
//!
//! ```text
//! <table root>/
//!   latest.json                          a copy of the newest manifest (a hint)
//!   manifests/00000000000000000001.json  one per commit, never rewritten
//!   manifests/00000000000000000002.json
//!   data/base-<file id>.ugi              segment files, never rewritten
//!   data/delta-<file id>.ugi
//! ```
//!
//! **A manifest** is complete on its own: it lists every snapshot still
//! kept, and for each the files that make it up, in order (a base, then its
//! deltas). A graph has few files, so there is no second level of manifest
//! lists as in Iceberg; one small JSON object is the whole table state.
//!
//! **A commit** writes the files it adds, then puts manifest `N + 1` only
//! if no object has that name ([`Store::put_if_absent`]). Of two writers
//! that both read manifest `N`, one gets `N + 1` and the other gets
//! [`Error::Conflict`], reads the table again and retries on top of the
//! winner. The files a loser wrote are garbage, collected later.
//!
//! **`latest.json`** is the newest manifest again under a fixed name, so a
//! reader over plain HTTPS, which cannot list, opens a table in one request.
//! It is written after the commit and may lag; the numbered manifests are
//! the truth, and [`Table::latest`] checks for a newer one.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde_json::{json, Map, Value};

use crate::error::{corrupt, invalid, Error, Result};
use crate::graph::{Csr, Order};
use crate::header::hex;
use crate::io::{Session, Step};
use crate::keys::{Key, KeyType, Keys};
use crate::meta::SegmentKind;
use crate::segment::{AdjKind, OpenOptions, Segment};
use crate::store::Store;
use crate::view::{Direction, View};
use crate::writer::{
    write_base, BaseInput, DeltaEdges, DeltaInput, EdgeTable, NodeGroup, WriteOptions,
};

/// The `format` member of every manifest.
pub const MANIFEST_FORMAT: &str = "ursa-graph-table";
/// The manifest format version this crate reads and writes.
pub const MANIFEST_VERSION: u64 = 1;
/// The largest manifest a reader parses: 16 MiB. A manifest of a thousand
/// snapshots of ten files each is about 4 MiB.
pub const MAX_MANIFEST_LEN: usize = 16 << 20;
/// The name of the hint: a copy of the newest manifest.
pub const LATEST: &str = "latest.json";

/// The name of manifest `version`.
pub fn manifest_name(version: u64) -> String {
    format!("manifests/{version:020}.json")
}

/// One segment file of a snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub path: String,
    pub kind: SegmentKind,
    pub size: u64,
    /// The file's prelude length, so a reader opens it in one request.
    pub prelude_len: u32,
    /// The file's open length (prelude and page directories).
    pub open_len: u32,
    pub file_id: String,
    pub node_start: u32,
    pub node_count: u32,
}

/// The graph at one commit.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// The version of the manifest that added the snapshot.
    pub id: u64,
    pub parent: Option<u64>,
    pub timestamp_ms: u64,
    /// `create`, `append`, `compact` or `rebuild`.
    pub operation: String,
    pub epoch: u32,
    /// The size of the node id space.
    pub nodes: u32,
    /// The base, then its deltas in order.
    pub files: Vec<FileEntry>,
    /// What source data the snapshot was built from (see the spec).
    pub sources: Value,
}

/// A table's state at one version.
#[derive(Debug, Clone, PartialEq)]
pub struct Manifest {
    pub table_id: String,
    pub version: u64,
    /// The id of the current snapshot.
    pub current: u64,
    pub snapshots: Vec<Snapshot>,
    /// Free-form: the graph's definition.
    pub properties: Value,
}

impl Manifest {
    /// The current snapshot.
    pub fn current(&self) -> Result<&Snapshot> {
        self.snapshot(self.current)
    }

    /// The snapshot `id`, if the manifest still keeps it.
    pub fn snapshot(&self, id: u64) -> Result<&Snapshot> {
        self.snapshots
            .iter()
            .find(|s| s.id == id)
            .ok_or_else(|| Error::NotFound(format!("snapshot {id}")))
    }

    /// The last snapshot committed at or before `timestamp_ms`.
    pub fn snapshot_at(&self, timestamp_ms: u64) -> Option<&Snapshot> {
        self.snapshots
            .iter()
            .filter(|s| s.timestamp_ms <= timestamp_ms)
            .max_by_key(|s| s.id)
    }

    /// The manifest as JSON bytes.
    pub fn encode(&self) -> Vec<u8> {
        let snapshots: Vec<Value> = self
            .snapshots
            .iter()
            .map(|s| {
                let files: Vec<Value> = s
                    .files
                    .iter()
                    .map(|f| {
                        json!({
                            "path": f.path,
                            "kind": match f.kind { SegmentKind::Base => "base", SegmentKind::Delta => "delta" },
                            "size": f.size, "prelude": f.prelude_len, "open": f.open_len,
                            "file-id": f.file_id,
                            "node-start": f.node_start, "node-count": f.node_count,
                        })
                    })
                    .collect();
                json!({
                    "id": s.id, "parent": s.parent, "timestamp-ms": s.timestamp_ms,
                    "operation": s.operation, "epoch": s.epoch, "nodes": s.nodes,
                    "files": files, "sources": s.sources,
                })
            })
            .collect();
        let v = json!({
            "format": MANIFEST_FORMAT,
            "format-version": MANIFEST_VERSION,
            "required-features": [],
            "table-id": self.table_id,
            "version": self.version,
            "current-snapshot": self.current,
            "snapshots": snapshots,
            "properties": self.properties,
        });
        serde_json::to_vec_pretty(&v).expect("JSON values always serialize")
    }

    /// Parse a manifest. Members this reader does not know are ignored; a
    /// required feature it does not know is [`Error::Unsupported`].
    pub fn decode(bytes: &[u8]) -> Result<Manifest> {
        if bytes.len() > MAX_MANIFEST_LEN {
            return Err(Error::Limit(format!(
                "a manifest of {} bytes (the limit is {MAX_MANIFEST_LEN})",
                bytes.len()
            )));
        }
        let v: Value =
            serde_json::from_slice(bytes).map_err(|e| corrupt!("the manifest is not JSON: {e}"))?;
        let m = v
            .as_object()
            .ok_or_else(|| corrupt!("the manifest is not a JSON object"))?;
        if m.get("format").and_then(Value::as_str) != Some(MANIFEST_FORMAT) {
            return Err(corrupt!("not a graph table manifest"));
        }
        let version = num(m, "format-version")?;
        if version != MANIFEST_VERSION {
            return Err(Error::Unsupported(format!(
                "manifest format version {version}"
            )));
        }
        if let Some(f) = m
            .get("required-features")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
        {
            return Err(Error::Unsupported(format!(
                "the table requires feature {f}"
            )));
        }
        let mut snapshots = Vec::new();
        for s in m
            .get("snapshots")
            .and_then(Value::as_array)
            .ok_or_else(|| corrupt!("the manifest has no snapshots"))?
        {
            let s = s
                .as_object()
                .ok_or_else(|| corrupt!("a snapshot is not an object"))?;
            let mut files = Vec::new();
            for f in s
                .get("files")
                .and_then(Value::as_array)
                .ok_or_else(|| corrupt!("a snapshot has no files"))?
            {
                let f = f
                    .as_object()
                    .ok_or_else(|| corrupt!("a file entry is not an object"))?;
                let path = text(f, "path")?;
                if path.starts_with('/')
                    || path
                        .split('/')
                        .any(|p| p.is_empty() || p == "." || p == "..")
                {
                    return Err(corrupt!("a file path {path:?} that leaves the table"));
                }
                files.push(FileEntry {
                    path: path.to_string(),
                    kind: match text(f, "kind")? {
                        "base" => SegmentKind::Base,
                        "delta" => SegmentKind::Delta,
                        other => return Err(Error::Unsupported(format!("file kind {other:?}"))),
                    },
                    size: num(f, "size")?,
                    prelude_len: small(f, "prelude")?,
                    open_len: small(f, "open")?,
                    file_id: text(f, "file-id")?.to_string(),
                    node_start: small(f, "node-start")?,
                    node_count: small(f, "node-count")?,
                });
            }
            if files.first().map(|f| f.kind) != Some(SegmentKind::Base)
                || files[1..].iter().any(|f| f.kind != SegmentKind::Delta)
            {
                return Err(corrupt!("a snapshot that is not a base and its deltas"));
            }
            snapshots.push(Snapshot {
                id: num(s, "id")?,
                parent: s.get("parent").and_then(Value::as_u64),
                timestamp_ms: num(s, "timestamp-ms")?,
                operation: text(s, "operation")?.to_string(),
                epoch: small(s, "epoch")?,
                nodes: small(s, "nodes")?,
                files,
                sources: s.get("sources").cloned().unwrap_or(Value::Null),
            });
        }
        let manifest = Manifest {
            table_id: text(m, "table-id")?.to_string(),
            version: num(m, "version")?,
            current: num(m, "current-snapshot")?,
            snapshots,
            properties: m.get("properties").cloned().unwrap_or(Value::Null),
        };
        manifest.current()?;
        Ok(manifest)
    }
}

fn num(m: &Map<String, Value>, key: &str) -> Result<u64> {
    m.get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| corrupt!("the manifest has no number {key:?}"))
}

fn small(m: &Map<String, Value>, key: &str) -> Result<u32> {
    u32::try_from(num(m, key)?).map_err(|_| corrupt!("the manifest's {key:?} is too large"))
}

fn text<'a>(m: &'a Map<String, Value>, key: &str) -> Result<&'a str> {
    m.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| corrupt!("the manifest has no string {key:?}"))
}

/// Open the segment that is `bytes`, alone.
fn open_bytes(bytes: Arc<Vec<u8>>) -> Result<Segment> {
    let mut session = Session::new();
    let file = session.add_whole(bytes);
    session.run(|ctx| Segment::open(ctx, file, &OpenOptions::default()))
}

/// A graph table in a store.
#[derive(Debug, Clone)]
pub struct Table<S> {
    store: S,
}

impl<S: Store> Table<S> {
    /// The table whose root is `store`.
    pub fn new(store: S) -> Self {
        Table { store }
    }

    /// The table's store.
    pub fn store(&self) -> &S {
        &self.store
    }

    /// Put a segment file in the store under its content's name; its entry.
    fn add_file(&self, bytes: Vec<u8>) -> Result<(FileEntry, Segment)> {
        let bytes = Arc::new(bytes);
        let segment = open_bytes(Arc::clone(&bytes))?;
        let h = segment.header();
        let kind = segment.meta().kind;
        let file_id = hex(&h.file_id);
        let path = format!(
            "data/{}-{file_id}.ugi",
            match kind {
                SegmentKind::Base => "base",
                SegmentKind::Delta => "delta",
            }
        );
        // A file of this name is this content already.
        self.store.put_if_absent(&path, &bytes)?;
        let entry = FileEntry {
            path,
            kind,
            size: bytes.len() as u64,
            prelude_len: h.prelude_len,
            open_len: h.open_len,
            file_id,
            node_start: segment.meta().node_start,
            node_count: segment.meta().node_count,
        };
        Ok((entry, segment))
    }

    /// Commit `manifest` as its version: [`Error::Conflict`] if another
    /// writer took the number.
    fn commit(&self, manifest: &Manifest) -> Result<()> {
        let bytes = manifest.encode();
        if !self
            .store
            .put_if_absent(&manifest_name(manifest.version), &bytes)?
        {
            return Err(Error::Conflict);
        }
        // The hint is best effort: a reader checks for a newer manifest.
        let _ = self.store.put(LATEST, &bytes);
        Ok(())
    }

    /// Create the table from a base segment, as version 1.
    pub fn create(
        &self,
        base: Vec<u8>,
        table_id: &str,
        now_ms: u64,
        sources: Value,
        properties: Value,
    ) -> Result<Manifest> {
        let (entry, segment) = self.add_file(base)?;
        if entry.kind != SegmentKind::Base {
            return Err(invalid!("a table is created from a base segment"));
        }
        let manifest = Manifest {
            table_id: table_id.to_string(),
            version: 1,
            current: 1,
            snapshots: vec![Snapshot {
                id: 1,
                parent: None,
                timestamp_ms: now_ms,
                operation: "create".into(),
                epoch: segment.meta().epoch,
                nodes: segment.nodes_end(),
                files: vec![entry],
                sources,
            }],
            properties,
        };
        self.commit(&manifest)?;
        Ok(manifest)
    }

    /// Manifest `version`.
    pub fn version(&self, version: u64) -> Result<Manifest> {
        let m = Manifest::decode(&self.store.get(&manifest_name(version))?)?;
        if m.version != version {
            return Err(corrupt!(
                "manifest {version} says it is version {}",
                m.version
            ));
        }
        Ok(m)
    }

    /// The newest manifest: the hint's, or a newer one if there is one.
    pub fn latest(&self) -> Result<Manifest> {
        let mut manifest = match self.store.get(LATEST) {
            Ok(bytes) => Manifest::decode(&bytes)?,
            Err(Error::NotFound(_)) => {
                // No hint (a commit died before writing it): list.
                let names = self.store.list("manifests/")?;
                let last = names
                    .last()
                    .ok_or_else(|| Error::NotFound("the table has no manifest".into()))?;
                Manifest::decode(&self.store.get(last)?)?
            }
            Err(e) => return Err(e),
        };
        loop {
            match self.version(manifest.version + 1) {
                Ok(next) => manifest = next,
                Err(Error::NotFound(_)) => return Ok(manifest),
                Err(e) => return Err(e),
            }
        }
    }

    /// Commit a snapshot that adds `delta` to `parent`'s current snapshot.
    pub fn append(
        &self,
        parent: &Manifest,
        delta: Vec<u8>,
        now_ms: u64,
        sources: Value,
    ) -> Result<Manifest> {
        let cur = parent.current()?;
        let (entry, segment) = self.add_file(delta)?;
        if entry.kind != SegmentKind::Delta
            || segment.meta().epoch != cur.epoch
            || entry.node_start != cur.nodes
        {
            return Err(invalid!(
                "the delta does not follow the current snapshot (epoch {}, {} nodes)",
                cur.epoch,
                cur.nodes
            ));
        }
        let mut files = cur.files.clone();
        files.push(entry);
        self.commit_snapshot(
            parent,
            "append",
            cur.epoch,
            segment.nodes_end(),
            files,
            now_ms,
            sources,
        )
    }

    /// Commit a snapshot that is `base` alone, in place of `parent`'s
    /// current snapshot: a compaction (the same graph and ids) or a rebuild
    /// (a new id epoch).
    pub fn replace(
        &self,
        parent: &Manifest,
        base: Vec<u8>,
        operation: &str,
        now_ms: u64,
    ) -> Result<Manifest> {
        let cur = parent.current()?;
        let (entry, segment) = self.add_file(base)?;
        if entry.kind != SegmentKind::Base {
            return Err(invalid!("a snapshot is replaced by a base segment"));
        }
        let sources = cur.sources.clone();
        self.commit_snapshot(
            parent,
            operation,
            segment.meta().epoch,
            segment.nodes_end(),
            vec![entry],
            now_ms,
            sources,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn commit_snapshot(
        &self,
        parent: &Manifest,
        operation: &str,
        epoch: u32,
        nodes: u32,
        files: Vec<FileEntry>,
        now_ms: u64,
        sources: Value,
    ) -> Result<Manifest> {
        let version = parent.version + 1;
        let mut manifest = parent.clone();
        manifest.version = version;
        manifest.current = version;
        manifest.snapshots.push(Snapshot {
            id: version,
            parent: Some(parent.current),
            timestamp_ms: now_ms,
            operation: operation.to_string(),
            epoch,
            nodes,
            files,
            sources,
        });
        self.commit(&manifest)?;
        Ok(manifest)
    }

    /// Commit a manifest that keeps only the newest `keep` snapshots.
    pub fn expire(&self, parent: &Manifest, keep: usize) -> Result<Manifest> {
        let mut manifest = parent.clone();
        manifest.version += 1;
        let drop = manifest.snapshots.len().saturating_sub(keep.max(1));
        manifest.snapshots.drain(..drop);
        self.commit(&manifest)?;
        Ok(manifest)
    }

    /// Delete what `manifest` no longer needs: data files none of its
    /// snapshots lists, and manifests older than it. Returns the names
    /// deleted.
    ///
    /// Only safe once no reader still uses an older manifest and no writer
    /// is mid-commit (its files are not listed yet): a real collector keeps
    /// anything younger than a grace period. This one is told when.
    pub fn collect_garbage(&self, manifest: &Manifest) -> Result<Vec<String>> {
        let live: HashSet<&str> = manifest
            .snapshots
            .iter()
            .flat_map(|s| s.files.iter().map(|f| f.path.as_str()))
            .collect();
        let mut deleted = Vec::new();
        for name in self.store.list("data/")? {
            if !live.contains(name.as_str()) {
                self.store.delete(&name)?;
                deleted.push(name);
            }
        }
        let current = manifest_name(manifest.version);
        for name in self.store.list("manifests/")? {
            if name < current {
                self.store.delete(&name)?;
                deleted.push(name);
            }
        }
        Ok(deleted)
    }

    /// Open `snapshot`: add its files to `session` and read all their
    /// preludes in one round (the manifest gives their lengths).
    pub fn open(&self, snapshot: &Snapshot, session: &mut Session, full: bool) -> Result<View> {
        let mut files = Vec::with_capacity(snapshot.files.len());
        for f in &snapshot.files {
            let id = session.add_file(self.store.source(&f.path)?);
            files.push((id, f));
        }
        let segments = session.run(|ctx| {
            let mut out = Vec::with_capacity(files.len());
            let mut pending = false;
            for (id, f) in &files {
                let opts = OpenOptions {
                    full,
                    lengths: Some((f.prelude_len, f.open_len)),
                    ..OpenOptions::default()
                };
                match Segment::open(ctx, *id, &opts)? {
                    Step::Ready(s) => out.push(s),
                    Step::Pending => pending = true,
                }
            }
            Ok(if pending {
                Step::Pending
            } else {
                Step::Ready(out)
            })
        })?;
        for (s, f) in segments.iter().zip(&snapshot.files) {
            if hex(&s.header().file_id) != f.file_id || s.header().file_len != f.size {
                return Err(corrupt!("{} is not the file the manifest lists", f.path));
            }
        }
        let mut segments = segments.into_iter();
        let base = segments
            .next()
            .ok_or_else(|| corrupt!("a snapshot with no files"))?;
        View::new(base, segments.collect())
    }
}

/// A change to a graph, by key.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    /// New nodes: `(vertex table, key)`.
    pub add_nodes: Vec<(String, Key)>,
    /// Nodes to delete, with every edge at them: `(vertex table, key)`.
    pub del_nodes: Vec<(String, Key)>,
    /// New edges: `(edge table, source key, destination key)`.
    pub add_edges: Vec<(String, Key, Key)>,
    /// Edges to delete, one copy each.
    pub del_edges: Vec<(String, Key, Key)>,
}

/// Turn `changes` into a delta over `view`: look the keys up, give the new
/// nodes their ids. An edge may name a node the same change adds.
///
/// Refuses a new node whose key is a live node's, and an edge or a deleted
/// node whose key is no node's.
pub fn resolve(session: &Session, view: &View, changes: &Changes) -> Result<DeltaInput> {
    // The keys to look up, each once.
    let tables: HashMap<&str, (&str, &str)> = view
        .edge_tables()
        .map(|(name, s, d)| (name, (s, d)))
        .collect();
    let ends = |edge_table: &str| -> Result<(&str, &str)> {
        tables
            .get(edge_table)
            .copied()
            .ok_or_else(|| invalid!("the graph has no edge table {edge_table:?}"))
    };
    let mut wanted: Vec<(&str, &Key)> = Vec::new();
    for (t, k) in changes.add_nodes.iter().chain(&changes.del_nodes) {
        wanted.push((t, k));
    }
    for (e, s, d) in changes.add_edges.iter().chain(&changes.del_edges) {
        let (st, dt) = ends(e)?;
        wanted.push((st, s));
        wanted.push((dt, d));
    }
    wanted.sort_unstable();
    wanted.dedup();
    let found: Vec<Option<u32>> = session.run(|ctx| {
        let mut out = Vec::with_capacity(wanted.len());
        let mut pending = false;
        for (table, key) in &wanted {
            match view.lookup(ctx, table, key.as_ref())? {
                Step::Ready(v) => out.push(v),
                Step::Pending => pending = true,
            }
        }
        Ok(if pending {
            Step::Pending
        } else {
            Step::Ready(out)
        })
    })?;
    let mut ids: HashMap<(&str, &Key), u32> = wanted
        .iter()
        .zip(&found)
        .filter_map(|(w, f)| f.map(|v| (*w, v)))
        .collect();

    // New nodes take the next ids in the order given; a run of one table's
    // nodes is a group.
    let node_start = view.n_nodes();
    let mut groups: Vec<NodeGroup> = Vec::new();
    for (next, (t, k)) in (u64::from(node_start)..).zip(&changes.add_nodes) {
        if ids.contains_key(&(t.as_str(), k)) {
            return Err(invalid!("{t:?} already has a node with key {k:?}"));
        }
        if next >= u64::from(u32::MAX) {
            return Err(invalid!("more than {} nodes", u32::MAX));
        }
        match groups.last_mut() {
            Some(g) if &g.table == t => g.keys.push(k.as_ref())?,
            _ => {
                let mut keys = Keys::empty(match k {
                    Key::Int(_) => KeyType::Int64,
                    Key::Bytes(_) => KeyType::Bytes,
                });
                keys.push(k.as_ref())?;
                groups.push(NodeGroup {
                    table: t.clone(),
                    keys,
                });
            }
        }
        ids.insert((t.as_str(), k), next as u32);
    }

    let id = |table: &str, key: &Key| -> Result<u32> {
        ids.get(&(table, key))
            .copied()
            .ok_or_else(|| invalid!("{table:?} has no node with key {key:?}"))
    };
    let mut dead = Vec::new();
    for (t, k) in &changes.del_nodes {
        dead.push(id(t, k)?);
    }
    dead.sort_unstable();
    dead.dedup();
    let mut edge_tables: Vec<DeltaEdges> = Vec::new();
    for (adding, list) in [(true, &changes.add_edges), (false, &changes.del_edges)] {
        for (e, s, d) in list {
            let (st, dt) = ends(e)?;
            let pair = (id(st, s)?, id(dt, d)?);
            let table = match edge_tables.iter_mut().find(|t| &t.name == e) {
                Some(t) => t,
                None => {
                    edge_tables.push(DeltaEdges {
                        name: e.clone(),
                        source: st.to_string(),
                        destination: dt.to_string(),
                        ..DeltaEdges::default()
                    });
                    edge_tables.last_mut().expect("just pushed")
                }
            };
            if adding {
                table.add.push(pair);
            } else {
                table.del.push(pair);
            }
        }
    }
    edge_tables.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(DeltaInput {
        node_start,
        groups,
        dead,
        edge_tables,
    })
}

/// One edge table of a [`Materialized`] graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterializedTable {
    pub name: String,
    pub source: String,
    pub destination: String,
    pub out: Csr,
    /// Whether the graph it was read from stores the table's in-adjacency.
    pub has_in: bool,
}

/// A view read whole into memory: what a compaction writes back as a base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Materialized {
    pub epoch: u32,
    pub groups: Vec<NodeGroup>,
    pub dead: Vec<u32>,
    pub tables: Vec<MaterializedTable>,
}

/// Read every node, key and edge of `view`.
///
/// This prototype reads a node at a time through the merged view, which is
/// simple and exact. A production compaction streams the base's pages and
/// the deltas' pages side by side (all are in node order) and never holds
/// the graph.
pub fn materialize(session: &Session, view: &View) -> Result<Materialized> {
    let mut groups = Vec::new();
    for s in view.segments() {
        for g in &s.meta().groups {
            let mut keys = Keys::empty(g.key_type);
            let nodes: Vec<u32> = (g.first..g.first + g.count).collect();
            for batch in nodes.chunks(8192) {
                let got = session.run(|ctx| {
                    let mut out = Vec::with_capacity(batch.len());
                    Ok(match s.keys_of(ctx, batch, &mut out)? {
                        Step::Ready(()) => Step::Ready(out),
                        Step::Pending => Step::Pending,
                    })
                })?;
                for k in &got {
                    keys.push(k.as_ref())?;
                }
            }
            groups.push(NodeGroup {
                table: g.table.clone(),
                keys,
            });
        }
    }
    let n = view.n_nodes();
    let mut tables = Vec::new();
    let names: Vec<(String, String, String)> = view
        .edge_tables()
        .map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()))
        .collect();
    for (ti, (name, source, destination)) in names.into_iter().enumerate() {
        let mut offsets = Vec::with_capacity(n as usize + 1);
        let mut targets = Vec::new();
        offsets.push(0u64);
        for v in 0..n {
            session.run(|ctx| view.neighbors(ctx, ti, Direction::Out, v, &mut targets))?;
            offsets.push(targets.len() as u64);
        }
        tables.push(MaterializedTable {
            name,
            source,
            destination,
            out: Csr { offsets, targets },
            has_in: view.has_direction(ti, Direction::In),
        });
    }
    Ok(Materialized {
        epoch: view.epoch(),
        groups,
        dead: view.dead(),
        tables,
    })
}

impl Materialized {
    /// The size of the node id space.
    pub fn n_nodes(&self) -> u32 {
        self.groups.iter().map(|g| g.keys.len() as u32).sum()
    }

    /// The base segment of this graph: the same ids, dead ones kept as dead.
    pub fn write_base(&self, opts: &WriteOptions) -> Result<Vec<u8>> {
        let transposed: Vec<Option<Csr>> = self
            .tables
            .iter()
            .map(|t| t.has_in.then(|| t.out.transpose()))
            .collect();
        let input = BaseInput {
            groups: self.groups.clone(),
            dead: self.dead.clone(),
            edge_tables: self
                .tables
                .iter()
                .zip(&transposed)
                .map(|(t, inc)| EdgeTable {
                    name: t.name.clone(),
                    source: t.source.clone(),
                    destination: t.destination.clone(),
                    out: &t.out,
                    in_: inc.as_ref().map(|c| c as &dyn crate::graph::Neighbors),
                    columns: vec![],
                })
                .collect(),
            columns: Vec::new(),
        };
        let opts = WriteOptions {
            epoch: self.epoch,
            ..opts.clone()
        };
        write_base(&input, &opts)
    }

    /// This graph renumbered for a new id epoch: dead ids dropped, each
    /// vertex table's nodes together, in `order` within a table. Returns
    /// the graph and the map from old ids to new (`u32::MAX` for a dead id).
    pub fn reordered(&self, order: Order) -> Result<(Materialized, Vec<u32>)> {
        let n = self.n_nodes();
        // One graph of every table's edges, to order by.
        let (mut src, mut dst) = (Vec::new(), Vec::new());
        for t in &self.tables {
            for v in 0..n {
                for &u in t.out.of(v) {
                    src.push(v);
                    dst.push(u);
                }
            }
        }
        let union = Csr::from_pairs(n, &src, &dst)?;
        let rank = order.permutation(&union, &union.transpose());
        // Each node's table, by first appearance, and its key.
        let mut table_names: Vec<&str> = Vec::new();
        let mut table_of = Vec::with_capacity(n as usize);
        let mut key_at: Vec<(usize, usize)> = Vec::with_capacity(n as usize);
        for (gi, g) in self.groups.iter().enumerate() {
            let ti = match table_names.iter().position(|t| *t == g.table) {
                Some(i) => i,
                None => {
                    table_names.push(&g.table);
                    table_names.len() - 1
                }
            };
            for i in 0..g.keys.len() {
                table_of.push(ti);
                key_at.push((gi, i));
            }
        }
        let mut live: Vec<u32> = (0..n)
            .filter(|v| self.dead.binary_search(v).is_err())
            .collect();
        live.sort_by_key(|&v| (table_of[v as usize], rank[v as usize]));
        let mut new_of_old = vec![u32::MAX; n as usize];
        for (new, &old) in live.iter().enumerate() {
            new_of_old[old as usize] = new as u32;
        }
        let mut groups: Vec<NodeGroup> = Vec::new();
        for &old in &live {
            let (gi, i) = key_at[old as usize];
            let g = &self.groups[gi];
            match groups.last_mut() {
                Some(last) if last.table == g.table => last.keys.push(g.keys.get(i))?,
                _ => {
                    let mut keys = Keys::empty(g.keys.key_type());
                    keys.push(g.keys.get(i))?;
                    groups.push(NodeGroup {
                        table: g.table.clone(),
                        keys,
                    });
                }
            }
        }
        let m = live.len() as u32;
        let mut tables = Vec::with_capacity(self.tables.len());
        for t in &self.tables {
            let (mut src, mut dst) = (Vec::new(), Vec::new());
            for &old in &live {
                for &u in t.out.of(old) {
                    // A live node's merged neighbours are live.
                    src.push(new_of_old[old as usize]);
                    dst.push(new_of_old[u as usize]);
                }
            }
            tables.push(MaterializedTable {
                name: t.name.clone(),
                source: t.source.clone(),
                destination: t.destination.clone(),
                out: Csr::from_pairs(m, &src, &dst)?,
                has_in: t.has_in,
            });
        }
        Ok((
            Materialized {
                epoch: self.epoch + 1,
                groups,
                dead: Vec::new(),
                tables,
            },
            new_of_old,
        ))
    }
}

/// The edges of one edge table that differ between two snapshots of one id
/// epoch, as `(source, destination)` ids, a parallel edge once per copy.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EdgeDiff {
    pub added: Vec<(u32, u32)>,
    pub removed: Vec<(u32, u32)>,
}

/// Append the multiset difference of the sorted lists: what `b` has and `a`
/// does not to `added`, and the reverse to `removed`, each as `(v, _)`.
fn diff_lists(v: u32, a: &[u32], b: &[u32], out: &mut EdgeDiff) {
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        if j == b.len() || (i < a.len() && a[i] < b[j]) {
            out.removed.push((v, a[i]));
            i += 1;
        } else if i == a.len() || b[j] < a[i] {
            out.added.push((v, b[j]));
            j += 1;
        } else {
            i += 1;
            j += 1;
        }
    }
}

/// The out-edges of `table` that differ between `old` and `new`.
///
/// When `new` is `old` plus deltas (the usual case: two snapshots between
/// compactions), only the nodes those deltas touch are read, so the cost is
/// the size of the change. Otherwise every node is compared.
pub fn diff(session: &Session, old: &View, new: &View, table: &str) -> Result<EdgeDiff> {
    if old.epoch() != new.epoch() {
        return Err(invalid!(
            "the snapshots are of different id epochs ({} and {}): map ids through keys",
            old.epoch(),
            new.epoch()
        ));
    }
    let (to, tn) = (old.edge_table(table)?, new.edge_table(table)?);
    let id = |s: &Segment| s.header().file_id;
    let shared = old.segments().len() <= new.segments().len()
        && old
            .segments()
            .iter()
            .zip(new.segments())
            .all(|(a, b)| id(a) == id(b));
    let later = &new.segments()[old.segments().len().min(new.segments().len())..];
    let newly_dead: Vec<u32> = later
        .iter()
        .flat_map(|s| s.dead().iter().copied())
        .collect();
    let nodes: Vec<u32> =
        if shared && (newly_dead.is_empty() || old.has_direction(to, Direction::In)) {
            // The sources the later deltas touch, and the sources of every edge
            // into a node they delete.
            let mut touched: HashSet<u32> = HashSet::new();
            for s in later {
                if let Some(ti) = s.edge_table(table) {
                    for kind in [AdjKind::Out, AdjKind::DelOut] {
                        s.scan(session, ti, kind, 8 << 20, |v, _| {
                            touched.insert(v);
                            Ok(())
                        })?;
                    }
                }
            }
            for &d in &newly_dead {
                touched.insert(d);
                if d < old.n_nodes() {
                    let mut into = Vec::new();
                    session.run(|ctx| old.neighbors(ctx, to, Direction::In, d, &mut into))?;
                    touched.extend(into);
                }
            }
            let mut nodes: Vec<u32> = touched.into_iter().collect();
            nodes.sort_unstable();
            nodes
        } else {
            (0..old.n_nodes().max(new.n_nodes())).collect()
        };
    let mut out = EdgeDiff::default();
    let (mut a, mut b) = (Vec::new(), Vec::new());
    for chunk in nodes.chunks(4096) {
        // A chunk of nodes a round, each view's pages together.
        let lists = session.run(|ctx| {
            let mut lists = Vec::with_capacity(chunk.len());
            let mut pending = false;
            for &v in chunk {
                a.clear();
                b.clear();
                if v < old.n_nodes() {
                    pending |= old.neighbors(ctx, to, Direction::Out, v, &mut a)? == Step::Pending;
                }
                if v < new.n_nodes() {
                    pending |= new.neighbors(ctx, tn, Direction::Out, v, &mut b)? == Step::Pending;
                }
                lists.push((a.clone(), b.clone()));
            }
            Ok(if pending {
                Step::Pending
            } else {
                Step::Ready(lists)
            })
        })?;
        for (&v, (a, b)) in chunk.iter().zip(&lists) {
            diff_lists(v, a, b, &mut out);
        }
    }
    Ok(out)
}
