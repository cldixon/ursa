//! Byte ranges: where they come from, how they are cached, and how a read
//! is driven.
//!
//! The reader in this crate does no I/O of its own. A read operation is a
//! plain function of the bytes fetched so far: it asks a [`Ctx`] for the
//! ranges it needs, and if any is missing it stops and reports
//! [`Step::Pending`]. A driver then fetches every missing range **in one
//! round** and runs the operation again. [`Session::run`] is the blocking
//! driver; an async one (a browser's `fetch`) is the same dozen lines with
//! an `await` in the middle, which is why the core needs no async runtime.
//!
//! This shape is also what makes the round-trip count of an operation a
//! property of the format and not of the code: every range an operation can
//! name with what it already holds goes out together, so the number of
//! rounds is the length of the longest chain of *dependent* reads.
//!
//! A [`RangeSource`] is the thing that fetches: [`MemSource`], [`FileSource`],
//! or anything else (an object store, HTTP). [`CountingSource`] wraps one
//! and counts what it was asked for.

use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::ops::{Deref, Range};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use crate::error::{corrupt, Error, Result};

/// Which file of a [`Session`] a range is in.
pub type FileId = u32;

/// A source of byte ranges of one immutable file.
pub trait RangeSource: Send + Sync {
    /// Read every range. One call is one round: an implementation over a
    /// network sends the requests together. A range that passes the end of
    /// the file gives the bytes up to the end (none, if it starts there),
    /// as an HTTP range request does.
    fn read_ranges(&self, ranges: &[Range<u64>]) -> Result<Vec<Vec<u8>>>;
}

impl<S: RangeSource + ?Sized> RangeSource for Arc<S> {
    fn read_ranges(&self, ranges: &[Range<u64>]) -> Result<Vec<Vec<u8>>> {
        (**self).read_ranges(ranges)
    }
}

impl<S: RangeSource + ?Sized> RangeSource for Box<S> {
    fn read_ranges(&self, ranges: &[Range<u64>]) -> Result<Vec<Vec<u8>>> {
        (**self).read_ranges(ranges)
    }
}

/// A file held in memory.
#[derive(Debug, Clone)]
pub struct MemSource(pub Arc<Vec<u8>>);

impl MemSource {
    /// A source over `bytes`.
    pub fn new(bytes: Vec<u8>) -> Self {
        MemSource(Arc::new(bytes))
    }
}

impl RangeSource for MemSource {
    fn read_ranges(&self, ranges: &[Range<u64>]) -> Result<Vec<Vec<u8>>> {
        let len = self.0.len() as u64;
        Ok(ranges
            .iter()
            .map(|r| {
                let start = r.start.min(len) as usize;
                let end = r.end.min(len).max(r.start.min(len)) as usize;
                self.0[start..end].to_vec()
            })
            .collect())
    }
}

/// A local file, read with seek and read (portable; a caller that maps the
/// file gives the map to [`Session::add_whole`] instead).
#[derive(Debug)]
pub struct FileSource {
    file: Mutex<File>,
    len: u64,
}

impl FileSource {
    /// Open the file at `path`.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len();
        Ok(FileSource {
            file: Mutex::new(file),
            len,
        })
    }

    /// The file's length in bytes.
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Whether the file is empty.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl RangeSource for FileSource {
    fn read_ranges(&self, ranges: &[Range<u64>]) -> Result<Vec<Vec<u8>>> {
        let mut file = lock(&self.file);
        let mut out = Vec::with_capacity(ranges.len());
        for r in ranges {
            let start = r.start.min(self.len);
            let end = r.end.min(self.len).max(start);
            let mut buf = vec![0u8; (end - start) as usize];
            file.seek(SeekFrom::Start(start))?;
            file.read_exact(&mut buf)?;
            out.push(buf);
        }
        Ok(out)
    }
}

/// A source that counts what it is asked for: calls (rounds), ranges
/// (requests) and bytes returned.
#[derive(Debug)]
pub struct CountingSource<S> {
    inner: S,
    calls: AtomicU64,
    requests: AtomicU64,
    bytes: AtomicU64,
}

impl<S: RangeSource> CountingSource<S> {
    /// Count the reads of `inner`.
    pub fn new(inner: S) -> Self {
        CountingSource {
            inner,
            calls: AtomicU64::new(0),
            requests: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
        }
    }

