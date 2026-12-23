//! Reading one segment file.
//!
//! [`Segment::open`] reads the prelude (one request when the caller knows
//! its length, as a table's manifest does; at most two otherwise) and checks
//! everything it says against the file. Every other method is a read
//! operation in the style of [`crate::io`]: a function of the bytes cached
//! so far that reports [`Step::Pending`] after noting what it misses.
//!
//! Nothing here trusts the file: every offset, count and id read from it is
//! checked before it is used, so a damaged or hostile file is an error,
//! never a panic or an unbounded allocation.

use std::ops::Range;

use crate::error::{corrupt, invalid, Error, Result};
use crate::header::{
    crc32, u32_at, u64_at, Header, Section, Tag, FOOTER_LEN, TAG_DEAD, TAG_ECOL, TAG_KBKT,
    TAG_KCOL, TAG_KREC, TAG_META, TAG_NCOL, TAG_PAGE, TAG_PDIR, TAG_PROOT, TAG_TOPK,
};
use crate::io::{ready, Buf, Ctx, FileId, Session, Step};
use crate::keys::{bucket_entry_range, bucket_records_range, candidates, Key, KeyRef, KeyType};
use crate::meta::{AdjMeta, ColType, ColumnMeta, KeyStore, Meta, PagedMeta, SegmentKind};
use crate::paged::{Page, Paged, PagedLayout};
use crate::varint;
use crate::writer::TOPK_ENTRY_LEN;

/// The block a read of one slot of a fixed-width column fetches: slots near
/// each other share a request, and a later read of a neighbour is a hit.
const COLUMN_BLOCK: u64 = 4 << 10;

/// How to open a segment.
#[derive(Debug, Clone, Copy)]
pub struct OpenOptions {
    /// The bytes to ask for first when the prelude's length is not known.
    pub first_read: u64,
    /// Fetch the page directories that follow the prelude too, so that no
    /// later read pays a round for a directory chunk.
    pub full: bool,
    /// The prelude and open lengths, if the caller knows them (a manifest
    /// records them): the open is then exactly one request.
    pub lengths: Option<(u32, u32)>,
}

impl Default for OpenOptions {
    fn default() -> Self {
        OpenOptions {
            first_read: 64 << 10,
            full: false,
            lengths: None,
        }
    }
}

/// Which of an edge table's adjacencies to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AdjKind {
    /// Out-neighbours (a delta's added out-edges).
    Out,
    /// In-neighbours (a delta's added in-edges).
    In,
    /// A delta's deleted out-edges.
    DelOut,
    /// A delta's deleted in-edges.
    DelIn,
}

#[derive(Debug, Clone)]
enum GroupKeys {
    Fixed(Section),
    Paged(Paged),
}

#[derive(Debug, Clone)]
struct Group {
    table: String,
    first: u32,
    count: u32,
    keys: GroupKeys,
}

#[derive(Debug, Clone)]
struct KeyIndex {
    table: String,
    key_type: KeyType,
    records: Section,
    buckets: Section,
}

#[derive(Debug, Clone)]
struct Adj {
    paged: Paged,
    edges: u64,
}

#[derive(Debug, Clone)]
struct EdgeTableRt {
    name: String,
    out: Option<Adj>,
    in_: Option<Adj>,
    del_out: Option<Adj>,
    del_in: Option<Adj>,
    /// Edge columns, in out-adjacency slot order.
    columns: Vec<ColumnRt>,
}

#[derive(Debug, Clone)]
struct ColumnRt {
    meta: ColumnMeta,
    section: Section,
    topk: Vec<(u32, f64)>,
}

/// An open segment file.
#[derive(Debug, Clone)]
pub struct Segment {
    file: FileId,
    header: Header,
    sections: Vec<Section>,
    meta: Meta,
    groups: Vec<Group>,
    key_indexes: Vec<KeyIndex>,
    edge_tables: Vec<EdgeTableRt>,
    columns: Vec<ColumnRt>,
    dead: Vec<u32>,
}

