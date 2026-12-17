//! Paged sections: a run of self-contained pages, each holding a variable
//! number of bytes for each of a run of nodes, found through a two-level
//! page directory.
//!
//! Adjacency (a node's neighbours) and string columns (a node's key) are
//! both paged sections; only what a node's bytes mean differs.
//!
//! **A page** holds the bytes of the nodes `first..first + count` (a *dense*
//! page), or of `count` listed nodes (a *sparse* page, for a delta segment,
//! whose nodes are scattered):
//!
//! ```text
//! offset  size  field
//!      0     4  first node
//!      4     4  node count (at least 1)
//!      8     8  first slot: how many items (edges) the section holds before
//!               this page
//!     16     1  flags: bit 0 wide (u32 offsets), bit 1 sparse
//!     17     3  zero
//!     20     4  body length
//!     24     …  sparse only: the nodes, u32 each, ascending
//!      …     …  offsets: count + 1 of them, u16 (u32 if wide), from 0 to the
//!               body length: where each node's bytes start in the body
//!      …     …  body
//!      …     …  zero padding, so that the page's length is a multiple of 8
//!   last     4  CRC-32 of every byte of the page before it
//! ```
//!
//! **The page directory** (`PDIR`) has 8 bytes a page, in page order: the
//! page's first node (`u32`) and its offset (`u32`), counted in units of 8
//! bytes from the offset of the first page of its *chunk*. A chunk is
//! `dir_chunk` consecutive pages (4,096 by default), so its entries are one
//! small range of the file that a reader can find by arithmetic.
//!
//! **The root** (`PROO`) has 16 bytes a chunk, plus a final entry: the
//! chunk's first node (`u32`), the CRC-32 of its directory entries (`u32`)
//! and the offset of its first page in the pages section (`u64`). The final
//! entry holds `u32::MAX`, zero and the length of the pages section.
//!
//! To find node `v`: binary-search the root for its chunk, the chunk's
//! entries for its page, and the page for the node. The root is always in
//! the file's prelude; a chunk is either there too or one request away, and
//! then cached.

use std::ops::Range;

use crate::error::{corrupt, invalid, Error, Result};
use crate::header::{align_up, crc32, u16_at, u32_at, u64_at};
use crate::io::{ready, Buf, Ctx, FileId, Session, Step};

/// A page's fixed header length.
pub const PAGE_HEADER_LEN: usize = 24;
/// The length of a page directory entry.
pub const DIR_ENTRY_LEN: u64 = 8;
/// The length of a root entry.
pub const ROOT_ENTRY_LEN: u64 = 16;
/// The pages a directory chunk covers, by default.
pub const DEFAULT_DIR_CHUNK: u32 = 4096;
/// The page size a writer aims for, by default: 32 KiB.
pub const DEFAULT_PAGE_SIZE: u32 = 32 << 10;

const FLAG_WIDE: u8 = 1;
const FLAG_SPARSE: u8 = 2;

/// The three sections of a built paged section.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PagedBytes {
    pub pages: Vec<u8>,
    pub dir: Vec<u8>,
    pub root: Vec<u8>,
    /// The CRC-32 of the pages' own CRC fields, in page order: the pages
    /// section's checksum in the section directory (see [`pages_crc`]).
    pub pages_crc: u32,
    pub n_pages: u64,
    /// Items (edges) pushed in all.
    pub n_items: u64,
}

/// Writes a paged section a node at a time, in ascending node order.
#[derive(Debug)]
pub struct PagedWriter {
    target: usize,
    sparse: bool,
    dir_chunk: u32,
    pages: Vec<u8>,
    /// Each page's first node and offset.
    dir: Vec<(u32, u64)>,
    // The page being filled.
    ids: Vec<u32>,
    ends: Vec<u32>,
    body: Vec<u8>,
    first_slot: u64,
    next_slot: u64,
    last: Option<u32>,
    /// Over every finished page's CRC field.
    crcs: crc32fast::Hasher,
}

impl PagedWriter {
    /// A writer of pages of about `page_size` bytes; `sparse` pages list
    /// their nodes.
    pub fn new(page_size: u32, sparse: bool, dir_chunk: u32) -> Self {
        PagedWriter {
            target: page_size.max(64) as usize,
            sparse,
            dir_chunk: dir_chunk.max(1),
            pages: Vec::new(),
            dir: Vec::new(),
            ids: Vec::new(),
            ends: Vec::new(),
            body: Vec::new(),
            first_slot: 0,
            next_slot: 0,
            last: None,
            crcs: crc32fast::Hasher::new(),
        }
    }

