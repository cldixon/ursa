//! Writing segment files: a base (a whole graph) or a delta (a change).
//!
//! The writer lays the sections out in three regions:
//!
//! ```text
//! ┌────────────────────────────────┐ 0
//! │ header, section directory      │
//! │ metadata (JSON)                │  the prelude: what a reader must
//! │ roots, top-k lists, key        │  hold to plan any read
//! │ bucket starts, dead nodes,     │
//! │ page directories that fit      │
//! ├────────────────────────────────┤ prelude length
//! │ page directories that did not  │  fetched whole by a reader that wants
//! │ fit the prelude budget         │  no extra round later, or a chunk at
//! ├────────────────────────────────┤  a time on demand
//! │ key index records, key columns │ open length
//! │ adjacency pages (out, then in) │
//! │ node columns                   │
//! ├────────────────────────────────┤
//! │ footer                         │
//! └────────────────────────────────┘ file length
//! ```
//!
//! The same input and options always give the same bytes, and the file id
//! in the header is a function of them.
//!
//! This prototype builds a segment in memory and returns its bytes. A
//! production writer streams the data sections to a temporary file (every
//! section here is written front to back and never revisited).

use serde_json::Value;

use crate::error::{invalid, Result};
use crate::graph::Neighbors;
use crate::header::{
    self, align_up, crc32, encode_directory, encode_footer, Header, Section, Tag, FOOTER_LEN,
    HEADER_LEN, MAJOR, MINOR, SECTION_ALIGN, SECTION_ENTRY_LEN, TAG_DEAD, TAG_ECOL, TAG_KBKT,
    TAG_KCOL, TAG_KREC, TAG_META, TAG_NCOL, TAG_PAGE, TAG_PDIR, TAG_PROOT, TAG_TOPK,
};
use crate::keys::{build_key_index, KeyRef, KeyType, Keys, DEFAULT_BUCKET_RECORDS, RECORD_LEN};
use crate::meta::{
    AdjMeta, ColType, ColumnMeta, EdgeTableMeta, GroupMeta, KeyIndexMeta, KeyStore, Meta,
    PagedMeta, SegmentKind,
};
use crate::paged::{PagedBytes, PagedWriter, DEFAULT_DIR_CHUNK, DEFAULT_PAGE_SIZE, DIR_ENTRY_LEN};
use crate::varint::encode_segment;

/// The page size a writer aims for in a string key column, by default:
/// 8 KiB.
pub const DEFAULT_KEY_PAGE_SIZE: u32 = 8 << 10;
/// The entries a top-k list holds, by default.
pub const DEFAULT_TOPK: u32 = 1000;
/// The length of a top-k entry: a node (`u32`) and its value (`f64`).
pub const TOPK_ENTRY_LEN: u64 = 12;

/// How a segment is written.
#[derive(Debug, Clone)]
pub struct WriteOptions {
    /// The page size to aim for.
    pub page_size: u32,
    /// The page size to aim for in a string key column. Smaller than an
    /// adjacency page, because a key column is read a key at a time: a
    /// 1-hop that names its neighbours reads one key from each of many
    /// pages, and moves a whole page for each.
    pub key_page_size: u32,
    /// Pages a directory chunk covers.
    pub dir_chunk: u32,
    /// Records a key index bucket holds on average.
    pub bucket_records: u32,
    /// Page directories and key bucket starts go in the prelude while it
    /// stays within this many bytes; the rest follow it.
    pub prelude_budget: u32,
    /// The name of the node order the ids are in, for the metadata.
    pub order: String,
    /// How many of the first nodes are the hot ones.
    pub hot_nodes: u32,
    /// The id epoch.
    pub epoch: u32,
    /// Free-form metadata: the source binding, the graph's definition.
    pub properties: Value,
    /// The metadata's `writer`. `None` names this crate and its version;
    /// the spec's worked example names a fixed one, so that its bytes do
    /// not change with every version of the crate.
    pub writer: Option<String>,
}