/// The bytes of section `s` out of the prelude, checked against its CRC.
fn prelude_section<'a>(prelude: &'a [u8], s: &Section, what: &str) -> Result<&'a [u8]> {
    // Compared as `u64`: on a 32-bit target (wasm32) a cast to `usize`
    // first would wrap a large offset back into the prelude.
    let end = s.offset.saturating_add(s.len);
    if end > prelude.len() as u64 {
        return Err(corrupt!("{what} is not in the prelude"));
    }
    let bytes = &prelude[s.offset as usize..end as usize];
    if crc32(bytes) != s.crc {
        return Err(corrupt!("the checksum of {what} does not match"));
    }
    Ok(bytes)
}

impl Segment {
    /// Open the segment that is `file` of the session.
    pub fn open(ctx: &Ctx<'_>, file: FileId, opts: &OpenOptions) -> Result<Step<Segment>> {
        let want = match opts.lengths {
            Some((prelude, open)) => u64::from(if opts.full { open } else { prelude }),
            None => opts.first_read,
        };
        // The lengths may come from an untrusted manifest: never ask for
        // more than the prelude limit before the header has been checked.
        let want = want
            .min(ctx.limits().max_prelude)
            .max(u64::from(crate::header::HEADER_LEN));
        let head = ready!(ctx.prefix(file, want)?);
        let header = Header::decode(&head)?;
        if u64::from(header.open_len) > ctx.limits().max_prelude {
            return Err(Error::Limit(format!(
                "a prelude of {} bytes (the limit is {})",
                header.open_len,
                ctx.limits().max_prelude
            )));
        }
        let need = u64::from(if opts.full {
            header.open_len
        } else {
            header.prelude_len
        });
        let prelude = if head.len() as u64 >= need {
            head.slice(0..need as usize)
        } else {
            // The first read fell short: fetch the rest, and read the two
            // as one.
            ready!(ctx.get(file, head.len() as u64..need)?);
            ready!(ctx.get(file, 0..need)?)
        };
        let segment = Self::from_prelude(file, header, &prelude)?;
        // What the open read stays for the session, in however many
        // extents it arrived.
        ctx.pin(file, 0..need)?;
        Ok(Step::Ready(segment))
    }