    /// The length of the page being filled if `extra` body bytes of one more
    /// node were added.
    fn len_with(&self, extra: usize) -> usize {
        let count = self.ids.len() + 1;
        let body = self.body.len() + extra;
        let width = if body > usize::from(u16::MAX) { 4 } else { 2 };
        let ids = if self.sparse { 4 * count } else { 0 };
        align_up(
            (PAGE_HEADER_LEN + ids + width * (count + 1) + body + 4) as u64,
            8,
        ) as usize
    }

    /// Add `node`'s bytes, which hold `items` items (an adjacency's edges).
    /// Nodes must come in ascending order. A dense writer starts a new page
    /// at a gap in the nodes; nodes it is never given have no bytes.
    pub fn push(&mut self, node: u32, bytes: &[u8], items: u64) -> Result<()> {
        if self.last.is_some_and(|l| node <= l) {
            return Err(invalid!("nodes must be pushed in ascending order"));
        }
        if bytes.len() > u32::MAX as usize - 64 {
            return Err(invalid!("a node's {} bytes do not fit a page", bytes.len()));
        }
        let gap = !self.sparse && self.last.is_some_and(|l| node != l + 1);
        if !self.ids.is_empty()
            && (gap
                || self.len_with(bytes.len()) > self.target
                || self.body.len() + bytes.len() > u32::MAX as usize - 64)
        {
            self.flush()?;
        }
        self.ids.push(node);
        self.body.extend_from_slice(bytes);
        self.ends.push(self.body.len() as u32);
        self.next_slot += items;
        self.last = Some(node);
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        if self.ids.is_empty() {
            return Ok(());
        }
        let start = self.pages.len();
        let wide = self.body.len() > usize::from(u16::MAX);
        let mut flags = 0u8;
        if wide {
            flags |= FLAG_WIDE;
        }
        if self.sparse {
            flags |= FLAG_SPARSE;
        }
        let p = &mut self.pages;
        p.extend_from_slice(&self.ids[0].to_le_bytes());
        p.extend_from_slice(&(self.ids.len() as u32).to_le_bytes());
        p.extend_from_slice(&self.first_slot.to_le_bytes());
        p.extend_from_slice(&[flags, 0, 0, 0]);
        p.extend_from_slice(&(self.body.len() as u32).to_le_bytes());
        if self.sparse {
            for id in &self.ids {
                p.extend_from_slice(&id.to_le_bytes());
            }
        }
        for off in std::iter::once(&0u32).chain(&self.ends) {
            if wide {
                p.extend_from_slice(&off.to_le_bytes());
            } else {
                p.extend_from_slice(&(*off as u16).to_le_bytes());
            }
        }
        p.extend_from_slice(&self.body);
        let padded = align_up((p.len() - start + 4) as u64, 8) as usize;
        p.resize(start + padded - 4, 0);
        let crc = crc32(&p[start..]);
        p.extend_from_slice(&crc.to_le_bytes());
        self.crcs.update(&crc.to_le_bytes());
        self.dir.push((self.ids[0], start as u64));
        self.ids.clear();
        self.ends.clear();
        self.body.clear();
        self.first_slot = self.next_slot;
        Ok(())
    }

    /// Finish: the pages, their directory and its root.
    pub fn finish(mut self) -> Result<PagedBytes> {
        self.flush()?;
        let chunk = self.dir_chunk as usize;
        let mut dir = Vec::with_capacity(self.dir.len() * DIR_ENTRY_LEN as usize);
        let mut root = Vec::new();
        for entries in self.dir.chunks(chunk) {
            let base = entries[0].1;
            let at = dir.len();
            for &(first, off) in entries {
                let rel = (off - base) / 8;
                let rel = u32::try_from(rel).map_err(|_| {
                    invalid!("a directory chunk spans more than 32 GiB of pages; use a smaller dir_chunk")
                })?;
                dir.extend_from_slice(&first.to_le_bytes());
                dir.extend_from_slice(&rel.to_le_bytes());
            }
            root.extend_from_slice(&entries[0].0.to_le_bytes());
            root.extend_from_slice(&crc32(&dir[at..]).to_le_bytes());
            root.extend_from_slice(&base.to_le_bytes());
        }
        root.extend_from_slice(&u32::MAX.to_le_bytes());
        root.extend_from_slice(&0u32.to_le_bytes());
        root.extend_from_slice(&(self.pages.len() as u64).to_le_bytes());
        Ok(PagedBytes {
            pages_crc: self.crcs.finalize(),
            n_pages: self.dir.len() as u64,
            n_items: self.next_slot,
            pages: self.pages,
            dir,
            root,
        })
    }
}