impl Default for WriteOptions {
    fn default() -> Self {
        WriteOptions {
            page_size: DEFAULT_PAGE_SIZE,
            key_page_size: DEFAULT_KEY_PAGE_SIZE,
            dir_chunk: DEFAULT_DIR_CHUNK,
            bucket_records: DEFAULT_BUCKET_RECORDS,
            prelude_budget: 512 << 10,
            order: "given".into(),
            hot_nodes: 0,
            epoch: 0,
            properties: Value::Null,
            writer: None,
        }
    }
}

/// A run of consecutive nodes of one vertex table, with their keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeGroup {
    pub table: String,
    pub keys: Keys,
}

/// An edge table of a base: its out-adjacency, and its in-adjacency if the
/// file is to have one, both over the whole node id space.
pub struct EdgeTable<'a> {
    pub name: String,
    /// The vertex table its sources are in.
    pub source: String,
    /// The vertex table its destinations are in.
    pub destination: String,
    pub out: &'a dyn Neighbors,
    pub in_: Option<&'a dyn Neighbors>,
    /// Edge columns: one value an edge, in the out-adjacency's slot order
    /// (each node's edges by ascending neighbour, as `out` gives them). An
    /// edge's source row is one (section 4.10). No top-k: `topk` must be 0.
    pub columns: Vec<Column>,
}

/// A node column's values, one a node id.
#[derive(Debug, Clone, PartialEq)]
pub enum ColumnValues {
    U32(Vec<u32>),
    U64(Vec<u64>),
    I64(Vec<i64>),
    F32(Vec<f32>),
    F64(Vec<f64>),
}

impl ColumnValues {
    /// The values' type.
    pub fn col_type(&self) -> ColType {
        match self {
            ColumnValues::U32(_) => ColType::U32,
            ColumnValues::U64(_) => ColType::U64,
            ColumnValues::I64(_) => ColType::I64,
            ColumnValues::F32(_) => ColType::F32,
            ColumnValues::F64(_) => ColType::F64,
        }
    }

    /// The number of values.
    pub fn len(&self) -> usize {
        match self {
            ColumnValues::U32(v) => v.len(),
            ColumnValues::U64(v) => v.len(),
            ColumnValues::I64(v) => v.len(),
            ColumnValues::F32(v) => v.len(),
            ColumnValues::F64(v) => v.len(),
        }
    }

    /// Whether there are no values.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Value `i` as an `f64` (exact below 2^53).
    pub fn get_f64(&self, i: usize) -> f64 {
        match self {
            ColumnValues::U32(v) => f64::from(v[i]),
            ColumnValues::U64(v) => v[i] as f64,
            ColumnValues::I64(v) => v[i] as f64,
            ColumnValues::F32(v) => f64::from(v[i]),
            ColumnValues::F64(v) => v[i],
        }
    }

    fn encode(&self) -> Vec<u8> {
        match self {
            ColumnValues::U32(v) => v.iter().flat_map(|x| x.to_le_bytes()).collect(),
            ColumnValues::U64(v) => v.iter().flat_map(|x| x.to_le_bytes()).collect(),
            ColumnValues::I64(v) => v.iter().flat_map(|x| x.to_le_bytes()).collect(),
            ColumnValues::F32(v) => v.iter().flat_map(|x| x.to_le_bytes()).collect(),
            ColumnValues::F64(v) => v.iter().flat_map(|x| x.to_le_bytes()).collect(),
        }
    }
}

/// A named node column, with a top-k list of `topk` entries (0: none).
#[derive(Debug, Clone, PartialEq)]
pub struct Column {
    pub name: String,
    pub values: ColumnValues,
    pub topk: u32,
}

/// Everything a base segment holds.
pub struct BaseInput<'a> {
    /// The nodes, in id order: group 0's keys are nodes `0..`, and so on.
    pub groups: Vec<NodeGroup>,
    /// Ids that are no longer nodes (ascending): they keep their place and
    /// their key column entry, but have no edges and are not in a key index.
    pub dead: Vec<u32>,
    pub edge_tables: Vec<EdgeTable<'a>>,
    pub columns: Vec<Column>,
}

/// The edges a delta adds to and deletes from one edge table, as
/// `(source, destination)` node ids.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeltaEdges {
    pub name: String,
    pub source: String,
    pub destination: String,
    pub add: Vec<(u32, u32)>,
    pub del: Vec<(u32, u32)>,
}