    /// Build the segment from its header and the first bytes of its file,
    /// which hold at least the prelude.
    fn from_prelude(file: FileId, header: Header, prelude: &Buf) -> Result<Segment> {
        let sections = header.decode_directory(prelude)?;
        let in_prelude = |s: &Section| s.offset + s.len <= u64::from(header.prelude_len);
        let meta_section = sections
            .iter()
            .find(|s| s.tag == TAG_META)
            .ok_or_else(|| corrupt!("the file has no metadata section"))?;
        if !in_prelude(meta_section) {
            return Err(corrupt!("the metadata is not in the prelude"));
        }
        let meta = Meta::decode(prelude_section(prelude, meta_section, "the metadata")?)?;

        // A section by its index, checked to be what the metadata says.
        let section = |index: u32, tag: Tag, width: u32, what: &str| -> Result<Section> {
            let s = sections
                .get(index as usize)
                .ok_or_else(|| corrupt!("{what} names section {index}, which does not exist"))?;
            if s.tag != tag || s.width != width {
                return Err(corrupt!(
                    "{what} names section {index}, which is not a {:?} section",
                    String::from_utf8_lossy(&tag)
                ));
            }
            Ok(*s)
        };
        let paged = |p: &PagedMeta, what: &str| -> Result<Paged> {
            let pages = section(p.pages, TAG_PAGE, 0, what)?;
            let dir = section(p.dir, TAG_PDIR, 8, what)?;
            let root = section(p.root, TAG_PROOT, 16, what)?;
            if !in_prelude(&root) {
                return Err(corrupt!("the root of {what} is not in the prelude"));
            }
            Paged::new(
                file,
                PagedLayout {
                    pages: (pages.offset, pages.len),
                    dir: (dir.offset, dir.len),
                    n_pages: pages.count,
                    dir_chunk: p.dir_chunk,
                },
                prelude_section(prelude, &root, what)?,
            )
        };

        let nodes_end = u64::from(meta.node_start) + u64::from(meta.node_count);
        if nodes_end > u64::from(u32::MAX) {
            return Err(corrupt!("more nodes than ids"));
        }
        if meta.kind == SegmentKind::Base && meta.node_start != 0 {
            return Err(corrupt!("a base whose nodes do not start at 0"));
        }

        let mut groups = Vec::with_capacity(meta.groups.len());
        let mut next = u64::from(meta.node_start);
        for g in &meta.groups {
            if u64::from(g.first) != next || g.count == 0 {
                return Err(corrupt!("the node groups do not follow one another"));
            }
            next += u64::from(g.count);
            let keys = match &g.keys {
                KeyStore::Fixed(s) => {
                    let s = section(*s, TAG_KCOL, 8, "a key column")?;
                    if s.count != u64::from(g.count) {
                        return Err(corrupt!("a key column of the wrong length"));
                    }
                    GroupKeys::Fixed(s)
                }
                KeyStore::Paged(p) => GroupKeys::Paged(paged(p, "a key column")?),
            };
            groups.push(Group {
                table: g.table.clone(),
                first: g.first,
                count: g.count,
                keys,
            });
        }
        if next != nodes_end {
            return Err(corrupt!("the node groups do not add up to the node count"));
        }

        let mut key_indexes = Vec::with_capacity(meta.key_indexes.len());
        for k in &meta.key_indexes {
            let records = section(k.records, TAG_KREC, 12, "a key index")?;
            let buckets = section(k.buckets, TAG_KBKT, 4, "a key index")?;
            if buckets.count < 2 {
                return Err(corrupt!("a key index with no buckets"));
            }
            key_indexes.push(KeyIndex {
                table: k.table.clone(),
                key_type: k.key_type,
                records,
                buckets,
            });
        }

        let adj = |a: &Option<AdjMeta>, what: &str| -> Result<Option<Adj>> {
            a.as_ref()
                .map(|a| {
                    Ok(Adj {
                        paged: paged(&a.paged, what)?,
                        edges: a.edges,
                    })
                })
                .transpose()
        };
        let mut edge_tables = Vec::with_capacity(meta.edge_tables.len());
        for e in &meta.edge_tables {
            let out = adj(&e.out, "an out-adjacency")?;
            let mut columns = Vec::with_capacity(e.columns.len());
            for c in &e.columns {
                let s = section(c.section, TAG_ECOL, c.ty.width(), "an edge column")?;
                let edges = out.as_ref().map_or(0, |a| a.edges);
                if s.count != edges || c.topk.is_some() {
                    return Err(corrupt!(
                        "edge column {:?} of {:?} does not fit its edges",
                        c.name,
                        e.name
                    ));
                }
                columns.push(ColumnRt {
                    meta: c.clone(),
                    section: s,
                    topk: Vec::new(),
                });
            }
            edge_tables.push(EdgeTableRt {
                name: e.name.clone(),
                out,
                in_: adj(&e.in_, "an in-adjacency")?,
                del_out: adj(&e.del_out, "a deleted out-adjacency")?,
                del_in: adj(&e.del_in, "a deleted in-adjacency")?,
                columns,
            });
        }

        let mut columns = Vec::with_capacity(meta.columns.len());
        for c in &meta.columns {
            let s = section(c.section, TAG_NCOL, c.ty.width(), "a node column")?;
            if s.count != nodes_end {
                return Err(corrupt!("node column {:?} has the wrong length", c.name));
            }
            let mut topk = Vec::new();
            if let Some(t) = c.topk {
                let t = section(t, TAG_TOPK, TOPK_ENTRY_LEN as u32, "a top-k list")?;
                let bytes = prelude_section(prelude, &t, "a top-k list")?;
                for e in bytes.chunks_exact(TOPK_ENTRY_LEN as usize) {
                    let node = u32_at(e, 0);
                    if u64::from(node) >= nodes_end {
                        return Err(corrupt!("a top-k list names node {node}"));
                    }
                    topk.push((node, f64::from_bits(u64_at(e, 4))));
                }
            }
            columns.push(ColumnRt {
                meta: c.clone(),
                section: s,
                topk,
            });
        }

        let mut dead = Vec::new();
        if let Some(d) = meta.dead {
            let d = section(d, TAG_DEAD, 4, "the dead nodes")?;
            let bytes = prelude_section(prelude, &d, "the dead nodes")?;
            dead = bytes.chunks_exact(4).map(|c| u32_at(c, 0)).collect();
            if dead.windows(2).any(|w| w[0] >= w[1])
                || dead.last().is_some_and(|&v| u64::from(v) >= nodes_end)
            {
                return Err(corrupt!("the dead nodes are not ascending node ids"));
            }
        }

        Ok(Segment {
            file,
            header,
            sections,
            meta,
            groups,
            key_indexes,
            edge_tables,
            columns,
            dead,
        })
    }