/// A parsed page: a checked view of its bytes.
#[derive(Debug, Clone, Copy)]
pub struct Page<'a> {
    bytes: &'a [u8],
    first: u32,
    count: u32,
    first_slot: u64,
    wide: bool,
    sparse: bool,
    offs_at: usize,
    body_at: usize,
    body_len: usize,
}

impl<'a> Page<'a> {
    /// Parse the page that is exactly `bytes`, checking that everything it
    /// says about itself fits in them. The checksum is checked apart, by
    /// [`Page::check_crc`].
    pub fn parse(bytes: &'a [u8]) -> Result<Page<'a>> {
        if bytes.len() < PAGE_HEADER_LEN + 8 || !bytes.len().is_multiple_of(8) {
            return Err(corrupt!("a page of {} bytes", bytes.len()));
        }
        let first = u32_at(bytes, 0);
        let count = u32_at(bytes, 4);
        let first_slot = u64_at(bytes, 8);
        let flags = bytes[16];
        let body_len = u32_at(bytes, 20) as usize;
        if flags & !(FLAG_WIDE | FLAG_SPARSE) != 0 || bytes[17..20] != [0, 0, 0] {
            return Err(corrupt!("a page with unknown flags"));
        }
        if count == 0 {
            return Err(corrupt!("a page of no nodes"));
        }
        let wide = flags & FLAG_WIDE != 0;
        let sparse = flags & FLAG_SPARSE != 0;
        let count_us = count as u64;
        let ids_len = if sparse { 4 * count_us } else { 0 };
        let offs_len = if wide { 4 } else { 2 } * (count_us + 1);
        let unpadded = PAGE_HEADER_LEN as u64 + ids_len + offs_len + body_len as u64 + 4;
        if align_up(unpadded, 8) != bytes.len() as u64 {
            return Err(corrupt!(
                "a page whose parts ({unpadded} bytes) do not make its length ({})",
                bytes.len()
            ));
        }
        if !sparse && u64::from(first) + count_us > u64::from(u32::MAX) + 1 {
            return Err(corrupt!("a page whose nodes pass the id space"));
        }
        let offs_at = PAGE_HEADER_LEN + ids_len as usize;
        let body_at = offs_at + offs_len as usize;
        let page = Page {
            bytes,
            first,
            count,
            first_slot,
            wide,
            sparse,
            offs_at,
            body_at,
            body_len,
        };
        if page.off(0) != 0 || page.off(count as usize) != body_len {
            return Err(corrupt!("a page whose offsets do not span its body"));
        }
        if sparse && u32_at(bytes, PAGE_HEADER_LEN) != first {
            return Err(corrupt!("a sparse page whose first node is not its first"));
        }
        Ok(page)
    }

    /// The length of the page whose first [`PAGE_HEADER_LEN`] bytes are
    /// `header`: a page says how long it is, so a pages section can be
    /// walked front to back without its directory.
    pub fn len_from_header(header: &[u8]) -> Result<u64> {
        if header.len() < PAGE_HEADER_LEN {
            return Err(corrupt!("a page cut short in its header"));
        }
        let count = u64::from(u32_at(header, 4));
        let flags = header[16];
        if flags & !(FLAG_WIDE | FLAG_SPARSE) != 0 || count == 0 {
            return Err(corrupt!("a page with unknown flags or no nodes"));
        }
        let ids = if flags & FLAG_SPARSE != 0 {
            4 * count
        } else {
            0
        };
        let offs = if flags & FLAG_WIDE != 0 { 4 } else { 2 } * (count + 1);
        let body = u64::from(u32_at(header, 20));
        Ok(align_up(PAGE_HEADER_LEN as u64 + ids + offs + body + 4, 8))
    }

    /// The page's stored CRC-32: its last four bytes.
    pub fn stored_crc(&self) -> u32 {
        u32_at(self.bytes, self.bytes.len() - 4)
    }

    /// Check the page's CRC-32.
    pub fn check_crc(&self) -> Result<()> {
        let at = self.bytes.len() - 4;
        if crc32(&self.bytes[..at]) != u32_at(self.bytes, at) {
            return Err(corrupt!(
                "the checksum of the page of node {} does not match",
                self.first
            ));
        }
        Ok(())
    }

    #[inline]
    fn off(&self, i: usize) -> usize {
        if self.wide {
            u32_at(self.bytes, self.offs_at + 4 * i) as usize
        } else {
            usize::from(u16_at(self.bytes, self.offs_at + 2 * i))
        }
    }

    /// The page's first node.
    pub fn first(&self) -> u32 {
        self.first
    }

    /// The number of nodes in the page.
    pub fn count(&self) -> usize {
        self.count as usize
    }

    /// The items the section holds before this page.
    pub fn first_slot(&self) -> u64 {
        self.first_slot
    }

    /// The `i`-th node of the page.
    pub fn node(&self, i: usize) -> u32 {
        if self.sparse {
            u32_at(self.bytes, PAGE_HEADER_LEN + 4 * i)
        } else {
            self.first + i as u32
        }
    }

    /// The index of `node` in the page, if it is there.
    pub fn find(&self, node: u32) -> Option<usize> {
        if self.sparse {
            let (mut lo, mut hi) = (0usize, self.count as usize);
            while lo < hi {
                let mid = (lo + hi) / 2;
                if self.node(mid) < node {
                    lo = mid + 1;
                } else {
                    hi = mid;
                }
            }
            (lo < self.count as usize && self.node(lo) == node).then_some(lo)
        } else {
            let i = node.checked_sub(self.first)?;
            (i < self.count).then_some(i as usize)
        }
    }

    /// The bytes of the page's `i`-th node.
    pub fn body(&self, i: usize) -> Result<&'a [u8]> {
        if i >= self.count as usize {
            return Err(corrupt!("node {i} of a page of {}", self.count));
        }
        let (s, e) = (self.off(i), self.off(i + 1));
        if s > e || e > self.body_len {
            return Err(corrupt!("a page whose offsets go backwards"));
        }
        Ok(&self.bytes[self.body_at + s..self.body_at + e])
    }