    /// `(calls, requests, bytes)` so far.
    pub fn counts(&self) -> (u64, u64, u64) {
        (
            self.calls.load(Ordering::Relaxed),
            self.requests.load(Ordering::Relaxed),
            self.bytes.load(Ordering::Relaxed),
        )
    }
}

impl<S: RangeSource> RangeSource for CountingSource<S> {
    fn read_ranges(&self, ranges: &[Range<u64>]) -> Result<Vec<Vec<u8>>> {
        let out = self.inner.read_ranges(ranges)?;
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.requests
            .fetch_add(ranges.len() as u64, Ordering::Relaxed);
        self.bytes.fetch_add(
            out.iter().map(|b| b.len() as u64).sum::<u64>(),
            Ordering::Relaxed,
        );
        Ok(out)
    }
}

/// A source for a file whose bytes are all in the session already.
struct NoSource;

impl RangeSource for NoSource {
    fn read_ranges(&self, _: &[Range<u64>]) -> Result<Vec<Vec<u8>>> {
        Err(corrupt!("a read past the end of a file held whole"))
    }
}

/// A shared, cheaply cloned view of some bytes: a fetched range, or part of
/// one. Reads as a `&[u8]`.
#[derive(Clone)]
pub struct Buf {
    data: Arc<dyn AsRef<[u8]> + Send + Sync>,
    start: usize,
    end: usize,
}

impl Buf {
    /// A view of all of `data`.
    pub fn new(data: Arc<dyn AsRef<[u8]> + Send + Sync>) -> Self {
        let end = (*data).as_ref().len();
        Buf {
            data,
            start: 0,
            end,
        }
    }

    /// A view of `bytes`.
    pub fn from_vec(bytes: Vec<u8>) -> Self {
        Buf::new(Arc::new(bytes))
    }

    /// The part `range` of this view.
    ///
    /// # Panics
    ///
    /// If `range` is not within the view.
    pub fn slice(&self, range: Range<usize>) -> Buf {
        assert!(range.start <= range.end && range.end <= self.len());
        Buf {
            data: Arc::clone(&self.data),
            start: self.start + range.start,
            end: self.start + range.end,
        }
    }
}

impl Deref for Buf {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &(*self.data).as_ref()[self.start..self.end]
    }
}

impl std::fmt::Debug for Buf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Buf({} bytes)", self.len())
    }
}

/// The caps a reader holds an untrusted file to (see the spec's security
/// section). A file that asks for more is an [`Error::Limit`].
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// The most bytes of prelude (header, directory, metadata, roots).
    pub max_prelude: u64,
    /// The largest page a reader will fetch.
    pub max_page: u64,
    /// The most rounds one operation may take.
    pub max_rounds: u32,
    /// The most bytes one round may ask for, after coalescing.
    pub max_round_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_prelude: 256 << 20,
            max_page: 1 << 30,
            max_rounds: 100_000,
            max_round_bytes: 4 << 30,
        }
    }
}

/// How a session turns missing ranges into requests.
#[derive(Debug, Clone, Copy)]
pub struct Policy {
    /// Two ranges of one file this close together (or closer) go out as one
    /// request, gap included.
    pub coalesce_gap: u64,
    /// Whether page and directory checksums are checked (once per page).
    pub verify: bool,
    /// The most bytes the cache keeps between operations; when it holds
    /// more at the start of an operation, everything but the files' first
    /// extents (their preludes) is dropped.
    pub cache_limit: u64,
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            coalesce_gap: 16 << 10,
            verify: true,
            cache_limit: 1 << 30,
        }
    }
}

/// A simple cost model of a link, for reporting: a round costs one round
/// trip plus its bytes at the link's rate.
#[derive(Debug, Clone, Copy)]
pub struct LatencyModel {
    /// Milliseconds a round trip takes.
    pub rtt_ms: f64,
    /// The link's rate, in megabits a second.
    pub mbps: f64,
}

impl LatencyModel {
    /// The milliseconds a round moving `bytes` takes.
    pub fn round_ms(&self, bytes: u64) -> f64 {
        self.rtt_ms + bytes as f64 * 8.0 / (self.mbps * 1e6) * 1e3
    }
}