    /// The file's header.
    pub fn header(&self) -> &Header {
        &self.header
    }

    /// The file's section directory.
    pub fn sections(&self) -> &[Section] {
        &self.sections
    }

    /// The segment's metadata.
    pub fn meta(&self) -> &Meta {
        &self.meta
    }

    /// The session file this segment is.
    pub fn file(&self) -> FileId {
        self.file
    }

    /// One past the last node id this segment knows: its `node_start` plus
    /// its `node_count`.
    pub fn nodes_end(&self) -> u32 {
        self.meta.node_start + self.meta.node_count
    }

    /// The dead node ids, ascending.
    pub fn dead(&self) -> &[u32] {
        &self.dead
    }

    /// The index of the edge table `name`.
    pub fn edge_table(&self, name: &str) -> Option<usize> {
        self.edge_tables.iter().position(|e| e.name == name)
    }

    /// The vertex table `node` belongs to, if this segment introduced it.
    pub fn table_of(&self, node: u32) -> Option<&str> {
        self.group_of(node).map(|g| g.table.as_str())
    }

    fn group_of(&self, node: u32) -> Option<&Group> {
        let i = self.groups.partition_point(|g| g.first <= node);
        let g = self.groups.get(i.checked_sub(1)?)?;
        (node - g.first < g.count).then_some(g)
    }

    fn adj(&self, table: usize, kind: AdjKind) -> Result<Option<&Adj>> {
        let e = self
            .edge_tables
            .get(table)
            .ok_or_else(|| invalid!("no edge table {table}"))?;
        Ok(match kind {
            AdjKind::Out => e.out.as_ref(),
            AdjKind::In => e.in_.as_ref(),
            AdjKind::DelOut => e.del_out.as_ref(),
            AdjKind::DelIn => e.del_in.as_ref(),
        })
    }

    /// The number of edges in an adjacency (0 if the segment has none of
    /// that kind).
    pub fn n_edges(&self, table: usize, kind: AdjKind) -> Result<u64> {
        Ok(self.adj(table, kind)?.map_or(0, |a| a.edges))
    }

    /// Whether the segment stores this adjacency.
    pub fn has_adjacency(&self, table: usize, kind: AdjKind) -> bool {
        matches!(self.adj(table, kind), Ok(Some(_)))
    }

    /// Append `v`'s neighbours in the adjacency `kind` of edge table
    /// `table` to `out`. A node the adjacency has nothing for has none.
    pub fn neighbors(
        &self,
        ctx: &Ctx<'_>,
        table: usize,
        kind: AdjKind,
        v: u32,
        out: &mut Vec<u32>,
    ) -> Result<Step<()>> {
        let Some(adj) = self.adj(table, kind)? else {
            return Ok(Step::Ready(()));
        };
        let limit = u64::from(self.nodes_end());
        adj.paged.with_node(ctx, v, |hit| match hit {
            Some((page, i)) => varint::decode_segment(page.body(i)?, limit, out),
            None => Ok(()),
        })
    }