    /// The whole body: every node's bytes, one after another.
    pub fn whole_body(&self) -> &'a [u8] {
        &self.bytes[self.body_at..self.body_at + self.body_len]
    }
}

/// Walk the pages section at `offset..offset + len` of `file` front to back
/// without its directory, checking every page's CRC, and return the section's
/// checksum: the CRC-32 of the pages' CRC fields in order.
///
/// That, and not the CRC-32 of the section's bytes, is what the section
/// directory holds for a pages section. A block that ends in its own CRC-32
/// always sums to the same constant, so the CRC of a run of such pages
/// depends on their lengths and not on what is in them.
pub fn pages_crc(session: &Session, file: FileId, offset: u64, len: u64) -> Result<u32> {
    const WINDOW: u64 = 8 << 20;
    let read = |start: u64, end: u64| -> Result<Buf> {
        let got = session.read_direct(file, std::slice::from_ref(&(start..end)))?;
        got.into_iter()
            .next()
            .filter(|b| b.len() as u64 == end - start)
            .ok_or_else(|| corrupt!("the file ends inside its pages"))
    };
    let end = offset
        .checked_add(len)
        .ok_or_else(|| corrupt!("a pages section whose range overflows"))?;
    let mut crcs = crc32fast::Hasher::new();
    let mut at = offset;
    while at < end {
        let mut window = read(at, end.min(at + WINDOW))?;
        let mut inside = 0usize;
        loop {
            let rest = &window[inside..];
            if rest.is_empty() {
                break;
            }
            let page_len = Page::len_from_header(rest)?;
            if page_len > end - (at + inside as u64) {
                return Err(corrupt!("a page that runs past its section"));
            }
            if page_len > rest.len() as u64 {
                if inside > 0 {
                    // The next window starts at this page.
                    break;
                }
                if page_len > session.limits.max_page {
                    return Err(Error::Limit(format!(
                        "a page of {page_len} bytes (the limit is {})",
                        session.limits.max_page
                    )));
                }
                // A page longer than a window: read it alone.
                window = read(at, at + page_len)?;
                continue;
            }
            let page = Page::parse(&rest[..page_len as usize])?;
            page.check_crc()?;
            crcs.update(&page.stored_crc().to_le_bytes());
            inside += page_len as usize;
        }
        at += inside as u64;
    }
    Ok(crcs.finalize())
}