/// What a session has fetched.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Stats {
    /// Rounds: batches of requests, each waiting for the one before.
    pub rounds: u64,
    /// Range requests, after coalescing.
    pub requests: u64,
    /// Bytes fetched.
    pub bytes: u64,
    /// Milliseconds under the session's [`LatencyModel`], if it has one.
    pub sim_ms: f64,
}

impl Stats {
    /// The difference `self - earlier`.
    pub fn since(&self, earlier: &Stats) -> Stats {
        Stats {
            rounds: self.rounds - earlier.rounds,
            requests: self.requests - earlier.requests,
            bytes: self.bytes - earlier.bytes,
            sim_ms: self.sim_ms - earlier.sim_ms,
        }
    }
}

/// The result of running a read operation over what is cached.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step<T> {
    /// The operation finished.
    Ready(T),
    /// Ranges are missing; the [`Ctx`] holds them. Fetch and run again.
    Pending,
}

/// Unwrap an `Option` inside a function returning `Result<Step<_>>`,
/// returning [`Step::Pending`] on `None`.
macro_rules! ready {
    ($e:expr) => {
        match $e {
            Some(v) => v,
            None => return Ok($crate::io::Step::Pending),
        }
    };
}
pub(crate) use ready;

#[derive(Default)]
struct CacheInner {
    /// Fetched extents by start offset.
    extents: BTreeMap<u64, Buf>,
    /// Bytes held.
    bytes: u64,
    /// The file's length, once a read has run into its end (or it is held
    /// whole).
    file_len: Option<u64>,
    /// Offsets of the pages and directory chunks whose checksum was checked.
    verified: HashSet<u64>,
    /// Starts of the extents [`Session::drop_cache`] keeps.
    pinned: HashSet<u64>,
    /// The file is held whole ([`Session::add_whole`]): nothing is fetched.
    whole: bool,
}

impl CacheInner {
    fn get(&self, range: &Range<u64>) -> Option<Buf> {
        let (&start, buf) = self.extents.range(..=range.start).next_back()?;
        let end = start + buf.len() as u64;
        if range.end <= end {
            return Some(buf.slice((range.start - start) as usize..(range.end - start) as usize));
        }
        if range.start >= end {
            return None;
        }
        // The range starts in this extent and runs past it: stitch the
        // extents that follow, if they cover it without a hole.
        let mut out = Vec::with_capacity((range.end - range.start) as usize);
        out.extend_from_slice(&buf[(range.start - start) as usize..]);
        let mut at = end;
        while at < range.end {
            let (&s, b) = self.extents.range(..=at).next_back()?;
            let e = s + b.len() as u64;
            if e <= at {
                return None;
            }
            let take = (range.end.min(e) - at) as usize;
            out.extend_from_slice(&b[(at - s) as usize..(at - s) as usize + take]);
            at += take as u64;
        }
        Some(Buf::from_vec(out))
    }

    fn insert(&mut self, start: u64, buf: Buf) {
        if buf.is_empty() {
            return;
        }
        // Keep the invariant that no extent lies inside another, so that
        // extents sorted by start are sorted by end too (`get` relies on it).
        let end = start + buf.len() as u64;
        if let Some((&s, old)) = self.extents.range(..=start).next_back() {
            if s + old.len() as u64 >= end {
                return;
            }
        }
        let inside: Vec<u64> = self
            .extents
            .range(start..end)
            .filter(|(&s, b)| s + b.len() as u64 <= end)
            .map(|(&s, _)| s)
            .collect();
        for s in inside {
            if let Some(old) = self.extents.remove(&s) {
                self.bytes -= old.len() as u64;
            }
        }
        self.bytes += buf.len() as u64;
        self.extents.insert(start, buf);
    }
}

struct FileState {
    source: Box<dyn RangeSource>,
    cache: Mutex<CacheInner>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A set of files being read, with the ranges fetched from them so far and
/// counts of the fetching.
pub struct Session {
    files: Vec<FileState>,
    /// How missing ranges become requests.
    pub policy: Policy,
    /// The caps on what a file may ask for.
    pub limits: Limits,
    latency: Option<LatencyModel>,
    stats: Mutex<Stats>,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    /// An empty session with the default policy and limits.
    pub fn new() -> Self {
        Session {
            files: Vec::new(),
            policy: Policy::default(),
            limits: Limits::default(),
            latency: None,
            stats: Mutex::new(Stats::default()),
        }
    }

