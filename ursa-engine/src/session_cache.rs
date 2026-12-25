//! The browser build's cache of remote files, in memory.
//!
//! The native build keeps remote metadata and bytes on disk
//! ([`crate::remote_cache`]); the browser has no disk, and had no cache at
//! all. Every scan of a remote file then asked the server again: a `HEAD`
//! for its size and ranged `GET`s for its footer and pages. A statement that
//! scans the same small file many times (a `LATERAL` call of a graph
//! algorithm per row reads the graph's tables each time) sent thousands of
//! requests for a handful of distinct answers: 7,510 for one airlines query
//! of 28, which took three minutes on the live site, where each request is a
//! round trip, and five seconds natively.
//!
//! [`SessionCachedStore`] wraps the `http(s)://` store of a session:
//!
//! - **Metadata**: a file's size, modification time and ETag are asked once
//!   per statement ([`new_statement`]). A later statement asks again, so a
//!   file that changed is seen at the next statement, as before.
//! - **Data**: a file of at most [`SMALL_FILE`] bytes is read whole on its
//!   first read and every range is then cut from it, for as long as its
//!   metadata is unchanged. Larger files are read from the server by range,
//!   as before. The files kept take at most [`LIMIT`] bytes together; a file
//!   that would pass it empties the cache first.
//!
//! The cache lives as long as the store, which is the session's: Reset, or a
//! new page, starts without it. Conditional reads and writes go past it.
//! The module builds on every target so that its tests run natively; only
//! the browser build wraps its stores in it.

use std::collections::HashMap;
use std::fmt;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use bytes::Bytes;
use futures::stream::{self, BoxStream, StreamExt};
use object_store::path::Path;
use object_store::{
    Attributes, CopyOptions, GetOptions, GetResult, GetResultPayload, ListResult, MultipartUpload,
    ObjectMeta, ObjectStore, ObjectStoreExt, PutMultipartOptions, PutOptions, PutPayload,
    PutResult, RenameOptions, Result,
};

/// The largest file kept whole: 8 MiB. The Shell's samples are under 5 MB.
pub const SMALL_FILE: u64 = 8 << 20;
/// The most bytes kept, over every file of a store: 128 MiB.
pub const LIMIT: u64 = 128 << 20;

/// The statement being run: metadata asked during it is trusted until the
/// next one starts.
static STATEMENT: AtomicU64 = AtomicU64::new(0);

/// Mark the start of a statement (see [`STATEMENT`]).
pub fn new_statement() {
    STATEMENT.fetch_add(1, Ordering::Relaxed);
}

/// What is known of one file.
#[derive(Debug, Clone)]
struct Entry {
    meta: ObjectMeta,
    /// The statement the metadata was asked in.
    statement: u64,
    /// The whole file, once read, if it is small.
    bytes: Option<Bytes>,
}

/// An object store whose metadata and small files are kept in memory.
#[derive(Debug)]
pub struct SessionCachedStore {
    inner: Arc<dyn ObjectStore>,
    files: Mutex<HashMap<Path, Entry>>,
}

impl fmt::Display for SessionCachedStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SessionCached({})", self.inner)
    }
}

/// True if two answers describe the same version of a file.
fn same_version(a: &ObjectMeta, b: &ObjectMeta) -> bool {
    a.size == b.size && a.e_tag == b.e_tag && a.last_modified == b.last_modified
}