/// A root entry: a directory chunk's first node, the CRC of its entries and
/// the offset of its first page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RootEntry {
    first: u32,
    crc: u32,
    base: u64,
}

/// Where a paged section's parts are in a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PagedLayout {
    /// The pages section's offset and length.
    pub pages: (u64, u64),
    /// The directory section's offset and length.
    pub dir: (u64, u64),
    pub n_pages: u64,
    pub dir_chunk: u32,
}

/// A paged section of an open file.
#[derive(Debug, Clone)]
pub struct Paged {
    file: FileId,
    layout: PagedLayout,
    root: Vec<RootEntry>,
}

impl Paged {
    /// A paged section of `file` laid out as `layout`, from its root's
    /// bytes, which are checked against the layout.
    pub fn new(file: FileId, layout: PagedLayout, root: &[u8]) -> Result<Paged> {
        if layout.dir_chunk == 0 {
            return Err(corrupt!(
                "a paged section with directory chunks of no pages"
            ));
        }
        let n_chunks = layout.n_pages.div_ceil(u64::from(layout.dir_chunk));
        if (n_chunks + 1).checked_mul(ROOT_ENTRY_LEN) != Some(root.len() as u64) {
            return Err(corrupt!(
                "a root of {} bytes for {} pages",
                root.len(),
                layout.n_pages
            ));
        }
        if layout.n_pages.checked_mul(DIR_ENTRY_LEN) != Some(layout.dir.1) {
            return Err(corrupt!(
                "a page directory of {} bytes for {} pages",
                layout.dir.1,
                layout.n_pages
            ));
        }
        let entries: Vec<RootEntry> = root
            .chunks_exact(ROOT_ENTRY_LEN as usize)
            .map(|e| RootEntry {
                first: u32_at(e, 0),
                crc: u32_at(e, 4),
                base: u64_at(e, 8),
            })
            .collect();
        for w in entries.windows(2) {
            if w[0].base > w[1].base {
                return Err(corrupt!("a root whose page offsets go backwards"));
            }
        }
        let last = entries.last().expect("at least the final entry");
        if last.base != layout.pages.1 || (entries[0].base != 0 && n_chunks > 0) {
            return Err(corrupt!("a root that does not span its pages"));
        }
        Ok(Paged {
            file,
            layout,
            root: entries,
        })
    }

    /// The number of pages.
    pub fn n_pages(&self) -> u64 {
        self.layout.n_pages
    }

    /// The layout given to [`Paged::new`].
    pub fn layout(&self) -> &PagedLayout {
        &self.layout
    }

    fn n_chunks(&self) -> usize {
        self.root.len() - 1
    }

    /// The file range of directory chunk `c`'s entries.
    fn chunk_range(&self, c: usize) -> Range<u64> {
        let k = u64::from(self.layout.dir_chunk);
        let first = c as u64 * k;
        let n = k.min(self.layout.n_pages - first);
        let start = self.layout.dir.0 + first * DIR_ENTRY_LEN;
        start..start + n * DIR_ENTRY_LEN
    }

    /// Directory chunk `c`'s entries, checked.
    fn chunk(&self, ctx: &Ctx<'_>, c: usize) -> Result<Option<Buf>> {
        let range = self.chunk_range(c);
        // `dir_chunk` comes from the file: a chunk is held to the page limit,
        // so a hostile file cannot ask for an unbounded read.
        if range.end - range.start > ctx.limits().max_page {
            return Err(Error::Limit(format!(
                "a page directory chunk of {} bytes (the limit is {})",
                range.end - range.start,
                ctx.limits().max_page
            )));
        }
        let Some(buf) = ctx.get(self.file, range.clone())? else {
            return Ok(None);
        };
        ctx.verify_once(self.file, range.start, || {
            if crc32(&buf) != self.root[c].crc {
                return Err(corrupt!(
                    "the checksum of a page directory chunk does not match"
                ));
            }
            Ok(())
        })?;
        Ok(Some(buf))
    }

