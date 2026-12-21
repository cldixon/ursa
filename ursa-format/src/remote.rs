//! A [`RangeSource`] over an object store or an HTTP(S) URL (feature
//! `remote`).
//!
//! [`RemoteSource`] reads one immutable object with single-range GETs, all
//! the ranges of a round at once (section 8.2 of the spec: no multi-range
//! requests). It owns a small tokio runtime, so the blocking driver
//! [`Session::run`](crate::io::Session::run) works over a network unchanged;
//! the reader's core still does no I/O of its own.
//!
//! It learns the object's length with one `HEAD` when it is opened, unless
//! the caller already knows it (a manifest records every file's length), and
//! clamps each range to it: object stores answer a range past the end with
//! an error, not with a short read as the [`RangeSource`] contract asks.
//!
//! URLs: `s3://bucket/key` (credentials and region from the usual `AWS_*`
//! variables), `http://` and `https://` (any server that honours `Range`).

use std::ops::Range;
use std::sync::Arc;
use std::time::Instant;

use futures::future::try_join_all;
use object_store::aws::AmazonS3Builder;
use object_store::http::HttpBuilder;
use object_store::path::Path;
use object_store::{ClientOptions, ObjectStore, ObjectStoreExt};
use url::{Position, Url};

use crate::error::{Error, Result};
use crate::io::RangeSource;

/// A tokio runtime shared by every remote source of the process: two worker
/// threads are plenty to keep a round's requests in flight.
fn runtime() -> Result<&'static tokio::runtime::Runtime> {
    static RT: std::sync::OnceLock<std::result::Result<tokio::runtime::Runtime, String>> =
        std::sync::OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("ursa-format-io")
            .enable_all()
            .build()
            .map_err(|e| e.to_string())
    })
    .as_ref()
    .map_err(|e| {
        Error::Io(std::io::Error::other(format!(
            "cannot start a runtime: {e}"
        )))
    })
}

fn remote_err(what: &str, e: impl std::fmt::Display) -> Error {
    Error::Io(std::io::Error::other(format!("{what}: {e}")))
}

/// One object read by byte range over a network.
#[derive(Debug)]
pub struct RemoteSource {
    store: Arc<dyn ObjectStore>,
    path: Path,
    len: u64,
    /// The milliseconds `open` spent learning the length (0 if given).
    pub head_ms: f64,
}

/// A store for `url`'s scheme and authority, configured from the
/// environment, and the object's path in it. Stores are shared by every
/// object under one scheme and authority, so the files of a table (a base
/// and its deltas) share connections and pay for TLS once.
pub fn store_for(url: &str) -> Result<(Arc<dyn ObjectStore>, Path)> {
    static STORES: std::sync::Mutex<Vec<(String, Arc<dyn ObjectStore>)>> =
        std::sync::Mutex::new(Vec::new());
    let parsed = Url::parse(url).map_err(|e| Error::Invalid(format!("'{url}': {e}")))?;
    let path = Path::from_url_path(parsed.path()).map_err(|e| remote_err(url, e))?;
    let base = parsed[..Position::BeforePath].to_string();
    let mut stores = STORES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, store)) = stores.iter().find(|(b, _)| *b == base) {
        return Ok((Arc::clone(store), path));
    }
    let store: Arc<dyn ObjectStore> = match parsed.scheme() {
        "s3" | "s3a" => Arc::new(
            AmazonS3Builder::from_env()
                .with_url(base.as_str())
                .build()
                .map_err(|e| remote_err(url, e))?,
        ),
        "http" | "https" => Arc::new(
            HttpBuilder::new()
                .with_url(&parsed[..Position::BeforePath])
                .with_client_options(ClientOptions::new().with_allow_http(true))
                .build()
                .map_err(|e| remote_err(url, e))?,
        ),
        other => {
            return Err(Error::Invalid(format!(
                "'{other}://' is not a remote scheme; use s3://, http:// or https://"
            )))
        }
    };
    stores.push((base, Arc::clone(&store)));
    Ok((store, path))
}

impl RemoteSource {
    /// Open the object at `url`, with one `HEAD` to learn its length.
    pub fn open(url: &str) -> Result<Self> {
        let (store, path) = store_for(url)?;
        Self::with_store(store, path, None)
    }

    /// Open `path` in `store`. With `len` given nothing is sent until the
    /// first read.
    pub fn with_store(store: Arc<dyn ObjectStore>, path: Path, len: Option<u64>) -> Result<Self> {
        let (len, head_ms) = match len {
            Some(len) => (len, 0.0),
            None => {
                let t = Instant::now();
                let meta = runtime()?
                    .block_on(store.head(&path))
                    .map_err(|e| remote_err(path.as_ref(), e))?;
                (meta.size, t.elapsed().as_secs_f64() * 1e3)
            }
        };
        Ok(RemoteSource {
            store,
            path,
            len,
            head_ms,
        })
    }

    /// The object's length in bytes.
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Whether the object is empty.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl RangeSource for RemoteSource {
    fn read_ranges(&self, ranges: &[Range<u64>]) -> Result<Vec<Vec<u8>>> {
        let clamped: Vec<Range<u64>> = ranges
            .iter()
            .map(|r| {
                let start = r.start.min(self.len);
                start..r.end.min(self.len).max(start)
            })
            .collect();
        let gets = clamped.iter().map(|r| {
            let r = r.clone();
            let store = Arc::clone(&self.store);
            let path = self.path.clone();
            async move {
                if r.start == r.end {
                    return Ok(Vec::new());
                }
                let want = (r.end - r.start) as usize;
                let got = store
                    .get_range(&path, r.clone())
                    .await
                    .map_err(|e| remote_err(path.as_ref(), e))?;
                if got.len() != want {
                    return Err(remote_err(
                        path.as_ref(),
                        format!("asked for {want} bytes at {}, got {}", r.start, got.len()),
                    ));
                }
                Ok(got.to_vec())
            }
        });
        runtime()?.block_on(try_join_all(gets))
    }
}
