//! A local cache of remote files: their metadata and the bytes read from them
//! (URSA-156, URSA-157).
//!
//! Over object storage, round trips cost more than compute or bandwidth. A
//! query over remote Parquet asks each file for its size and ETag (a `HEAD`)
//! several times while it plans, then reads its footer and the column chunks
//! it needs; and a new `ursa` process, or a view replayed from a database,
//! does all of it again. [`CachedStore`] wraps the object store of a remote
//! URL (`https://`, `s3://`, `gs://`, `az://`) and keeps both, on disk, under
//! the user's cache directory:
//!
//! - **Metadata**: a file's size, modification time and ETag, as its `HEAD`
//!   gave them. They are trusted for `ursa.remote_metadata_ttl` seconds
//!   (default 300) before the file is asked again, by any process. 0 asks on
//!   every read, which costs one round trip per file per query (the files are
//!   asked at once, not one after another).
//! - **Data**: the bytes read, in blocks of [`BLOCK`] bytes, keyed by the
//!   file's URL and its ETag (or size and modification time when the server
//!   gives no ETag). A changed file has a new ETag, so its old blocks are
//!   never read; they are removed when the change is seen. A block missing
//!   from the cache is fetched with `If-Match` on the ETag the metadata gave,
//!   so a file that changed within the TTL is an error naming it, never a mix
//!   of two versions.
//!
//! The data blocks take at most `ursa.remote_cache_limit` bytes (default
//! 2GiB); past it the least recently used are removed. `SET
//! ursa.remote_cache = false` reads past the cache, as before. The directory
//! is `URSA_CACHE_DIR` if set, else `ursa/remote` under the platform's cache
//! directory (`$XDG_CACHE_HOME` or `~/.cache` on Linux, `~/Library/Caches` on
//! macOS, `%LOCALAPPDATA%` on Windows).
//!
//! Each block and metadata file is written to a temporary name and renamed,
//! so processes sharing the cache see whole files or none. Local files are
//! never wrapped. This module is native only: the browser build has no disk.

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::ops::Range;
use std::path::{Path as FsPath, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use bytes::{Bytes, BytesMut};
use chrono::DateTime;
use futures::stream::{self, BoxStream, StreamExt, TryStreamExt};
use object_store::path::Path;
use object_store::{
    Attributes, CopyOptions, GetOptions, GetResult, GetResultPayload, ListResult, MultipartUpload,
    ObjectMeta, ObjectStore, PutMultipartOptions, PutOptions, PutPayload, PutResult, RenameOptions,
    Result,
};

/// The size of a cached block: 1 MiB. A read fetches the blocks that cover
/// it, so a small range costs at most two blocks more than it asks for.
pub const BLOCK: u64 = 1 << 20;
/// The default `ursa.remote_cache_limit`: 2 GiB.
pub const DEFAULT_LIMIT: u64 = 2 << 30;
/// The default `ursa.remote_metadata_ttl`, in seconds.
pub const DEFAULT_TTL_SECS: u64 = 300;
/// How many block runs of one read are fetched at once.
const FETCH_CONCURRENCY: usize = 8;
/// How many blocks a whole-object read (a stream) fetches per step.
const STREAM_BLOCKS: u64 = 16;
/// The share of the limit eviction brings the cache down to, in percent.
const EVICT_TO_PERCENT: u64 = 90;

/// The cache's settings, shared by every store of the process. The session's
/// `ursa.remote_*` settings are copied here before each statement
/// ([`configure`]).
#[derive(Debug)]
struct Settings {
    enabled: AtomicBool,
    limit: AtomicU64,
    ttl_secs: AtomicU64,
}

static SETTINGS: Settings = Settings {
    enabled: AtomicBool::new(true),
    limit: AtomicU64::new(DEFAULT_LIMIT),
    ttl_secs: AtomicU64::new(DEFAULT_TTL_SECS),
};

/// Set the process's cache settings: whether to cache, the most bytes of
/// data to keep, and how long a file's metadata is trusted.
pub fn configure(enabled: bool, limit: u64, ttl_secs: u64) {
    SETTINGS.enabled.store(enabled, Ordering::Relaxed);
    SETTINGS.limit.store(limit, Ordering::Relaxed);
    SETTINGS.ttl_secs.store(ttl_secs, Ordering::Relaxed);
}

/// The statement being run, counted: metadata asked during a statement is
/// trusted for the rest of it, whatever the TTL, so `ursa.remote_metadata_ttl
/// = 0` asks each file once per statement, not once per read.
static STATEMENT: AtomicU64 = AtomicU64::new(0);

/// Mark the start of a statement (see [`STATEMENT`]).
pub fn new_statement() {
    STATEMENT.fetch_add(1, Ordering::Relaxed);
}

fn ttl() -> Duration {
    Duration::from_secs(SETTINGS.ttl_secs.load(Ordering::Relaxed))
}

/// The cache directory, or `None` if there is no place for one.
pub fn cache_dir() -> Option<&'static PathBuf> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        if let Some(dir) = std::env::var_os("URSA_CACHE_DIR").filter(|d| !d.is_empty()) {
            return Some(PathBuf::from(dir));
        }
        platform_cache_dir().map(|d| d.join("ursa").join("remote"))
    })
    .as_ref()
}