    /// The file range of page `j` of chunk `c`, whose entries are `entries`.
    fn page_range(&self, ctx: &Ctx<'_>, c: usize, entries: &[u8], j: usize) -> Result<Range<u64>> {
        let n = entries.len() / DIR_ENTRY_LEN as usize;
        let base = self.root[c].base;
        let start = base + 8 * u64::from(u32_at(entries, j * 8 + 4));
        let end = if j + 1 < n {
            base + 8 * u64::from(u32_at(entries, (j + 1) * 8 + 4))
        } else {
            self.root[c + 1].base
        };
        if start >= end || end > self.layout.pages.1 {
            return Err(corrupt!(
                "a page directory entry at {start}..{end} outside its pages"
            ));
        }
        if end - start > ctx.limits().max_page {
            return Err(Error::Limit(format!(
                "a page of {} bytes (the limit is {})",
                end - start,
                ctx.limits().max_page
            )));
        }
        Ok(self.layout.pages.0 + start..self.layout.pages.0 + end)
    }

    /// The file range of the page that holds `node`, if any page could:
    /// `None` when the node is before the first page. The page found may
    /// still not hold the node (a gap between dense pages, or a node a
    /// sparse page does not list).
    pub fn locate(&self, ctx: &Ctx<'_>, node: u32) -> Result<Step<Option<Range<u64>>>> {
        // The last chunk whose first node is at most `node`.
        let c = self.root[..self.n_chunks()].partition_point(|e| e.first <= node);
        if c == 0 {
            return Ok(Step::Ready(None));
        }
        let c = c - 1;
        let entries = ready!(self.chunk(ctx, c)?);
        let n = entries.len() / DIR_ENTRY_LEN as usize;
        let (mut lo, mut hi) = (0usize, n);
        while lo < hi {
            let mid = (lo + hi) / 2;
            if u32_at(&entries, mid * 8) <= node {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        if lo == 0 {
            // The chunk's first entry is past the node though the root said
            // otherwise: the two disagree.
            return Err(corrupt!(
                "a page directory chunk that does not match its root"
            ));
        }
        Ok(Step::Ready(Some(self.page_range(
            ctx,
            c,
            &entries,
            lo - 1,
        )?)))
    }

    /// Fetch, parse and check the page at `range`.
    fn load(&self, ctx: &Ctx<'_>, range: Range<u64>) -> Result<Option<Buf>> {
        let Some(buf) = ctx.get(self.file, range.clone())? else {
            return Ok(None);
        };
        ctx.verify_once(self.file, range.start, || Page::parse(&buf)?.check_crc())?;
        Ok(Some(buf))
    }

    /// Run `f` on `node`'s bytes and the page they are in (with the node's
    /// index in it), or on `None` if the section has no bytes for the node.
    pub fn with_node<T>(
        &self,
        ctx: &Ctx<'_>,
        node: u32,
        f: impl FnOnce(Option<(&Page<'_>, usize)>) -> Result<T>,
    ) -> Result<Step<T>> {
        let Some(range) = ready!(match self.locate(ctx, node)? {
            Step::Ready(r) => Some(r),
            Step::Pending => None,
        }) else {
            return f(None).map(Step::Ready);
        };
        let buf = ready!(self.load(ctx, range)?);
        let page = Page::parse(&buf)?;
        match page.find(node) {
            Some(i) => f(Some((&page, i))).map(Step::Ready),
            None => f(None).map(Step::Ready),
        }
    }

    /// The file ranges of every page, in order, once the whole directory is
    /// in hand.
    pub fn all_pages(&self, ctx: &Ctx<'_>) -> Result<Step<Vec<Range<u64>>>> {
        let mut chunks = Vec::with_capacity(self.n_chunks());
        let mut pending = false;
        for c in 0..self.n_chunks() {
            match self.chunk(ctx, c)? {
                Some(b) => chunks.push(b),
                None => pending = true,
            }
        }
        if pending {
            return Ok(Step::Pending);
        }
        let mut out = Vec::with_capacity(self.layout.n_pages as usize);
        for (c, entries) in chunks.iter().enumerate() {
            for j in 0..entries.len() / DIR_ENTRY_LEN as usize {
                out.push(self.page_range(ctx, c, entries, j)?);
            }
        }
        Ok(Step::Ready(out))
    }

    /// Read every page front to back in requests of about `window` bytes,
    /// past the cache, and run `f` on each: a scan.
    pub fn scan(
        &self,
        session: &Session,
        window: u64,
        mut f: impl FnMut(&Page<'_>) -> Result<()>,
    ) -> Result<()> {
        let pages = session.run(|ctx| self.all_pages(ctx))?;
        let mut i = 0;
        while i < pages.len() {
            let start = pages[i].start;
            let mut j = i + 1;
            while j < pages.len() && pages[j].end - start <= window {
                j += 1;
            }
            let end = pages[j - 1].end;
            let got = session.read_direct(self.file, std::slice::from_ref(&(start..end)))?;
            let bytes = got
                .first()
                .filter(|b| b.len() as u64 == end - start)
                .ok_or_else(|| corrupt!("the file ends inside its pages"))?;
            for r in &pages[i..j] {
                let page =
                    Page::parse(&bytes[(r.start - start) as usize..(r.end - start) as usize])?;
                if session.policy.verify {
                    page.check_crc()?;
                }
                f(&page)?;
            }
            i = j;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::MemSource;

    /// A file that is a pages section, then its directory; the root apart.
    fn file_of(p: &PagedBytes, chunk: u32) -> (Vec<u8>, PagedLayout) {
        let mut file = p.pages.clone();
        file.extend_from_slice(&p.dir);
        let layout = PagedLayout {
            pages: (0, p.pages.len() as u64),
            dir: (p.pages.len() as u64, p.dir.len() as u64),
            n_pages: p.n_pages,
            dir_chunk: chunk,
        };
        (file, layout)
    }

    fn bytes_of(node: u32) -> Vec<u8> {
        (0..(node % 37) as u8).map(|i| i ^ node as u8).collect()
    }

    #[test]
    fn dense_pages_round_trip() {
        for (page_size, chunk) in [(64u32, 3u32), (256, 4), (4096, 4096)] {
            let mut w = PagedWriter::new(page_size, false, chunk);
            for v in 0..2000u32 {
                w.push(v, &bytes_of(v), u64::from(v % 37)).unwrap();
            }
            let p = w.finish().unwrap();
            let (file, layout) = file_of(&p, chunk);
            let mut s = Session::new();
            let f = s.add_file(MemSource::new(file));
            let paged = Paged::new(f, layout, &p.root).unwrap();
            for v in (0..2000u32).chain([2000, u32::MAX]) {
                let got = s
                    .run(|ctx| {
                        paged.with_node(ctx, v, |hit| {
                            hit.map(|(p, i)| p.body(i).map(<[u8]>::to_vec)).transpose()
                        })
                    })
                    .unwrap();
                if v < 2000 {
                    assert_eq!(got, Some(bytes_of(v)), "node {v}");
                } else {
                    assert_eq!(got, None);
                }
            }
            let mut seen = 0u32;
            let mut slots = 0u64;
            paged
                .scan(&s, 1000, |page| {
                    assert_eq!(page.first(), seen);
                    assert_eq!(page.first_slot(), slots);
                    for i in 0..page.count() {
                        assert_eq!(page.body(i).unwrap(), bytes_of(seen));
                        slots += u64::from(seen % 37);
                        seen += 1;
                    }
                    Ok(())
                })
                .unwrap();
            assert_eq!(seen, 2000);
        }
    }

    #[test]
    fn sparse_pages_and_gaps_round_trip() {
        let nodes: Vec<u32> = (0..500u32).map(|i| i * i + 3).collect();
        for sparse in [true, false] {
            let mut w = PagedWriter::new(128, sparse, 5);
            for &v in &nodes {
                w.push(v, &bytes_of(v), 1).unwrap();
            }
            let p = w.finish().unwrap();
            let (file, layout) = file_of(&p, 5);
            let mut s = Session::new();
            let f = s.add_file(MemSource::new(file));
            let paged = Paged::new(f, layout, &p.root).unwrap();
            for v in 0..nodes[nodes.len() - 1] + 5 {
                let got = s
                    .run(|ctx| {
                        paged.with_node(ctx, v, |hit| {
                            hit.map(|(p, i)| p.body(i).map(<[u8]>::to_vec)).transpose()
                        })
                    })
                    .unwrap();
                let want = nodes.binary_search(&v).is_ok().then(|| bytes_of(v));
                assert_eq!(got, want, "node {v} sparse {sparse}");
            }
        }
    }

    #[test]
    fn a_node_larger_than_a_page_gets_a_wide_page_of_its_own() {
        let big = vec![9u8; 200_000];
        let mut w = PagedWriter::new(1024, false, 4);
        w.push(0, b"a", 1).unwrap();
        w.push(1, &big, 5).unwrap();
        w.push(2, b"c", 1).unwrap();
        let p = w.finish().unwrap();
        assert_eq!(p.n_pages, 3);
        let (file, layout) = file_of(&p, 4);
        let mut s = Session::new();
        let f = s.add_file(MemSource::new(file));
        let paged = Paged::new(f, layout, &p.root).unwrap();
        let got = s
            .run(|ctx| paged.with_node(ctx, 1, |hit| Ok(hit.unwrap().0.whole_body().len())))
            .unwrap();
        assert_eq!(got, 200_000);
    }

    #[test]
    fn an_empty_section_has_no_nodes() {
        let p = PagedWriter::new(1024, true, 4).finish().unwrap();
        let (file, layout) = file_of(&p, 4);
        let mut s = Session::new();
        let f = s.add_whole(std::sync::Arc::new(file));
        let paged = Paged::new(f, layout, &p.root).unwrap();
        let got = s
            .run(|ctx| paged.with_node(ctx, 7, |hit| Ok(hit.is_some())))
            .unwrap();
        assert!(!got);
    }

    #[test]
    fn a_directory_chunk_over_the_page_limit_is_refused() {
        let mut w = PagedWriter::new(64, false, 4096);
        for v in 0..2000u32 {
            w.push(v, &bytes_of(v), 1).unwrap();
        }
        let p = w.finish().unwrap();
        let (file, layout) = file_of(&p, 4096);
        let mut s = Session::new();
        // One chunk holds every page's entry: far more than 64 bytes.
        s.limits.max_page = 64;
        let f = s.add_file(MemSource::new(file));
        let paged = Paged::new(f, layout, &p.root).unwrap();
        let got = s.run(|ctx| paged.with_node(ctx, 5, |hit| Ok(hit.is_some())));
        assert!(matches!(got, Err(Error::Limit(_))), "{got:?}");
    }

    #[test]
    fn a_file_held_whole_scans_without_a_source() {
        let mut w = PagedWriter::new(256, false, 4);
        for v in 0..500u32 {
            w.push(v, &bytes_of(v), 1).unwrap();
        }
        let p = w.finish().unwrap();
        let (file, layout) = file_of(&p, 4);
        let mut s = Session::new();
        let f = s.add_whole(std::sync::Arc::new(file));
        let paged = Paged::new(f, layout, &p.root).unwrap();
        let mut seen = 0u32;
        paged
            .scan(&s, 1000, |page| {
                for i in 0..page.count() {
                    assert_eq!(page.body(i).unwrap(), bytes_of(seen));
                    seen += 1;
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(seen, 500);
        // Nothing was fetched.
        assert_eq!(s.stats().requests, 0);
    }

    #[test]
    fn a_damaged_page_is_an_error_not_a_panic() {
        let mut w = PagedWriter::new(256, false, 4);
        for v in 0..300u32 {
            w.push(v, &bytes_of(v), 1).unwrap();
        }
        let p = w.finish().unwrap();
        let (file, layout) = file_of(&p, 4);
        // Flip one bit at a time across the first few pages and the directory.
        let positions = (0..600).chain(p.pages.len()..p.pages.len() + 64);
        for at in positions {
            let mut bad = file.clone();
            bad[at] ^= 0x10;
            let mut s = Session::new();
            let f = s.add_file(MemSource::new(bad));
            let Ok(paged) = Paged::new(f, layout, &p.root) else {
                continue;
            };
            let mut any_err = false;
            for v in 0..300u32 {
                let r = s.run(|ctx| {
                    paged.with_node(ctx, v, |hit| {
                        hit.map(|(p, i)| p.body(i).map(<[u8]>::to_vec)).transpose()
                    })
                });
                any_err |= r.is_err();
            }
            assert!(any_err, "a flipped bit at {at} went unnoticed");
        }
    }
}