    /// Report simulated time under `model` in [`Stats::sim_ms`].
    pub fn with_latency(mut self, model: LatencyModel) -> Self {
        self.latency = Some(model);
        self
    }

    /// Add a file read through `source`.
    pub fn add_file(&mut self, source: impl RangeSource + 'static) -> FileId {
        self.files.push(FileState {
            source: Box::new(source),
            cache: Mutex::new(CacheInner::default()),
        });
        (self.files.len() - 1) as FileId
    }

    /// Add a file whose bytes are all here already: a memory map, or a file
    /// read whole. Nothing is ever fetched for it and nothing is copied.
    pub fn add_whole(&mut self, data: Arc<dyn AsRef<[u8]> + Send + Sync>) -> FileId {
        let buf = Buf::new(data);
        let mut cache = CacheInner {
            file_len: Some(buf.len() as u64),
            whole: true,
            ..CacheInner::default()
        };
        cache.insert(0, buf);
        self.files.push(FileState {
            source: Box::new(NoSource),
            cache: Mutex::new(cache),
        });
        (self.files.len() - 1) as FileId
    }

    /// What has been fetched so far.
    pub fn stats(&self) -> Stats {
        *lock(&self.stats)
    }

    /// Bytes the cache holds, over all files.
    pub fn cached_bytes(&self) -> u64 {
        self.files.iter().map(|f| lock(&f.cache).bytes).sum()
    }

    /// Drop every cached range but each file's first extent and the pinned
    /// ones (an open segment's prelude is pinned), so the next operation
    /// reads cold but for the open.
    pub fn drop_cache(&self) {
        for f in &self.files {
            let mut c = lock(&f.cache);
            let c = &mut *c;
            let pinned = &c.pinned;
            c.extents
                .retain(|start, _| *start == 0 || pinned.contains(start));
            c.verified.clear();
            c.bytes = c.extents.values().map(|b| b.len() as u64).sum();
        }
    }

    /// Pin everything cached now: [`Session::drop_cache`] keeps it. For
    /// what a reader fetches once and holds for the session (the hot prefix
    /// of a column, say).
    pub fn pin_cached(&self) {
        for f in &self.files {
            let mut c = lock(&f.cache);
            let starts: Vec<u64> = c.extents.keys().copied().collect();
            c.pinned.extend(starts);
        }
    }

    fn file(&self, file: FileId) -> Result<&FileState> {
        self.files
            .get(file as usize)
            .ok_or_else(|| Error::Invalid(format!("no file {file} in the session")))
    }