/// Everything a delta segment holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeltaInput {
    /// The id space's size before this delta: its new nodes start here.
    pub node_start: u32,
    /// The nodes it adds, in id order from `node_start`.
    pub groups: Vec<NodeGroup>,
    /// The nodes it deletes (ascending).
    pub dead: Vec<u32>,
    pub edge_tables: Vec<DeltaEdges>,
}

/// Where a section goes in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    /// Always in the prelude.
    Prelude,
    /// In the prelude if the budget allows, else right after it.
    Directory,
    /// After everything a reader opens with.
    Data,
}

struct Pending {
    tag: Tag,
    /// The section's checksum, if it is not the CRC-32 of its bytes (a
    /// pages section's is the CRC-32 of its pages' CRC fields).
    crc: Option<u32>,
    bytes: Vec<u8>,
    count: u64,
    width: u32,
    place: Place,
}

/// Collects sections and lays them out.
#[derive(Default)]
struct Assembler {
    sections: Vec<Pending>,
}

impl Assembler {
    fn add(&mut self, tag: Tag, bytes: Vec<u8>, count: u64, width: u32, place: Place) -> u32 {
        self.sections.push(Pending {
            tag,
            crc: None,
            bytes,
            count,
            width,
            place,
        });
        (self.sections.len() - 1) as u32
    }

    /// Add a paged section's three parts; its metadata.
    fn add_paged(&mut self, p: PagedBytes, dir_chunk: u32) -> PagedMeta {
        let pages = self.add(TAG_PAGE, p.pages, p.n_pages, 0, Place::Data);
        self.sections[pages as usize].crc = Some(p.pages_crc);
        let dir = self.add(
            TAG_PDIR,
            p.dir,
            p.n_pages,
            DIR_ENTRY_LEN as u32,
            Place::Directory,
        );
        let n_root = p.root.len() as u64 / 16;
        let root = self.add(TAG_PROOT, p.root, n_root, 16, Place::Prelude);
        PagedMeta {
            pages,
            dir,
            root,
            dir_chunk,
        }
    }

    /// Lay the sections out and return the file. `meta` is section 0's
    /// index holder: the metadata is encoded by the caller and added last.
    fn finish(self, prelude_budget: u32) -> Result<Vec<u8>> {
        let n = self.sections.len();
        let dir_end = u64::from(HEADER_LEN) + n as u64 * u64::from(SECTION_ENTRY_LEN);
        let mut offsets = vec![0u64; n];
        let mut at = dir_end;
        let place = |at: &mut u64, len: u64| {
            let start = align_up(*at, SECTION_ALIGN);
            *at = start + len;
            start
        };
        for (i, s) in self.sections.iter().enumerate() {
            if s.place == Place::Prelude {
                offsets[i] = place(&mut at, s.bytes.len() as u64);
            }
        }
        // Directories into the prelude, in order, while they fit.
        let mut after = Vec::new();
        for (i, s) in self.sections.iter().enumerate() {
            if s.place == Place::Directory {
                let end = align_up(at, SECTION_ALIGN) + s.bytes.len() as u64;
                if end <= u64::from(prelude_budget) {
                    offsets[i] = place(&mut at, s.bytes.len() as u64);
                } else {
                    after.push(i);
                }
            }
        }
        let prelude_len = align_up(at, SECTION_ALIGN);
        at = prelude_len;
        for i in after {
            offsets[i] = place(&mut at, self.sections[i].bytes.len() as u64);
        }
        let open_len = align_up(at, SECTION_ALIGN);
        at = open_len;
        for (i, s) in self.sections.iter().enumerate() {
            if s.place == Place::Data {
                offsets[i] = place(&mut at, s.bytes.len() as u64);
            }
        }
        let file_len = align_up(at, 8) + FOOTER_LEN;
        let (prelude_len, open_len) = match (u32::try_from(prelude_len), u32::try_from(open_len)) {
            (Ok(p), Ok(o)) => (p, o),
            _ => return Err(invalid!("the page directories are larger than 4 GiB")),
        };

        let entries: Vec<Section> = self
            .sections
            .iter()
            .zip(&offsets)
            .map(|(s, &offset)| Section {
                tag: s.tag,
                flags: 0,
                offset,
                len: s.bytes.len() as u64,
                count: s.count,
                width: s.width,
                crc: s.crc.unwrap_or_else(|| crc32(&s.bytes)),
            })
            .collect();
        let dir_bytes = encode_directory(&entries);
        let mut h = Header {
            major: MAJOR,
            minor: MINOR,
            header_len: HEADER_LEN,
            incompat: 0,
            compat: 0,
            file_len,
            prelude_len,
            open_len,
            n_sections: n as u32,
            section_entry_len: SECTION_ENTRY_LEN,
            file_id: [0; 16],
            dir_crc: crc32(&dir_bytes),
            header_crc: 0,
        };
        // The id covers the header's fields before it and the directory,
        // which holds every section's length and checksum.
        let draft = h.encode();
        h.file_id = header::file_id(&[&draft[..56], &dir_bytes]);
        let head = h.encode();
        let header_crc = header::u32_at(&head, 76);

        let mut out = vec![0u8; file_len as usize];
        out[..head.len()].copy_from_slice(&head);
        out[head.len()..head.len() + dir_bytes.len()].copy_from_slice(&dir_bytes);
        for (s, &offset) in self.sections.iter().zip(&offsets) {
            out[offset as usize..offset as usize + s.bytes.len()].copy_from_slice(&s.bytes);
        }
        let foot = encode_footer(file_len, header_crc);
        out[(file_len - FOOTER_LEN) as usize..].copy_from_slice(&foot);
        Ok(out)
    }
}