    /// The edge slots of `v` in an adjacency: where its edges are in the
    /// adjacency's order, which is the order of an edge column.
    pub fn edge_slots(
        &self,
        ctx: &Ctx<'_>,
        table: usize,
        kind: AdjKind,
        v: u32,
    ) -> Result<Step<Option<Range<u64>>>> {
        let Some(adj) = self.adj(table, kind)? else {
            return Ok(Step::Ready(None));
        };
        adj.paged.with_node(ctx, v, |hit| match hit {
            Some((page, i)) => {
                let mut before = 0u64;
                for j in 0..i {
                    before += varint::count(page.body(j)?);
                }
                let start = page.first_slot() + before;
                Ok(Some(start..start + varint::count(page.body(i)?)))
            }
            None => Ok(None),
        })
    }

    /// Read every node's neighbours in an adjacency, front to back, in
    /// requests of about `window` bytes.
    pub fn scan(
        &self,
        session: &Session,
        table: usize,
        kind: AdjKind,
        window: u64,
        mut f: impl FnMut(u32, &[u32]) -> Result<()>,
    ) -> Result<()> {
        let Some(adj) = self.adj(table, kind)? else {
            return Ok(());
        };
        let limit = u64::from(self.nodes_end());
        let mut buf = Vec::new();
        adj.paged.scan(session, window, |page: &Page<'_>| {
            for i in 0..page.count() {
                buf.clear();
                varint::decode_segment(page.body(i)?, limit, &mut buf)?;
                f(page.node(i), &buf)?;
            }
            Ok(())
        })
    }

    /// One slot of a fixed-width section: `width` bytes at element `index`.
    /// Fetches the aligned block around it.
    fn slot(&self, ctx: &Ctx<'_>, s: &Section, index: u64, width: u64) -> Result<Option<Buf>> {
        self.slots(ctx, s, index..index + 1, width)
    }

    /// The bytes of slots `slots` of a fixed-width section, fetched in the
    /// whole column blocks around them.
    fn slots(
        &self,
        ctx: &Ctx<'_>,
        s: &Section,
        slots: Range<u64>,
        width: u64,
    ) -> Result<Option<Buf>> {
        let at = s.offset + slots.start * width;
        let to = s.offset + slots.end * width;
        if let Some(b) = ctx.peek(self.file, at..to)? {
            return Ok(Some(b));
        }
        let start = (at / COLUMN_BLOCK * COLUMN_BLOCK).max(s.offset);
        let end = (to.div_ceil(COLUMN_BLOCK) * COLUMN_BLOCK).min(s.offset + s.len);
        Ok(ctx
            .get(self.file, start..end)?
            .map(|b| b.slice((at - start) as usize..(to - start) as usize)))
    }

    /// The nodes `key` of vertex table `table` may be: for an integer key
    /// its node exactly, for a byte-string key every node whose key has the
    /// same hash (confirm with [`Segment::key_is`]). Dead nodes are not in
    /// a key index.
    pub fn candidates(
        &self,
        ctx: &Ctx<'_>,
        table: &str,
        key: KeyRef<'_>,
    ) -> Result<Step<Vec<u32>>> {
        let Some(idx) = self.key_indexes.iter().find(|k| k.table == table) else {
            return Ok(Step::Ready(Vec::new()));
        };
        if idx.key_type != key.key_type() {
            return Err(invalid!(
                "vertex table {table:?} has {} keys",
                idx.key_type.name()
            ));
        }
        let n_buckets = idx.buckets.count - 1;
        let e = bucket_entry_range(key, n_buckets);
        let entry = ready!(ctx.get(
            self.file,
            idx.buckets.offset + e.start..idx.buckets.offset + e.end
        )?);
        let r = bucket_records_range(&entry, idx.records.count)?;
        if r.end - r.start > ctx.limits().max_page {
            return Err(Error::Limit(format!(
                "a key bucket of {} bytes",
                r.end - r.start
            )));
        }
        let bucket = ready!(ctx.get(
            self.file,
            idx.records.offset + r.start..idx.records.offset + r.end
        )?);
        let mut out = Vec::new();
        candidates(&bucket, key, &mut out);
        if let Some(&bad) = out
            .iter()
            .find(|&&v| v < self.meta.node_start || v >= self.nodes_end())
        {
            return Err(corrupt!("a key index names node {bad}"));
        }
        Ok(Step::Ready(out))
    }

    /// Run `f` on `node`'s key, or on `None` if this segment did not
    /// introduce the node.
    pub fn with_key<T>(
        &self,
        ctx: &Ctx<'_>,
        node: u32,
        f: impl FnOnce(Option<KeyRef<'_>>) -> T,
    ) -> Result<Step<T>> {
        let Some(g) = self.group_of(node) else {
            return Ok(Step::Ready(f(None)));
        };
        match &g.keys {
            GroupKeys::Fixed(s) => {
                if g.first == 0 {
                    // The hot nodes' keys, with the first read that misses.
                    let hot = u64::from(self.meta.hot_nodes.min(g.count)) * 8;
                    ctx.hint(self.file, s.offset..s.offset + hot)?;
                }
                let b = ready!(self.slot(ctx, s, u64::from(node - g.first), 8)?);
                Ok(Step::Ready(f(Some(KeyRef::Int(u64_at(&b, 0) as i64)))))
            }
            GroupKeys::Paged(p) => p.with_node(ctx, node, |hit| match hit {
                Some((page, i)) => Ok(f(Some(KeyRef::Bytes(page.body(i)?)))),
                None => Err(corrupt!("node {node} has no key")),
            }),
        }
    }

    /// Whether `node`'s key is `key`.
    pub fn key_is(&self, ctx: &Ctx<'_>, node: u32, key: KeyRef<'_>) -> Result<Step<bool>> {
        self.with_key(ctx, node, |k| k == Some(key))
    }

    /// The node of `key` in vertex table `table`, confirmed.
    pub fn lookup(&self, ctx: &Ctx<'_>, table: &str, key: KeyRef<'_>) -> Result<Step<Option<u32>>> {
        let cands = ready!(match self.candidates(ctx, table, key)? {
            Step::Ready(c) => Some(c),
            Step::Pending => None,
        });
        if matches!(key, KeyRef::Int(_)) {
            return Ok(Step::Ready(cands.first().copied()));
        }
        let mut found = None;
        let mut pending = false;
        for c in cands {
            match self.key_is(ctx, c, key)? {
                Step::Ready(true) => found = Some(c),
                Step::Ready(false) => {}
                Step::Pending => pending = true,
            }
        }
        if found.is_none() && pending {
            return Ok(Step::Pending);
        }
        Ok(Step::Ready(found))
    }

    /// The byte ranges a reader does well to fetch once and keep: the hot
    /// nodes' prefix of every node column and of the first group's key
    /// column, when the keys are fixed width.
    pub fn hot_ranges(&self) -> Vec<Range<u64>> {
        let hot = u64::from(self.meta.hot_nodes);
        let mut out = Vec::new();
        if hot == 0 {
            return out;
        }
        if let Some(Group {
            first: 0,
            count,
            keys: GroupKeys::Fixed(s),
            ..
        }) = self.groups.first()
        {
            out.push(s.offset..s.offset + hot.min(u64::from(*count)) * 8);
        }
        for c in &self.columns {
            let width = u64::from(c.meta.ty.width());
            out.push(c.section.offset..c.section.offset + hot.min(c.section.count) * width);
        }
        out
    }

    /// Fetch the [`Segment::hot_ranges`], in one round.
    pub fn prefetch_hot(&self, ctx: &Ctx<'_>) -> Result<Step<()>> {
        let mut pending = false;
        for r in self.hot_ranges() {
            pending |= ctx.get(self.file, r)?.is_none();
        }
        Ok(if pending {
            Step::Pending
        } else {
            Step::Ready(())
        })
    }

    /// The index of edge column `name` of edge table `table`.
    pub fn edge_column(&self, table: usize, name: &str) -> Option<usize> {
        self.edge_tables
            .get(table)?
            .columns
            .iter()
            .position(|c| c.meta.name == name)
    }

    /// The edge columns of edge table `table`.
    pub fn edge_columns(&self, table: usize) -> impl Iterator<Item = &ColumnMeta> {
        self.edge_tables
            .get(table)
            .into_iter()
            .flat_map(|t| t.columns.iter().map(|c| &c.meta))
    }

    /// Append the values of edge column `column` of edge table `table` at
    /// out-adjacency slots `slots` (see [`Segment::edge_slots`]) to `out`, as
    /// `f64`s: one request for the blocks that hold them. Nothing is
    /// appended until all of them are in hand.
    pub fn edge_values(
        &self,
        ctx: &Ctx<'_>,
        table: usize,
        column: usize,
        slots: Range<u64>,
        out: &mut Vec<f64>,
    ) -> Result<Step<()>> {
        let c = self
            .edge_tables
            .get(table)
            .and_then(|t| t.columns.get(column))
            .ok_or_else(|| invalid!("no edge column {column} in edge table {table}"))?;
        if slots.start > slots.end || slots.end > c.section.count {
            return Err(invalid!(
                "slots {slots:?} are not in edge column {:?}",
                c.meta.name
            ));
        }
        if slots.is_empty() {
            return Ok(Step::Ready(()));
        }
        let width = u64::from(c.meta.ty.width());
        let b = ready!(self.slots(ctx, &c.section, slots.clone(), width)?);
        out.extend(
            b.chunks_exact(width as usize)
                .map(|v| decode_value(c.meta.ty, v)),
        );
        Ok(Step::Ready(()))
    }

    /// Append the values of node column `column` for nodes `nodes` to `out`,
    /// as `f64`s: one request for the blocks that hold them.
    pub fn values(
        &self,
        ctx: &Ctx<'_>,
        column: usize,
        nodes: Range<u32>,
        out: &mut Vec<f64>,
    ) -> Result<Step<()>> {
        let c = self
            .columns
            .get(column)
            .ok_or_else(|| invalid!("no column {column}"))?;
        let slots = u64::from(nodes.start)..u64::from(nodes.end);
        if slots.start > slots.end || slots.end > c.section.count {
            return Err(invalid!(
                "nodes {nodes:?} are not in column {:?}",
                c.meta.name
            ));
        }
        if slots.is_empty() {
            return Ok(Step::Ready(()));
        }
        let width = u64::from(c.meta.ty.width());
        let b = ready!(self.slots(ctx, &c.section, slots, width)?);
        out.extend(
            b.chunks_exact(width as usize)
                .map(|v| decode_value(c.meta.ty, v)),
        );
        Ok(Step::Ready(()))
    }

    /// The index of the node column `name`.
    pub fn column(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|c| c.meta.name == name)
    }

    /// The node columns' metadata.
    pub fn columns(&self) -> impl Iterator<Item = &ColumnMeta> {
        self.columns.iter().map(|c| &c.meta)
    }

    /// A column's top-k list: `(node, value)`, highest value first. Read
    /// with the prelude, so it costs no request.
    pub fn topk(&self, column: usize) -> Result<&[(u32, f64)]> {
        self.columns
            .get(column)
            .map(|c| c.topk.as_slice())
            .ok_or_else(|| invalid!("no column {column}"))
    }

    /// Node `node`'s value in a column, as an `f64`.
    pub fn value(&self, ctx: &Ctx<'_>, column: usize, node: u32) -> Result<Step<f64>> {
        let c = self
            .columns
            .get(column)
            .ok_or_else(|| invalid!("no column {column}"))?;
        if u64::from(node) >= c.section.count {
            return Err(invalid!("node {node} is not in column {:?}", c.meta.name));
        }
        let width = u64::from(c.meta.ty.width());
        // The hot nodes are a prefix of every column: fetch it along with
        // the first read that misses.
        let hot = u64::from(self.meta.hot_nodes).min(c.section.count) * width;
        ctx.hint(self.file, c.section.offset..c.section.offset + hot)?;
        let b = ready!(self.slot(ctx, &c.section, u64::from(node), width)?);
        Ok(Step::Ready(decode_value(c.meta.ty, &b)))
    }

    /// Append the keys of `nodes` to `out`: one batch, one round.
    pub fn keys_of(&self, ctx: &Ctx<'_>, nodes: &[u32], out: &mut Vec<Key>) -> Result<Step<()>> {
        // Nothing is appended until every key is in hand, so that a caller
        // can run this again after a fetch with the same `out`.
        let mut keys = Vec::with_capacity(nodes.len());
        let mut pending = false;
        for &v in nodes {
            match self.with_key(ctx, v, |k| k.map(|k| k.to_owned()))? {
                Step::Ready(Some(k)) => keys.push(k),
                Step::Ready(None) => return Err(invalid!("node {v} is not in this segment")),
                Step::Pending => pending = true,
            }
        }
        if pending {
            return Ok(Step::Pending);
        }
        out.append(&mut keys);
        Ok(Step::Ready(()))
    }

    /// Read the whole file and check everything that has a checksum: the
    /// footer, every section's CRC, and every page of every paged section.
    pub fn verify_all(&self, session: &Session) -> Result<()> {
        let len = self.header.file_len;
        let foot =
            session.read_direct(self.file, std::slice::from_ref(&(len - FOOTER_LEN..len)))?;
        crate::header::check_footer(foot.first().map_or(&[][..], |b| &b[..]), &self.header)?;
        for s in &self.sections {
            let matches = if s.tag == TAG_PAGE {
                // Every page's own CRC, and the CRC of those CRCs.
                crate::paged::pages_crc(session, self.file, s.offset, s.len)? == s.crc
            } else {
                let got = session.read_direct(self.file, std::slice::from_ref(&s.range()))?;
                let bytes = got.first().map_or(&[][..], |b| &b[..]);
                bytes.len() as u64 == s.len && crc32(bytes) == s.crc
            };
            if !matches {
                return Err(corrupt!(
                    "the checksum of section {:?} at {} does not match",
                    String::from_utf8_lossy(&s.tag),
                    s.offset
                ));
            }
        }
        // Every byte that is in no section is padding, and padding is zero:
        // with the checksums above, that accounts for every byte of the file.
        let mut covered: Vec<Range<u64>> = self.sections.iter().map(Section::range).collect();
        covered.push(0..self.header.directory_range().end as u64);
        covered.push(len - FOOTER_LEN..len);
        covered.sort_by_key(|r| r.start);
        let mut at = 0u64;
        for r in covered {
            if r.start > at {
                let gap = session.read_direct(self.file, std::slice::from_ref(&(at..r.start)))?;
                if gap
                    .first()
                    .is_none_or(|g| g.len() as u64 != r.start - at || g.iter().any(|&b| b != 0))
                {
                    return Err(corrupt!("the padding at {at} is not zero"));
                }
            }
            at = at.max(r.end);
        }
        let limit = u64::from(self.nodes_end());
        let mut buf = Vec::new();
        for e in &self.edge_tables {
            for adj in [&e.out, &e.in_, &e.del_out, &e.del_in]
                .into_iter()
                .flatten()
            {
                let mut edges = 0u64;
                adj.paged.scan(session, 8 << 20, |page| {
                    if page.first_slot() != edges {
                        return Err(corrupt!("a page's first slot is not the edges before it"));
                    }
                    for i in 0..page.count() {
                        buf.clear();
                        varint::decode_segment(page.body(i)?, limit, &mut buf)?;
                        edges += buf.len() as u64;
                    }
                    Ok(())
                })?;
                if edges != adj.edges {
                    return Err(corrupt!(
                        "an adjacency of {edges} edges that says it has {}",
                        adj.edges
                    ));
                }
            }
        }
        Ok(())
    }
}

/// A fixed-width value of a column of type `ty`, as an `f64`.
fn decode_value(ty: ColType, b: &[u8]) -> f64 {
    match ty {
        ColType::U32 => f64::from(u32_at(b, 0)),
        ColType::U64 => u64_at(b, 0) as f64,
        ColType::I64 => u64_at(b, 0) as i64 as f64,
        ColType::F32 => f64::from(f32::from_bits(u32_at(b, 0))),
        ColType::F64 => f64::from_bits(u64_at(b, 0)),
    }
}