    /// Run `op` to completion: run it, fetch the ranges it missed in one
    /// round, and run it again, until it is ready.
    pub fn run<T>(&self, mut op: impl FnMut(&Ctx<'_>) -> Result<Step<T>>) -> Result<T> {
        if self.cached_bytes() > self.policy.cache_limit {
            self.drop_cache();
        }
        let mut rounds = 0u32;
        loop {
            let ctx = Ctx::new(self);
            let step = op(&ctx)?;
            let wanted = ctx.take();
            match step {
                Step::Ready(v) => return Ok(v),
                Step::Pending => {
                    if wanted.misses.is_empty() {
                        return Err(corrupt!("a read could not make progress"));
                    }
                    rounds += 1;
                    if rounds > self.limits.max_rounds {
                        return Err(Error::Limit(format!(
                            "a read took more than {} rounds",
                            self.limits.max_rounds
                        )));
                    }
                    self.fetch(wanted)?;
                }
            }
        }
    }

    /// Read `ranges` of `file` for a scan, which reads everything once and
    /// keeps nothing. If every range is in hand already (a file held whole,
    /// such as a memory map), they are views of it: nothing is fetched,
    /// copied or counted. Otherwise all are fetched in one round, past the
    /// cache. A range that passes the end of the file comes back short.
    pub fn read_direct(&self, file: FileId, ranges: &[Range<u64>]) -> Result<Vec<Buf>> {
        let state = self.file(file)?;
        {
            let cache = lock(&state.cache);
            let held: Option<Vec<Buf>> = ranges
                .iter()
                .map(|r| {
                    if r.start >= r.end {
                        Some(Buf::from_vec(Vec::new()))
                    } else {
                        cache.get(r)
                    }
                })
                .collect();
            if let Some(held) = held {
                return Ok(held);
            }
            if let Some(len) = cache.file_len.filter(|_| cache.whole) {
                // Held whole: a range past its end is a short read.
                return Ok(ranges
                    .iter()
                    .map(|r| {
                        let start = r.start.min(len);
                        let end = r.end.min(len).max(start);
                        cache
                            .get(&(start..end))
                            .filter(|_| start < end)
                            .unwrap_or_else(|| Buf::from_vec(Vec::new()))
                    })
                    .collect());
            }
        }
        let out = state.source.read_ranges(ranges)?;
        if out.len() != ranges.len() {
            return Err(corrupt!("a source returned the wrong number of ranges"));
        }
        let bytes: u64 = out.iter().map(|b| b.len() as u64).sum();
        self.count(1, ranges.len() as u64, bytes);
        Ok(out.into_iter().map(Buf::from_vec).collect())
    }

    fn count(&self, rounds: u64, requests: u64, bytes: u64) {
        let mut s = lock(&self.stats);
        s.rounds += rounds;
        s.requests += requests;
        s.bytes += bytes;
        if let Some(m) = self.latency {
            s.sim_ms += m.round_ms(bytes) * rounds as f64;
        }
    }

    /// One round: coalesce the wanted ranges per file, fetch, cache.
    fn fetch(&self, wanted: Wanted) -> Result<()> {
        let mut by_file: BTreeMap<FileId, Vec<Range<u64>>> = BTreeMap::new();
        for (f, r) in wanted.misses.into_iter().chain(wanted.hints) {
            by_file.entry(f).or_default().push(r);
        }
        let merged: Vec<(FileId, Vec<Range<u64>>)> = by_file
            .into_iter()
            .map(|(f, ranges)| (f, coalesce(ranges, self.policy.coalesce_gap)))
            .collect();
        let asked: u64 = merged
            .iter()
            .flat_map(|(_, r)| r.iter().map(|r| r.end - r.start))
            .fold(0u64, u64::saturating_add);
        if asked > self.limits.max_round_bytes {
            return Err(Error::Limit(format!(
                "a round of {asked} bytes (the limit is {})",
                self.limits.max_round_bytes
            )));
        }
        let (mut requests, mut bytes) = (0u64, 0u64);
        let fetched = self.read_files(&merged)?;
        for ((f, merged), got) in merged.into_iter().zip(fetched) {
            let state = self.file(f)?;
            if got.len() != merged.len() {
                return Err(corrupt!("a source returned the wrong number of ranges"));
            }
            let mut cache = lock(&state.cache);
            for (r, b) in merged.iter().zip(got) {
                let want = (r.end - r.start) as usize;
                if b.len() > want {
                    return Err(corrupt!("a source returned more bytes than asked for"));
                }
                requests += 1;
                bytes += b.len() as u64;
                if b.len() < want {
                    // The read ran into the end of the file.
                    let end = r.start + b.len() as u64;
                    cache.file_len = Some(cache.file_len.map_or(end, |l| l.min(end)));
                }
                cache.insert(r.start, Buf::from_vec(b));
            }
        }
        self.count(1, requests, bytes);
        Ok(())
    }
}

impl Session {
    /// Read each file's ranges. With several files (a base and its deltas)
    /// the files are read at once, one thread each, so a round over a
    /// network costs one round trip and not one per file.
    fn read_files(&self, merged: &[(FileId, Vec<Range<u64>>)]) -> Result<Vec<Vec<Vec<u8>>>> {
        let read = |(f, ranges): &(FileId, Vec<Range<u64>>)| -> Result<Vec<Vec<u8>>> {
            self.file(*f)?.source.read_ranges(ranges)
        };
        #[cfg(not(target_arch = "wasm32"))]
        if merged.len() > 1 {
            return std::thread::scope(|scope| {
                let handles: Vec<_> = merged
                    .iter()
                    .map(|m| scope.spawn(move || read(m)))
                    .collect();
                handles
                    .into_iter()
                    .map(|h| {
                        h.join()
                            .unwrap_or_else(|_| Err(corrupt!("a range source panicked")))
                    })
                    .collect()
            });
        }
        merged.iter().map(read).collect()
    }
}

/// Sort `ranges` and merge those that overlap or lie within `gap` bytes of
/// each other.
pub fn coalesce(mut ranges: Vec<Range<u64>>, gap: u64) -> Vec<Range<u64>> {
    ranges.retain(|r| r.start < r.end);
    ranges.sort_by_key(|r| (r.start, r.end));
    let mut out: Vec<Range<u64>> = Vec::with_capacity(ranges.len());
    for r in ranges {
        match out.last_mut() {
            Some(last) if r.start <= last.end.saturating_add(gap) => {
                last.end = last.end.max(r.end);
            }
            _ => out.push(r),
        }
    }
    out
}

#[derive(Default)]
struct Wanted {
    misses: Vec<(FileId, Range<u64>)>,
    hints: Vec<(FileId, Range<u64>)>,
}

/// What a read operation sees: the cached bytes of a session's files, and a
/// place to leave the ranges it found missing.
pub struct Ctx<'a> {
    session: &'a Session,
    wanted: Mutex<Wanted>,
}

impl<'a> Ctx<'a> {
    fn new(session: &'a Session) -> Self {
        Ctx {
            session,
            wanted: Mutex::new(Wanted::default()),
        }
    }