/// The groups with adjacent groups of one table merged, and each table's
/// key type.
fn merge_groups(groups: &[NodeGroup]) -> Result<Vec<NodeGroup>> {
    let mut out: Vec<NodeGroup> = Vec::new();
    for g in groups {
        if g.keys.is_empty() {
            continue;
        }
        if let Some(other) = out.iter().find(|o| o.table == g.table) {
            if other.keys.key_type() != g.keys.key_type() {
                return Err(invalid!("vertex table {:?} has keys of two types", g.table));
            }
        }
        match out.last_mut() {
            Some(last) if last.table == g.table => last.keys.extend(&g.keys)?,
            _ => out.push(g.clone()),
        }
    }
    Ok(out)
}

/// Write the groups' key columns; the groups' metadata.
fn write_groups(
    asm: &mut Assembler,
    groups: &[NodeGroup],
    node_start: u32,
    opts: &WriteOptions,
) -> Result<(Vec<GroupMeta>, u32)> {
    let mut metas = Vec::new();
    let mut first = u64::from(node_start);
    for g in groups {
        let count = g.keys.len() as u64;
        if first + count > u64::from(u32::MAX) {
            return Err(invalid!("more than {} nodes", u32::MAX));
        }
        let keys = match &g.keys {
            Keys::Int(v) => KeyStore::Fixed(asm.add(
                TAG_KCOL,
                v.iter().flat_map(|k| k.to_le_bytes()).collect(),
                count,
                8,
                Place::Data,
            )),
            Keys::Bytes { .. } => {
                let mut w = PagedWriter::new(opts.key_page_size, false, opts.dir_chunk);
                for i in 0..g.keys.len() {
                    let KeyRef::Bytes(b) = g.keys.get(i) else {
                        unreachable!("a bytes column")
                    };
                    w.push(first as u32 + i as u32, b, 1)?;
                }
                KeyStore::Paged(asm.add_paged(w.finish()?, opts.dir_chunk))
            }
        };
        metas.push(GroupMeta {
            table: g.table.clone(),
            first: first as u32,
            count: count as u32,
            key_type: g.keys.key_type(),
            keys,
        });
        first += count;
    }
    Ok((metas, (first - u64::from(node_start)) as u32))
}