fn platform_cache_dir() -> Option<PathBuf> {
    let env = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if cfg!(windows) {
        return env("LOCALAPPDATA");
    }
    if cfg!(target_os = "macos") {
        return env("HOME").map(|h| h.join("Library").join("Caches"));
    }
    env("XDG_CACHE_HOME").or_else(|| env("HOME").map(|h| h.join(".cache")))
}

/// What the cache did in this process, for tests and diagnosis.
#[derive(Debug, Default)]
pub struct Counters {
    /// Metadata requests (`HEAD`s) sent to the remote store.
    pub heads: AtomicU64,
    /// Ranged data requests sent to the remote store.
    pub fetches: AtomicU64,
    /// Bytes fetched from the remote store.
    pub fetched_bytes: AtomicU64,
    /// Blocks read from the cache instead of the remote store.
    pub block_hits: AtomicU64,
}

/// The process's counters.
pub fn counters() -> &'static Counters {
    static COUNTERS: OnceLock<Counters> = OnceLock::new();
    COUNTERS.get_or_init(Counters::default)
}

/// A remote object store with a local cache in front of its reads (see the
/// module docs). Writes, listings and deletes go to the store as they are.
#[derive(Debug)]
pub struct CachedStore {
    inner: Arc<dyn ObjectStore>,
    /// The `scheme://authority` the store serves, which with an object's path
    /// is the object's key in the cache.
    base: String,
    /// Metadata seen by this process, by object path, with when it was asked.
    metadata: Mutex<HashMap<Path, Asked>>,
    /// The cache directory: `None` keeps metadata in memory only (tests).
    dir: Option<PathBuf>,
}

/// A file's metadata, when it was asked, and in which statement.
type Asked = (ObjectMeta, SystemTime, u64);

impl fmt::Display for CachedStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CachedStore({})", self.inner)
    }
}

impl CachedStore {
    /// `inner`, the store of `base` (`scheme://authority`), with the
    /// process's cache in front of it.
    pub fn new(inner: Arc<dyn ObjectStore>, base: &str) -> Self {
        Self::with_dir(inner, base, cache_dir().cloned())
    }

    /// [`CachedStore::new`] with its cache in `dir`.
    pub fn with_dir(inner: Arc<dyn ObjectStore>, base: &str, dir: Option<PathBuf>) -> Self {
        Self {
            inner,
            base: base.trim_end_matches('/').to_string(),
            metadata: Mutex::default(),
            dir,
        }
    }

    /// The store this one caches.
    pub fn inner(&self) -> &Arc<dyn ObjectStore> {
        &self.inner
    }

    fn active(&self) -> bool {
        self.dir.is_some() && SETTINGS.enabled.load(Ordering::Relaxed)
    }

    /// The directory of `location`'s entries.
    fn object_dir(&self, location: &Path) -> Option<PathBuf> {
        let url = format!("{}/{}", self.base, location);
        let hash = blake3::hash(url.as_bytes()).to_hex();
        self.dir.as_ref().map(|d| d.join(&hash.as_str()[..32]))
    }