    fn take(self) -> Wanted {
        self.wanted.into_inner().unwrap_or_else(|e| e.into_inner())
    }

    /// The session's limits.
    pub fn limits(&self) -> &Limits {
        &self.session.limits
    }

    /// Whether checksums are checked.
    pub fn verify(&self) -> bool {
        self.session.policy.verify
    }

    /// The bytes `range` of `file`, or `None` after noting them as missing.
    /// A range past the known end of the file is an error: the file was cut
    /// short, or its directory lies.
    pub fn get(&self, file: FileId, range: Range<u64>) -> Result<Option<Buf>> {
        if range.start > range.end {
            return Err(corrupt!("a range that ends before it starts"));
        }
        let state = self.session.file(file)?;
        let cache = lock(&state.cache);
        if let Some(len) = cache.file_len {
            if range.end > len {
                return Err(corrupt!(
                    "bytes {}..{} are past the end of the file ({len} bytes)",
                    range.start,
                    range.end
                ));
            }
        }
        if range.start == range.end {
            return Ok(Some(Buf::from_vec(Vec::new())));
        }
        if let Some(buf) = cache.get(&range) {
            return Ok(Some(buf));
        }
        drop(cache);
        lock(&self.wanted).misses.push((file, range));
        Ok(None)
    }

    /// The bytes `range` of `file` if they are cached; a miss is not noted.
    pub fn peek(&self, file: FileId, range: Range<u64>) -> Result<Option<Buf>> {
        let state = self.session.file(file)?;
        Ok(lock(&state.cache).get(&range))
    }

    /// The first `want` bytes of `file`, or all of it if it is shorter:
    /// `None` after noting them as missing.
    pub fn prefix(&self, file: FileId, want: u64) -> Result<Option<Buf>> {
        let state = self.session.file(file)?;
        let known = lock(&state.cache).file_len;
        let want = known.map_or(want, |l| want.min(l));
        self.get(file, 0..want)
    }

    /// Ask for `range` of `file` to be fetched along with this round's
    /// misses, if the round fetches anything: a prefetch that never costs a
    /// round of its own.
    pub fn hint(&self, file: FileId, range: Range<u64>) -> Result<()> {
        if range.start >= range.end {
            return Ok(());
        }
        let state = self.session.file(file)?;
        let cache = lock(&state.cache);
        if cache.file_len.is_some_and(|l| range.end > l) || cache.get(&range).is_some() {
            return Ok(());
        }
        drop(cache);
        lock(&self.wanted).hints.push((file, range));
        Ok(())
    }