/// Write one key index a table over the live nodes of `groups`.
fn write_key_indexes(
    asm: &mut Assembler,
    groups: &[NodeGroup],
    node_start: u32,
    dead: &[u32],
    opts: &WriteOptions,
) -> Result<Vec<KeyIndexMeta>> {
    let mut tables: Vec<(&str, KeyType)> = Vec::new();
    for g in groups {
        if !tables.iter().any(|(t, _)| *t == g.table) {
            tables.push((&g.table, g.keys.key_type()));
        }
    }
    let mut out = Vec::new();
    for (table, key_type) in tables {
        let mut first = node_start;
        let mut pairs: Vec<(KeyRef<'_>, u32)> = Vec::new();
        for g in groups {
            if g.table == table {
                for i in 0..g.keys.len() {
                    let node = first + i as u32;
                    if dead.binary_search(&node).is_err() {
                        pairs.push((g.keys.get(i), node));
                    }
                }
            }
            first += g.keys.len() as u32;
        }
        let idx = build_key_index(pairs.into_iter(), opts.bucket_records)
            .map_err(|e| invalid!("vertex table {table:?}: {e}"))?;
        let records = asm.add(
            TAG_KREC,
            idx.records,
            idx.n_records,
            RECORD_LEN as u32,
            Place::Data,
        );
        let buckets = asm.add(
            TAG_KBKT,
            idx.buckets,
            idx.n_buckets + 1,
            4,
            Place::Directory,
        );
        out.push(KeyIndexMeta {
            table: table.to_string(),
            key_type,
            records,
            buckets,
        });
    }
    Ok(out)
}

fn check_dead(dead: &[u32], limit: u32) -> Result<()> {
    if dead.windows(2).any(|w| w[0] >= w[1]) || dead.last().is_some_and(|&d| d >= limit) {
        return Err(invalid!(
            "dead nodes must be ascending, each once, below {limit}"
        ));
    }
    Ok(())
}

fn add_dead(asm: &mut Assembler, dead: &[u32]) -> Option<u32> {
    (!dead.is_empty()).then(|| {
        asm.add(
            TAG_DEAD,
            dead.iter().flat_map(|d| d.to_le_bytes()).collect(),
            dead.len() as u64,
            4,
            Place::Prelude,
        )
    })
}

/// The dense adjacency of `adj` over the nodes of `table`'s groups.
fn write_dense_adjacency(
    asm: &mut Assembler,
    adj: &dyn Neighbors,
    groups: &[GroupMeta],
    table: &str,
    n_nodes: u32,
    opts: &WriteOptions,
) -> Result<AdjMeta> {
    if adj.n_nodes() != n_nodes {
        return Err(invalid!(
            "an adjacency over {} nodes for a graph of {n_nodes}",
            adj.n_nodes()
        ));
    }
    let mut w = PagedWriter::new(opts.page_size, false, opts.dir_chunk);
    let mut neighbours = Vec::new();
    let mut bytes = Vec::new();
    for g in groups.iter().filter(|g| g.table == table) {
        for v in g.first..g.first + g.count {
            neighbours.clear();
            bytes.clear();
            adj.neighbors(v, &mut neighbours)?;
            if neighbours.windows(2).any(|w| w[0] > w[1])
                || neighbours.last().is_some_and(|&t| t >= n_nodes)
            {
                return Err(invalid!(
                    "node {v}'s neighbours are not ascending ids below {n_nodes}"
                ));
            }
            encode_segment(&neighbours, &mut bytes);
            w.push(v, &bytes, neighbours.len() as u64)?;
        }
    }
    let p = w.finish()?;
    let edges = p.n_items;
    Ok(AdjMeta {
        paged: asm.add_paged(p, opts.dir_chunk),
        edges,
    })
}

/// The sparse adjacency of the `(node, neighbour)` pairs.
fn write_sparse_adjacency(
    asm: &mut Assembler,
    mut pairs: Vec<(u32, u32)>,
    opts: &WriteOptions,
) -> Result<AdjMeta> {
    pairs.sort_unstable();
    let mut w = PagedWriter::new(opts.page_size, true, opts.dir_chunk);
    let mut bytes = Vec::new();
    let mut neighbours = Vec::new();
    let mut i = 0;
    while i < pairs.len() {
        let node = pairs[i].0;
        neighbours.clear();
        bytes.clear();
        while i < pairs.len() && pairs[i].0 == node {
            neighbours.push(pairs[i].1);
            i += 1;
        }
        encode_segment(&neighbours, &mut bytes);
        w.push(node, &bytes, neighbours.len() as u64)?;
    }
    let p = w.finish()?;
    let edges = p.n_items;
    Ok(AdjMeta {
        paged: asm.add_paged(p, opts.dir_chunk),
        edges,
    })
}

fn writer_name() -> String {
    format!("ursa-format {}", env!("CARGO_PKG_VERSION"))
}

/// Write a base segment: the bytes of the file.
pub fn write_base(input: &BaseInput<'_>, opts: &WriteOptions) -> Result<Vec<u8>> {
    let groups = merge_groups(&input.groups)?;
    let mut asm = Assembler::default();
    // Section 0 is the metadata; its bytes are set at the end.
    let meta_at = asm.add(TAG_META, Vec::new(), 0, 0, Place::Prelude);
    let (group_metas, n_nodes) = write_groups(&mut asm, &groups, 0, opts)?;
    check_dead(&input.dead, n_nodes)?;
    let dead = add_dead(&mut asm, &input.dead);
    let key_indexes = write_key_indexes(&mut asm, &groups, 0, &input.dead, opts)?;

    let mut edge_tables = Vec::new();
    for e in &input.edge_tables {
        if edge_tables.iter().any(|o: &EdgeTableMeta| o.name == e.name) {
            return Err(invalid!("edge table {:?} is given twice", e.name));
        }
        let out = write_dense_adjacency(&mut asm, e.out, &group_metas, &e.source, n_nodes, opts)?;
        let in_ = match e.in_ {
            Some(adj) => {
                let a = write_dense_adjacency(
                    &mut asm,
                    adj,
                    &group_metas,
                    &e.destination,
                    n_nodes,
                    opts,
                )?;
                if a.edges != out.edges {
                    return Err(invalid!(
                        "edge table {:?}: {} edges out and {} in",
                        e.name,
                        out.edges,
                        a.edges
                    ));
                }
                Some(a)
            }
            None => None,
        };
        let mut columns: Vec<ColumnMeta> = Vec::new();
        for c in &e.columns {
            if c.values.len() as u64 != out.edges {
                return Err(invalid!(
                    "edge column {:?} of {:?} has {} values for {} edges",
                    c.name,
                    e.name,
                    c.values.len(),
                    out.edges
                ));
            }
            if c.topk != 0 {
                return Err(invalid!("edge column {:?} asks for a top-k list", c.name));
            }
            if columns.iter().any(|o| o.name == c.name) {
                return Err(invalid!("edge column {:?} is given twice", c.name));
            }
            let ty = c.values.col_type();
            let section = asm.add(
                TAG_ECOL,
                c.values.encode(),
                out.edges,
                ty.width(),
                Place::Data,
            );
            columns.push(ColumnMeta {
                name: c.name.clone(),
                ty,
                section,
                topk: None,
            });
        }
        edge_tables.push(EdgeTableMeta {
            name: e.name.clone(),
            source: e.source.clone(),
            destination: e.destination.clone(),
            out: Some(out),
            in_,
            del_out: None,
            del_in: None,
            columns,
        });
    }

    let mut columns = Vec::new();
    for c in &input.columns {
        if c.values.len() != n_nodes as usize {
            return Err(invalid!(
                "column {:?} has {} values for {n_nodes} nodes",
                c.name,
                c.values.len()
            ));
        }
        if columns.iter().any(|o: &ColumnMeta| o.name == c.name) {
            return Err(invalid!("column {:?} is given twice", c.name));
        }
        let ty = c.values.col_type();
        let section = asm.add(
            TAG_NCOL,
            c.values.encode(),
            u64::from(n_nodes),
            ty.width(),
            Place::Data,
        );
        let topk = (c.topk > 0).then(|| {
            let mut top: Vec<(f64, u32)> = (0..n_nodes)
                .filter(|v| input.dead.binary_search(v).is_err())
                .map(|v| (c.values.get_f64(v as usize), v))
                .collect();
            // Highest first; equal values by node id.
            top.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
            top.truncate(c.topk as usize);
            let bytes: Vec<u8> = top
                .iter()
                .flat_map(|(x, v)| v.to_le_bytes().into_iter().chain(x.to_le_bytes()))
                .collect();
            asm.add(
                TAG_TOPK,
                bytes,
                top.len() as u64,
                TOPK_ENTRY_LEN as u32,
                Place::Prelude,
            )
        });
        columns.push(ColumnMeta {
            name: c.name.clone(),
            ty,
            section,
            topk,
        });
    }

    let meta = Meta {
        kind: SegmentKind::Base,
        epoch: opts.epoch,
        node_start: 0,
        node_count: n_nodes,
        page_size: opts.page_size,
        order: opts.order.clone(),
        hot_nodes: opts.hot_nodes.min(n_nodes),
        groups: group_metas,
        key_indexes,
        edge_tables,
        columns,
        dead,
        writer: opts.writer.clone().unwrap_or_else(writer_name),
        properties: opts.properties.clone(),
    };
    asm.sections[meta_at as usize].bytes = meta.encode();
    asm.finish(opts.prelude_budget)
}

/// Write a delta segment: the bytes of the file.
///
/// The delta's own new nodes may be endpoints of its edges. Whether its
/// other ids exist, and whether a deleted edge is there to delete, is for
/// whoever builds the delta against a snapshot to know: a reader applies
/// the delta as written (see [`crate::table`]).
pub fn write_delta(input: &DeltaInput, opts: &WriteOptions) -> Result<Vec<u8>> {
    let groups = merge_groups(&input.groups)?;
    let mut asm = Assembler::default();
    let meta_at = asm.add(TAG_META, Vec::new(), 0, 0, Place::Prelude);
    let (group_metas, n_new) = write_groups(&mut asm, &groups, input.node_start, opts)?;
    let limit = u64::from(input.node_start) + u64::from(n_new);
    if limit > u64::from(u32::MAX) {
        return Err(invalid!("more than {} nodes", u32::MAX));
    }
    check_dead(&input.dead, limit as u32)?;
    let dead = add_dead(&mut asm, &input.dead);
    let key_indexes = write_key_indexes(&mut asm, &groups, input.node_start, &input.dead, opts)?;

    let mut edge_tables = Vec::new();
    for e in &input.edge_tables {
        if edge_tables.iter().any(|o: &EdgeTableMeta| o.name == e.name) {
            return Err(invalid!("edge table {:?} is given twice", e.name));
        }
        if let Some(&(s, d)) = e
            .add
            .iter()
            .chain(&e.del)
            .find(|&&(s, d)| u64::from(s) >= limit || u64::from(d) >= limit)
        {
            return Err(invalid!(
                "edge {s} -> {d} of {:?} names a node outside 0..{limit}",
                e.name
            ));
        }
        let flip = |pairs: &[(u32, u32)]| pairs.iter().map(|&(s, d)| (d, s)).collect::<Vec<_>>();
        edge_tables.push(EdgeTableMeta {
            name: e.name.clone(),
            source: e.source.clone(),
            destination: e.destination.clone(),
            out: Some(write_sparse_adjacency(&mut asm, e.add.clone(), opts)?),
            in_: Some(write_sparse_adjacency(&mut asm, flip(&e.add), opts)?),
            del_out: Some(write_sparse_adjacency(&mut asm, e.del.clone(), opts)?),
            del_in: Some(write_sparse_adjacency(&mut asm, flip(&e.del), opts)?),
            columns: Vec::new(),
        });
    }

    let meta = Meta {
        kind: SegmentKind::Delta,
        epoch: opts.epoch,
        node_start: input.node_start,
        node_count: n_new,
        page_size: opts.page_size,
        order: "given".into(),
        hot_nodes: 0,
        groups: group_metas,
        key_indexes,
        edge_tables,
        columns: Vec::new(),
        dead,
        writer: opts.writer.clone().unwrap_or_else(writer_name),
        properties: opts.properties.clone(),
    };
    asm.sections[meta_at as usize].bytes = meta.encode();
    asm.finish(opts.prelude_budget)
}