    /// `location`'s metadata: from this process's memory or the disk cache if
    /// it was asked within the TTL, else from a `HEAD`.
    async fn meta(&self, location: &Path) -> Result<ObjectMeta> {
        let ttl = ttl();
        let now = SystemTime::now();
        let fresh = |at: SystemTime| now.duration_since(at).is_ok_and(|age| age < ttl);
        let statement = STATEMENT.load(Ordering::Relaxed);
        if let Some((meta, at, asked_in)) = self.lock_metadata().get(location) {
            if fresh(*at) || *asked_in == statement {
                return Ok(meta.clone());
            }
        }
        let dir = self.object_dir(location);
        let stored = dir.as_deref().and_then(|d| read_meta(d, location));
        if let Some((meta, at)) = &stored {
            if fresh(*at) {
                self.lock_metadata()
                    .insert(location.clone(), (meta.clone(), *at, statement));
                return Ok(meta.clone());
            }
        }
        counters().heads.fetch_add(1, Ordering::Relaxed);
        let meta = self
            .inner
            .get_opts(location, GetOptions::new().with_head(true))
            .await?
            .meta;
        if let Some(dir) = &dir {
            if let Some((old, _)) = &stored {
                if version_key(old) != version_key(&meta) {
                    // The file changed: its old blocks will never be read.
                    let _ = std::fs::remove_dir_all(dir.join(version_key(old)));
                }
            }
            write_meta(dir, &meta, now);
        }
        self.lock_metadata()
            .insert(location.clone(), (meta.clone(), now, statement));
        Ok(meta)
    }

    fn lock_metadata(&self) -> std::sync::MutexGuard<'_, HashMap<Path, Asked>> {
        self.metadata.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Forget `location`'s metadata, after the file was seen to change.
    fn forget(&self, location: &Path) {
        self.lock_metadata().remove(location);
        if let Some(dir) = self.object_dir(location) {
            let _ = std::fs::remove_file(dir.join("meta.json"));
        }
    }

    /// The bytes of each of `ranges` (all within the object `meta`), from
    /// cached blocks where there are some, fetching the rest.
    async fn read_ranges(&self, meta: &ObjectMeta, ranges: &[Range<u64>]) -> Result<Vec<Bytes>> {
        let dir = self
            .object_dir(&meta.location)
            .expect("only an active cache reads ranges")
            .join(version_key(meta));
        let wanted: BTreeSet<u64> = ranges
            .iter()
            .filter(|r| r.end > r.start)
            .flat_map(|r| (r.start / BLOCK)..r.end.div_ceil(BLOCK))
            .collect();
        let mut blocks: HashMap<u64, Bytes> = HashMap::with_capacity(wanted.len());
        let mut missing = Vec::new();
        for &index in &wanted {
            let expected = block_len(meta.size, index);
            match read_block(&dir.join(index.to_string()), expected) {
                Some(bytes) => {
                    counters().block_hits.fetch_add(1, Ordering::Relaxed);
                    blocks.insert(index, bytes);
                }
                None => missing.push(index),
            }
        }
        // Contiguous missing blocks are one request.
        let mut runs: Vec<Range<u64>> = Vec::new();
        for index in missing {
            match runs.last_mut() {
                Some(run) if run.end == index => run.end += 1,
                _ => runs.push(index..index + 1),
            }
        }
        let fetched: Vec<Vec<(u64, Bytes)>> = stream::iter(runs)
            .map(|run| self.fetch_run(meta, &dir, run))
            .buffer_unordered(FETCH_CONCURRENCY)
            .try_collect()
            .await?;
        let fetched: Vec<(u64, Bytes)> = fetched.into_iter().flatten().collect();
        let wrote = !fetched.is_empty();
        blocks.extend(fetched);
        if wrote {
            if let Some(root) = &self.dir {
                evict_if_needed(root);
            }
        }
        ranges
            .iter()
            .map(|r| Ok(slice_blocks(&blocks, r.clone())))
            .collect()
    }