    /// Pin the cached extents that start inside `range` of `file`:
    /// [`Session::drop_cache`] keeps them. A segment pins its prelude when
    /// it opens, however many reads it arrived in.
    pub fn pin(&self, file: FileId, range: Range<u64>) -> Result<()> {
        let state = self.session.file(file)?;
        let mut cache = lock(&state.cache);
        let starts: Vec<u64> = cache.extents.range(range).map(|(&s, _)| s).collect();
        cache.pinned.extend(starts);
        Ok(())
    }

    /// Run `check` for the page or chunk at `offset` of `file` unless it has
    /// passed before (or checksums are off).
    pub fn verify_once(
        &self,
        file: FileId,
        offset: u64,
        check: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        if !self.session.policy.verify {
            return Ok(());
        }
        let state = self.session.file(file)?;
        if lock(&state.cache).verified.contains(&offset) {
            return Ok(());
        }
        check()?;
        lock(&state.cache).verified.insert(offset);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesce_merges_near_ranges() {
        let got = coalesce(vec![100..200, 0..10, 205..300, 1000..1100, 5..20], 8);
        assert_eq!(got, vec![0..20, 100..300, 1000..1100]);
        assert_eq!(coalesce(vec![3..3, 9..9], 8), vec![]);
    }

    #[test]
    fn a_session_fetches_misses_in_one_round_and_caches_them() {
        let bytes: Vec<u8> = (0..=255u8).cycle().take(100_000).collect();
        let mut s = Session::new();
        let f = s.add_file(MemSource::new(bytes.clone()));
        let got = s
            .run(|ctx| {
                let a = ctx.get(f, 10..20)?;
                let b = ctx.get(f, 50_000..50_010)?;
                let (a, b) = (ready!(a), ready!(b));
                Ok(Step::Ready((a.to_vec(), b.to_vec())))
            })
            .unwrap();
        assert_eq!(got.0, &bytes[10..20]);
        assert_eq!(got.1, &bytes[50_000..50_010]);
        let st = s.stats();
        assert_eq!((st.rounds, st.requests, st.bytes), (1, 2, 20));
        // Cached now: no more rounds.
        s.run(|ctx| Ok(Step::Ready(ready!(ctx.get(f, 12..18)?))))
            .unwrap();
        assert_eq!(s.stats().rounds, 1);
    }

    #[test]
    fn a_read_past_the_end_is_an_error_once_the_end_is_known() {
        let mut s = Session::new();
        let f = s.add_file(MemSource::new(vec![7u8; 100]));
        let got = s
            .run(|ctx| Ok(Step::Ready(ready!(ctx.prefix(f, 4096)?))))
            .unwrap();
        assert_eq!(got.len(), 100);
        let err = s.run(|ctx| Ok(Step::Ready(ready!(ctx.get(f, 90..200)?))));
        assert!(matches!(err, Err(Error::Corrupt(_))));
    }

    #[test]
    fn a_round_over_the_byte_limit_is_refused() {
        let mut s = Session::new();
        s.limits.max_round_bytes = 1000;
        s.policy.coalesce_gap = 0;
        let f = s.add_file(MemSource::new(vec![7u8; 100_000]));
        let ok = s.run(|ctx| Ok(Step::Ready(ready!(ctx.get(f, 0..900)?))));
        assert!(ok.is_ok());
        let err = s.run(|ctx| {
            let a = ctx.get(f, 10_000..10_600)?;
            let b = ctx.get(f, 50_000..50_600)?;
            let (a, _b) = (ready!(a), ready!(b));
            Ok(Step::Ready(a))
        });
        assert!(matches!(err, Err(Error::Limit(_))));
    }

    #[test]
    fn adjacent_extents_are_stitched() {
        let bytes: Vec<u8> = (0..200u8).collect();
        let mut s = Session::new();
        s.policy.coalesce_gap = 0;
        let f = s.add_file(MemSource::new(bytes.clone()));
        s.run(|ctx| Ok(Step::Ready(ready!(ctx.get(f, 0..50)?))))
            .unwrap();
        s.run(|ctx| Ok(Step::Ready(ready!(ctx.get(f, 50..120)?))))
            .unwrap();
        let rounds = s.stats().rounds;
        let got = s
            .run(|ctx| Ok(Step::Ready(ready!(ctx.get(f, 40..110)?))))
            .unwrap();
        assert_eq!(&got[..], &bytes[40..110]);
        assert_eq!(s.stats().rounds, rounds);
    }
}