impl SessionCachedStore {
    pub fn new(inner: Arc<dyn ObjectStore>) -> Self {
        Self {
            inner,
            files: Mutex::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<Path, Entry>> {
        self.files.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The file's metadata: what this statement was already told, else a
    /// `HEAD`. Bytes kept of another version of the file are dropped.
    async fn meta(&self, location: &Path) -> Result<ObjectMeta> {
        let statement = STATEMENT.load(Ordering::Relaxed);
        if let Some(entry) = self.lock().get(location) {
            if entry.statement == statement {
                return Ok(entry.meta.clone());
            }
        }
        let meta = match self.inner.head(location).await {
            Ok(meta) => meta,
            Err(e) => {
                self.lock().remove(location);
                return Err(e);
            }
        };
        let mut files = self.lock();
        let bytes = files
            .get(location)
            .filter(|old| same_version(&old.meta, &meta))
            .and_then(|old| old.bytes.clone());
        files.insert(
            location.clone(),
            Entry {
                meta: meta.clone(),
                statement,
                bytes,
            },
        );
        Ok(meta)
    }

    /// The whole of a small file: from memory, else read once and kept.
    /// `None` for a file too large to keep.
    async fn whole(&self, meta: &ObjectMeta) -> Result<Option<Bytes>> {
        if meta.size > SMALL_FILE {
            return Ok(None);
        }
        if let Some(bytes) = self
            .lock()
            .get(&meta.location)
            .and_then(|e| e.bytes.clone())
        {
            return Ok(Some(bytes));
        }
        let got = self
            .inner
            .get_opts(&meta.location, GetOptions::default())
            .await?;
        let read = got.meta.clone();
        let bytes = got.bytes().await?;
        if !same_version(&read, meta) || bytes.len() as u64 != meta.size {
            // The file changed since its metadata was asked: what was read is
            // of another version. Forget both, and let the server answer.
            self.lock().remove(&meta.location);
            return Ok(None);
        }
        let mut files = self.lock();
        let kept: u64 = files
            .values()
            .filter_map(|e| e.bytes.as_ref())
            .map(|b| b.len() as u64)
            .sum();
        if kept + meta.size > LIMIT {
            for entry in files.values_mut() {
                entry.bytes = None;
            }
        }
        if let Some(entry) = files.get_mut(&meta.location) {
            entry.bytes = Some(bytes.clone());
        }
        Ok(Some(bytes))
    }

    fn forget(&self, location: &Path) {
        self.lock().remove(location);
    }
}

#[async_trait]
impl ObjectStore for SessionCachedStore {
    async fn put_opts(
        &self,
        location: &Path,
        payload: PutPayload,
        opts: PutOptions,
    ) -> Result<PutResult> {
        self.forget(location);
        self.inner.put_opts(location, payload, opts).await
    }

    async fn put_multipart_opts(
        &self,
        location: &Path,
        opts: PutMultipartOptions,
    ) -> Result<Box<dyn MultipartUpload>> {
        self.forget(location);
        self.inner.put_multipart_opts(location, opts).await
    }

    async fn get_opts(&self, location: &Path, options: GetOptions) -> Result<GetResult> {
        let conditional = options.if_match.is_some()
            || options.if_none_match.is_some()
            || options.if_modified_since.is_some()
            || options.if_unmodified_since.is_some()
            || options.version.is_some();
        if conditional {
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
            Some(r) => match r.as_range(meta.size) {
                Ok(range) => range,
                // Let the store say what is wrong with the range.
                Err(_) => return self.inner.get_opts(location, options).await,
            },
        };
        let Some(whole) = self.whole(&meta).await? else {
            return self.inner.get_opts(location, options).await;
        };
        let bytes = whole.slice(range.start as usize..range.end as usize);
        Ok(GetResult {
            payload: GetResultPayload::Stream(stream::once(async move { Ok(bytes) }).boxed()),
            meta,
            range,
            attributes: Attributes::default(),
        })
    }

    async fn get_ranges(&self, location: &Path, ranges: &[Range<u64>]) -> Result<Vec<Bytes>> {
        let meta = self.meta(location).await?;
        if ranges.iter().any(|r| r.start > r.end || r.end > meta.size) {
            // Let the store say what is wrong with the range.
            return self.inner.get_ranges(location, ranges).await;
        }
        let Some(whole) = self.whole(&meta).await? else {
            return self.inner.get_ranges(location, ranges).await;
        };
        Ok(ranges
            .iter()
            .map(|r| whole.slice(r.start as usize..r.end as usize))
            .collect())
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
        self.forget(to);
        self.inner.copy_opts(from, to, options).await
    }

    async fn rename_opts(&self, from: &Path, to: &Path, options: RenameOptions) -> Result<()> {
        self.forget(from);
        self.forget(to);
        self.inner.rename_opts(from, to, options).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use object_store::memory::InMemory;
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

    fn data(len: usize, salt: usize) -> Bytes {
        Bytes::from(
            (0..len)
                .map(|i| ((i + salt) * 7 % 251) as u8)
                .collect::<Vec<_>>(),
        )
    }

    fn counts(remote: &Counting) -> (usize, usize) {
        (
            remote.heads.load(Ordering::SeqCst),
            remote.gets.load(Ordering::SeqCst),
        )
    }

    // The tests share STATEMENT with each other and run at once, so each
    // starts statements only by its own calls and compares counts it took
    // itself: a statement another test starts can add a HEAD, never a wrong
    // byte. Counts are therefore read as "at most" where that could happen.

    #[tokio::test]
    async fn a_small_file_is_read_once_however_often_it_is_scanned() {
        let remote = Arc::new(Counting::default());
        let path = Path::from("usecases/airlines/edges.parquet");
        let body = data(300_000, 0);
        remote.put(&path, body.clone().into()).await.unwrap();
        let store = SessionCachedStore::new(Arc::clone(&remote) as _);

        for _ in 0..500 {
            let meta = store.head(&path).await.unwrap();
            assert_eq!(meta.size, 300_000);
            let got = store
                .get_ranges(&path, &[0..4, 299_000..300_000, 1000..5000])
                .await
                .unwrap();
            assert_eq!(got[0], body.slice(0..4));
            assert_eq!(got[1], body.slice(299_000..300_000));
            assert_eq!(got[2], body.slice(1000..5000));
            let tail = store.get_range(&path, 17_000..17_500).await.unwrap();
            assert_eq!(tail, body.slice(17_000..17_500));
        }
        let whole = store.get(&path).await.unwrap().bytes().await.unwrap();
        assert_eq!(whole, body);
        let (heads, gets) = counts(&remote);
        // One read of the file; a HEAD per statement seen, of which this test
        // started none.
        assert_eq!(gets, 1, "{gets} GETs");
        assert!(heads < 20, "{heads} HEADs");
    }

    #[tokio::test]
    async fn a_changed_file_is_read_again_at_the_next_statement() {
        let remote = Arc::new(Counting::default());
        let path = Path::from("data/nodes.parquet");
        remote.put(&path, data(1000, 0).into()).await.unwrap();
        let store = SessionCachedStore::new(Arc::clone(&remote) as _);
        assert_eq!(
            store.get_range(&path, 0..10).await.unwrap(),
            data(1000, 0).slice(0..10)
        );

        // The same size, other bytes: only the ETag tells them apart.
        remote.put(&path, data(1000, 3).into()).await.unwrap();
        new_statement();
        assert_eq!(
            store.get_range(&path, 0..10).await.unwrap(),
            data(1000, 3).slice(0..10)
        );
        assert_eq!(
            store.get(&path).await.unwrap().bytes().await.unwrap(),
            data(1000, 3)
        );
    }

    #[tokio::test]
    async fn a_large_file_is_read_by_range_and_only_its_metadata_kept() {
        let remote = Arc::new(Counting::default());
        let path = Path::from("data/rmat.parquet");
        let body = data(SMALL_FILE as usize + 1, 1);
        remote.put(&path, body.clone().into()).await.unwrap();
        let store = SessionCachedStore::new(Arc::clone(&remote) as _);
        for _ in 0..3 {
            let got = store.get_range(&path, 100..200).await.unwrap();
            assert_eq!(got, body.slice(100..200));
        }
        let (_, gets) = counts(&remote);
        assert_eq!(gets, 3);
        assert!(store.lock().get(&path).unwrap().bytes.is_none());
    }

    #[tokio::test]
    async fn a_missing_file_and_a_range_past_the_end_are_answered_by_the_store() {
        let remote = Arc::new(Counting::default());
        let store = SessionCachedStore::new(Arc::clone(&remote) as _);
        let missing = Path::from("no/such.parquet");
        assert!(matches!(
            store.head(&missing).await,
            Err(object_store::Error::NotFound { .. })
        ));
        let path = Path::from("data/small.csv");
        remote.put(&path, data(100, 0).into()).await.unwrap();
        // The in-memory store cuts a range past the end short; whatever the
        // store answers is passed on, and nothing wrong is kept.
        let range = 50..200;
        let past = remote.get_ranges(&path, std::slice::from_ref(&range)).await;
        let ours = store.get_ranges(&path, std::slice::from_ref(&range)).await;
        assert_eq!(past.is_ok(), ours.is_ok());
        if let (Ok(past), Ok(ours)) = (past, ours) {
            assert_eq!(past, ours);
        }
        assert_eq!(
            store.get_range(&path, 50..100).await.unwrap(),
            data(100, 0).slice(50..100)
        );
    }

    #[tokio::test]
    async fn a_write_through_the_store_forgets_the_file() {
        let remote = Arc::new(Counting::default());
        let path = Path::from("out/result.csv");
        remote.put(&path, data(10, 0).into()).await.unwrap();
        let store = SessionCachedStore::new(Arc::clone(&remote) as _);
        assert_eq!(store.head(&path).await.unwrap().size, 10);
        store.put(&path, data(20, 5).into()).await.unwrap();
        assert_eq!(store.head(&path).await.unwrap().size, 20);
        assert_eq!(
            store.get(&path).await.unwrap().bytes().await.unwrap(),
            data(20, 5)
        );
    }
}