    /// Fetch the blocks `run` of `meta`'s object in one request, keep each in
    /// `dir`, and return them.
    async fn fetch_run(
        &self,
        meta: &ObjectMeta,
        dir: &FsPath,
        run: Range<u64>,
    ) -> Result<Vec<(u64, Bytes)>> {
        let start = run.start * BLOCK;
        let end = (run.end * BLOCK).min(meta.size);
        let mut options = GetOptions::new().with_range(Some(start..end));
        // A weak ETag never matches `If-Match`'s strong comparison.
        options.if_match = meta.e_tag.clone().filter(|t| !t.starts_with("W/"));
        counters().fetches.fetch_add(1, Ordering::Relaxed);
        let result = match self.inner.get_opts(&meta.location, options).await {
            Ok(result) => result,
            Err(object_store::Error::Precondition { path, .. }) => {
                self.forget(&meta.location);
                return Err(object_store::Error::Generic {
                    store: "cache",
                    source: format!(
                        "'{}/{path}' changed while it was being read; run the query again",
                        self.base
                    )
                    .into(),
                });
            }
            Err(e) => return Err(e),
        };
        let bytes = result.bytes().await?;
        if bytes.len() as u64 != end - start {
            return Err(object_store::Error::Generic {
                store: "cache",
                source: format!(
                    "'{}/{}' returned {} bytes for bytes {start}..{end}; it may have changed \
                     while it was being read",
                    self.base,
                    meta.location,
                    bytes.len()
                )
                .into(),
            });
        }
        counters()
            .fetched_bytes
            .fetch_add(bytes.len() as u64, Ordering::Relaxed);
        let _ = std::fs::create_dir_all(dir);
        let mut out = Vec::with_capacity((run.end - run.start) as usize);
        for index in run {
            let from = (index * BLOCK - start) as usize;
            let to = from + block_len(meta.size, index) as usize;
            let block = bytes.slice(from..to);
            write_atomic(&dir.join(index.to_string()), &block);
            add_cached_bytes(block.len() as u64);
            out.push((index, block));
        }
        Ok(out)
    }

    /// A whole-object read, or one from an offset: streamed a few blocks at a
    /// time, each through the cache.
    fn stream_range(self: Arc<Self>, meta: ObjectMeta, range: Range<u64>) -> GetResultPayload {
        let step = STREAM_BLOCKS * BLOCK;
        let chunks = stream::iter(
            (range.start..range.end)
                .step_by(step as usize)
                .map(move |from| from..(from + step).min(range.end)),
        );
        let payload = chunks
            .then(move |chunk| {
                let store = Arc::clone(&self);
                let meta = meta.clone();
                async move {
                    let mut out = store.read_ranges(&meta, &[chunk]).await?;
                    Ok(out.pop().unwrap_or_default())
                }
            })
            .boxed();
        GetResultPayload::Stream(payload)
    }
}

/// The cache key of the version of an object `meta` describes: its ETag, or
/// with none its size and modification time.
fn version_key(meta: &ObjectMeta) -> String {
    let version = match &meta.e_tag {
        Some(tag) => format!("etag {tag}"),
        None => format!(
            "size {} modified {}",
            meta.size,
            meta.last_modified.timestamp_nanos_opt().unwrap_or(0)
        ),
    };
    blake3::hash(version.as_bytes()).to_hex()[..16].to_string()
}

/// The length of block `index` of an object of `size` bytes.
fn block_len(size: u64, index: u64) -> u64 {
    BLOCK.min(size.saturating_sub(index * BLOCK))
}

/// The bytes `range` of an object, from its blocks.
fn slice_blocks(blocks: &HashMap<u64, Bytes>, range: Range<u64>) -> Bytes {
    if range.end <= range.start {
        return Bytes::new();
    }
    let first = range.start / BLOCK;
    let last = (range.end - 1) / BLOCK;
    if first == last {
        let base = first * BLOCK;
        return blocks[&first].slice((range.start - base) as usize..(range.end - base) as usize);
    }
    let mut out = BytesMut::with_capacity((range.end - range.start) as usize);
    for index in first..=last {
        let base = index * BLOCK;
        let block = &blocks[&index];
        let from = range.start.saturating_sub(base) as usize;
        let to = ((range.end - base) as usize).min(block.len());
        out.extend_from_slice(&block[from..to]);
    }
    out.freeze()
}

/// A cached block, if it is there and whole; reading it marks it used.
fn read_block(path: &FsPath, expected: u64) -> Option<Bytes> {
    let data = std::fs::read(path).ok()?;
    if data.len() as u64 != expected {
        return None;
    }
    if let Ok(file) = std::fs::File::options().write(true).open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
    Some(Bytes::from(data))
}

/// Write `data` to `path` whole or not at all: to a temporary name, then
/// renamed. A failure leaves the cache without the entry, which costs only a
/// fetch later.
fn write_atomic(path: &FsPath, data: &[u8]) {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let Some(dir) = path.parent() else { return };
    let _ = std::fs::create_dir_all(dir);
    let tmp = dir.join(format!(
        ".tmp-{}-{}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    if std::fs::write(&tmp, data).is_ok() && std::fs::rename(&tmp, path).is_ok() {
        return;
    }
    let _ = std::fs::remove_file(&tmp);
}

fn unix_secs(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Keep `meta`, asked at `at`, in the object's directory `dir`.
fn write_meta(dir: &FsPath, meta: &ObjectMeta, at: SystemTime) {
    let json = serde_json::json!({
        "location": meta.location.to_string(),
        "size": meta.size,
        "last_modified_ns": meta.last_modified.timestamp_nanos_opt().unwrap_or(0),
        "e_tag": meta.e_tag,
        "version": meta.version,
        "checked": unix_secs(at),
    });
    write_atomic(&dir.join("meta.json"), json.to_string().as_bytes());
}

/// The metadata kept in `dir` for `location`, with when it was asked.
fn read_meta(dir: &FsPath, location: &Path) -> Option<(ObjectMeta, SystemTime)> {
    let text = std::fs::read_to_string(dir.join("meta.json")).ok()?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    if json["location"].as_str()? != location.as_ref() {
        return None;
    }
    let string = |k: &str| json[k].as_str().map(str::to_string);
    let meta = ObjectMeta {
        location: location.clone(),
        last_modified: DateTime::from_timestamp_nanos(json["last_modified_ns"].as_i64()?),
        size: json["size"].as_u64()?,
        e_tag: string("e_tag"),
        version: string("version"),
    };
    let at = UNIX_EPOCH + Duration::from_secs(json["checked"].as_u64()?);
    Some((meta, at))
}

/// The bytes of data blocks in the cache, as this process counts them:
/// scanned from the disk on first use, then added to as blocks are written.
static CACHED_BYTES: OnceLock<AtomicU64> = OnceLock::new();

fn cached_bytes(root: &FsPath) -> &'static AtomicU64 {
    CACHED_BYTES.get_or_init(|| AtomicU64::new(blocks_in(root).iter().map(|b| b.1).sum()))
}

fn add_cached_bytes(n: u64) {
    if let (Some(total), Some(_)) = (CACHED_BYTES.get(), cache_dir()) {
        total.fetch_add(n, Ordering::Relaxed);
    }
}

/// Every data block under `root`: its path, size and when it was last used.
fn blocks_in(root: &FsPath) -> Vec<(PathBuf, u64, SystemTime)> {
    let mut out = Vec::new();
    let read = |p: &FsPath| std::fs::read_dir(p).into_iter().flatten().flatten();
    for object in read(root) {
        for version in read(&object.path()) {
            if !version.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            for block in read(&version.path()) {
                if let Ok(m) = block.metadata() {
                    let used = m.modified().unwrap_or(UNIX_EPOCH);
                    out.push((block.path(), m.len(), used));
                }
            }
        }
    }
    out
}

/// Remove the least recently used blocks while the cache holds more than
/// `ursa.remote_cache_limit`.
fn evict_if_needed(root: &FsPath) {
    let limit = SETTINGS.limit.load(Ordering::Relaxed);
    let total = cached_bytes(root);
    if total.load(Ordering::Relaxed) <= limit {
        return;
    }
    let mut blocks = blocks_in(root);
    let mut size: u64 = blocks.iter().map(|b| b.1).sum();
    blocks.sort_by_key(|b| b.2);
    let target = limit / 100 * EVICT_TO_PERCENT;
    for (path, len, _) in blocks {
        if size <= target {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            size -= len;
        }
    }
    total.store(size, Ordering::Relaxed);
}

#[async_trait]
impl ObjectStore for CachedStore {
    async fn put_opts(
        &self,
        location: &Path,
        payload: PutPayload,
        opts: PutOptions,
    ) -> Result<PutResult> {
        self.lock_metadata().remove(location);
        self.inner.put_opts(location, payload, opts).await
    }

    async fn put_multipart_opts(
        &self,
        location: &Path,
        opts: PutMultipartOptions,
    ) -> Result<Box<dyn MultipartUpload>> {
        self.lock_metadata().remove(location);
        self.inner.put_multipart_opts(location, opts).await
    }

    async fn get_opts(&self, location: &Path, options: GetOptions) -> Result<GetResult> {
        let conditional = options.if_match.is_some()
            || options.if_none_match.is_some()
            || options.if_modified_since.is_some()
            || options.if_unmodified_since.is_some()
            || options.version.is_some();
        if !self.active() || conditional {
            return self.inner.get_opts(location, options).await;
        }
        let meta = self.meta(location).await?;
        if options.head {
            return Ok(GetResult {
                payload: GetResultPayload::Stream(stream::empty().boxed()),
                range: 0..meta.size,
                meta,
                attributes: Attributes::default(),
            });
        }
        let range = match &options.range {
            None => 0..meta.size,
            Some(r) => r
                .as_range(meta.size)
                .map_err(|e| object_store::Error::Generic {
                    store: "cache",
                    source: Box::new(e),
                })?,
        };
        let small = range.end - range.start <= STREAM_BLOCKS * BLOCK;
        let payload = if small {
            let bytes = self
                .read_ranges(&meta, std::slice::from_ref(&range))
                .await?
                .pop()
                .unwrap_or_default();
            GetResultPayload::Stream(stream::once(async move { Ok(bytes) }).boxed())
        } else {
            // `self` is borrowed; a stream outlives the call, so it holds a
            // store of its own that shares the cache on disk.
            let store = Arc::new(CachedStore {
                inner: Arc::clone(&self.inner),
                base: self.base.clone(),
                metadata: Mutex::default(),
                dir: self.dir.clone(),
            });
            store.stream_range(meta.clone(), range.clone())
        };
        Ok(GetResult {
            payload,
            meta,
            range,
            attributes: Attributes::default(),
        })
    }

    async fn get_ranges(&self, location: &Path, ranges: &[Range<u64>]) -> Result<Vec<Bytes>> {
        if !self.active() {
            return self.inner.get_ranges(location, ranges).await;
        }
        let meta = self.meta(location).await?;
        for r in ranges {
            if r.start > r.end || r.end > meta.size {
                // Let the store say what is wrong with the range.
                return self.inner.get_ranges(location, ranges).await;
            }
        }
        self.read_ranges(&meta, ranges).await
    }

    fn delete_stream(
        &self,
        locations: BoxStream<'static, Result<Path>>,
    ) -> BoxStream<'static, Result<Path>> {
        self.inner.delete_stream(locations)
    }

    fn list(&self, prefix: Option<&Path>) -> BoxStream<'static, Result<ObjectMeta>> {
        self.inner.list(prefix)
    }

    fn list_with_offset(
        &self,
        prefix: Option<&Path>,
        offset: &Path,
    ) -> BoxStream<'static, Result<ObjectMeta>> {
        self.inner.list_with_offset(prefix, offset)
    }

    async fn list_with_delimiter(&self, prefix: Option<&Path>) -> Result<ListResult> {
        self.inner.list_with_delimiter(prefix).await
    }

    async fn copy_opts(&self, from: &Path, to: &Path, options: CopyOptions) -> Result<()> {
        self.lock_metadata().remove(to);
        self.inner.copy_opts(from, to, options).await
    }

    async fn rename_opts(&self, from: &Path, to: &Path, options: RenameOptions) -> Result<()> {
        self.lock_metadata().remove(from);
        self.lock_metadata().remove(to);
        self.inner.rename_opts(from, to, options).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use object_store::memory::InMemory;
    use object_store::ObjectStoreExt;
    use std::sync::atomic::AtomicUsize;

    /// An in-memory store that counts the requests it is sent.
    #[derive(Debug, Default)]
    struct Counting {
        inner: InMemory,
        heads: AtomicUsize,
        gets: AtomicUsize,
    }

    impl fmt::Display for Counting {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("Counting")
        }
    }

    #[async_trait]
    impl ObjectStore for Counting {
        async fn put_opts(&self, l: &Path, p: PutPayload, o: PutOptions) -> Result<PutResult> {
            self.inner.put_opts(l, p, o).await
        }
        async fn put_multipart_opts(
            &self,
            l: &Path,
            o: PutMultipartOptions,
        ) -> Result<Box<dyn MultipartUpload>> {
            self.inner.put_multipart_opts(l, o).await
        }
        async fn get_opts(&self, l: &Path, o: GetOptions) -> Result<GetResult> {
            if o.head {
                self.heads.fetch_add(1, Ordering::SeqCst);
            } else {
                self.gets.fetch_add(1, Ordering::SeqCst);
            }
            self.inner.get_opts(l, o).await
        }
        fn delete_stream(
            &self,
            l: BoxStream<'static, Result<Path>>,
        ) -> BoxStream<'static, Result<Path>> {
            self.inner.delete_stream(l)
        }
        fn list(&self, p: Option<&Path>) -> BoxStream<'static, Result<ObjectMeta>> {
            self.inner.list(p)
        }
        async fn list_with_delimiter(&self, p: Option<&Path>) -> Result<ListResult> {
            self.inner.list_with_delimiter(p).await
        }
        async fn copy_opts(&self, f: &Path, t: &Path, o: CopyOptions) -> Result<()> {
            self.inner.copy_opts(f, t, o).await
        }
    }

    fn data(len: usize) -> Bytes {
        Bytes::from((0..len).map(|i| (i * 7 % 251) as u8).collect::<Vec<_>>())
    }

    #[tokio::test]
    async fn a_second_read_sends_no_requests_and_a_new_etag_reads_again() {
        let dir = tempfile::tempdir().unwrap();
        let remote = Arc::new(Counting::default());
        let path = Path::from("t/year=2026/data.parquet");
        let body = data((3 * BLOCK + 1000) as usize);
        remote.put(&path, body.clone().into()).await.unwrap();
        let open = || {
            CachedStore::with_dir(
                Arc::clone(&remote) as _,
                "https://example.com",
                Some(dir.path().to_path_buf()),
            )
        };
        let store = open();
        let ranges = [10..20, BLOCK - 5..BLOCK + 5, 2 * BLOCK..2 * BLOCK + 1000];
        let got = store.get_ranges(&path, &ranges).await.unwrap();
        for (r, g) in ranges.iter().zip(&got) {
            assert_eq!(g, &body.slice(r.start as usize..r.end as usize));
        }
        // One HEAD, and the three blocks in one request.
        assert_eq!(remote.heads.load(Ordering::SeqCst), 1);
        assert_eq!(remote.gets.load(Ordering::SeqCst), 1);

        // A new store (a new process) over the same cache: no requests at all.
        let again = open();
        let got = again.get_range(&path, 5..2 * BLOCK + 9).await.unwrap();
        assert_eq!(got, body.slice(5..(2 * BLOCK + 9) as usize));
        assert_eq!(again.head(&path).await.unwrap().size, body.len() as u64);
        assert_eq!(remote.heads.load(Ordering::SeqCst), 1);
        assert_eq!(remote.gets.load(Ordering::SeqCst), 1);

        // The file changes. Within the TTL its old metadata is trusted, and a
        // block not cached yet is an error naming the file, not a mix of two
        // versions.
        let changed = data(3000);
        remote.put(&path, changed.clone().into()).await.unwrap();
        let err = open()
            .get_range(&path, 3 * BLOCK..3 * BLOCK + 10)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("changed while it was being read"), "{err}");
        // That forgot the metadata: the next read asks again and reads the
        // new version.
        let got = open().get_range(&path, 0..3000).await.unwrap();
        assert_eq!(got, changed);
        assert_eq!(remote.heads.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn blocks_slice_into_ranges() {
        let body = data((2 * BLOCK + 10) as usize);
        let blocks: HashMap<u64, Bytes> = (0..3)
            .map(|i| {
                let from = (i * BLOCK) as usize;
                let to = (from + BLOCK as usize).min(body.len());
                (i, body.slice(from..to))
            })
            .collect();
        for r in [
            0..1,
            BLOCK - 1..BLOCK + 1,
            3..2 * BLOCK + 10,
            2 * BLOCK..2 * BLOCK + 10,
        ] {
            assert_eq!(
                slice_blocks(&blocks, r.clone()),
                body.slice(r.start as usize..r.end as usize)
            );
        }
        assert_eq!(block_len(2 * BLOCK + 10, 2), 10);
    }
}
