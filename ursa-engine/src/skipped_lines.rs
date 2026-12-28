//! `read_csv(skip => n)`: the first `n` lines of each file are not data.
//!
//! DataFusion's CSV reader has no such option, and reads a file in ranges on
//! several threads, so a reader cannot count lines as it goes. The file is
//! instead read through [`SkippedLines`], a store that gives the bytes of a
//! file's first `n` lines as newlines: the reader passes empty lines over,
//! before a header too. Sizes and offsets stay those of the file, so listing,
//! ranges and what is cached of a file's metadata are unchanged.
//!
//! The store is registered under a scheme of its own ([`url_of`]), beside the
//! store it wraps, and only `read_csv(skip => n)` reads through it. Compressed
//! files are refused before it is used: their bytes are not lines.

use std::collections::HashMap;
use std::fmt;
use std::ops::Range;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use bytes::Bytes;
use datafusion::common::{DataFusionError, Result as DFResult};
use datafusion::datasource::listing::ListingTableUrl;
use datafusion::execution::runtime_env::RuntimeEnv;
use futures::stream::{BoxStream, StreamExt};
use object_store::path::Path;
use object_store::{
    CopyOptions, GetOptions, GetResult, GetResultPayload, ListResult, MultipartUpload, ObjectMeta,
    ObjectStore, ObjectStoreExt, PutMultipartOptions, PutOptions, PutPayload, PutResult,
    RenameOptions, Result,
};
use url::{Position, Url};

/// How much of a file is read at a time to find the end of its skipped lines.
const CHUNK: u64 = 64 << 10;

/// `url`, read without the first `lines` lines of each file: the same
/// location under a scheme whose store is a [`SkippedLines`] of `url`'s own
/// store, which must be registered already.
pub(crate) fn url_of(
    runtime: &RuntimeEnv,
    url: &ListingTableUrl,
    lines: usize,
) -> DFResult<ListingTableUrl> {
    let inner = runtime.object_store(url)?;
    let plain = url.get_url();
    let skipping = Url::parse(&format!("ursa-skip-{lines}+{plain}"))
        .map_err(|e| DataFusionError::Internal(format!("'{plain}' with lines skipped: {e}")))?;
    let base = Url::parse(&skipping[..Position::BeforePath])
        .map_err(|e| DataFusionError::Internal(format!("'{plain}' with lines skipped: {e}")))?;
    runtime.register_object_store(&base, Arc::new(SkippedLines::new(inner, lines)));
    ListingTableUrl::try_new(skipping, url.get_glob().clone())
}

/// A store whose files read as `inner`'s with their first `lines` lines
/// blank.
#[derive(Debug)]
pub(crate) struct SkippedLines {
    inner: Arc<dyn ObjectStore>,
    lines: usize,
    /// Where the skipped lines of each file end.
    ends: Mutex<HashMap<Path, u64>>,
}

impl fmt::Display for SkippedLines {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} without its first {} lines", self.inner, self.lines)
    }
}

impl SkippedLines {
    pub(crate) fn new(inner: Arc<dyn ObjectStore>, lines: usize) -> Self {
        Self {
            inner,
            lines,
            ends: Mutex::new(HashMap::new()),
        }
    }

    /// The offset of the first byte after the skipped lines of `location`: the
    /// file's size when it has no more lines than that.
    async fn end(&self, location: &Path) -> Result<u64> {
        let known = |ends: &Mutex<HashMap<Path, u64>>| {
            ends.lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(location)
                .copied()
        };
        if let Some(end) = known(&self.ends) {
            return Ok(end);
        }
        let size = self.inner.head(location).await?.size;
        let (mut at, mut left) = (0, self.lines);
        'file: while at < size && left > 0 {
            let chunk = self
                .inner
                .get_range(location, at..size.min(at + CHUNK))
                .await?;
            if chunk.is_empty() {
                break;
            }
            for (i, byte) in chunk.iter().enumerate() {
                if *byte == b'\n' {
                    left -= 1;
                    if left == 0 {
                        at += i as u64 + 1;
                        break 'file;
                    }
                }
            }
            at += chunk.len() as u64;
        }
        self.ends
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(location.clone(), at);
        Ok(at)
    }
}

/// `bytes`, which start at offset `start` of a file, with those before `end`
/// as newlines.
fn blanked(bytes: Bytes, start: u64, end: u64) -> Bytes {
    if start >= end {
        return bytes;
    }
    let blank = usize::try_from(end - start).map_or(bytes.len(), |n| n.min(bytes.len()));
    if blank == 0 {
        return bytes;
    }
    let mut out = Vec::with_capacity(bytes.len());
    out.resize(blank, b'\n');
    out.extend_from_slice(&bytes[blank..]);
    Bytes::from(out)
}

#[async_trait]
impl ObjectStore for SkippedLines {
    async fn put_opts(
        &self,
        location: &Path,
        payload: PutPayload,
        opts: PutOptions,
    ) -> Result<PutResult> {
        self.inner.put_opts(location, payload, opts).await
    }

    async fn put_multipart_opts(
        &self,
        location: &Path,
        opts: PutMultipartOptions,
    ) -> Result<Box<dyn MultipartUpload>> {
        self.inner.put_multipart_opts(location, opts).await
    }

    async fn get_opts(&self, location: &Path, options: GetOptions) -> Result<GetResult> {
        let head = options.head;
        let result = self.inner.get_opts(location, options).await?;
        if head {
            return Ok(result);
        }
        let end = self.end(location).await?;
        let (meta, range, attributes) = (
            result.meta.clone(),
            result.range.clone(),
            result.attributes.clone(),
        );
        // As a stream whatever the store gave: a local file would otherwise
        // be read by the reader itself, past this store.
        let mut at = range.start;
        let bytes = result.into_stream().map(move |chunk| {
            let chunk = chunk?;
            let start = at;
            at += chunk.len() as u64;
            Ok(blanked(chunk, start, end))
        });
        Ok(GetResult {
            payload: GetResultPayload::Stream(bytes.boxed()),
            meta,
            range,
            attributes,
        })
    }

    async fn get_ranges(&self, location: &Path, ranges: &[Range<u64>]) -> Result<Vec<Bytes>> {
        let end = self.end(location).await?;
        let read = self.inner.get_ranges(location, ranges).await?;
        Ok(read
            .into_iter()
            .zip(ranges)
            .map(|(bytes, range)| blanked(bytes, range.start, end))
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
        self.inner.copy_opts(from, to, options).await
    }

    async fn rename_opts(&self, from: &Path, to: &Path, options: RenameOptions) -> Result<()> {
        self.inner.rename_opts(from, to, options).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use object_store::memory::InMemory;

    async fn store(text: &str, lines: usize) -> (SkippedLines, Path) {
        let inner = Arc::new(InMemory::new());
        let path = Path::from("t.csv");
        inner
            .put(&path, text.as_bytes().to_vec().into())
            .await
            .unwrap();
        (SkippedLines::new(inner, lines), path)
    }

    #[tokio::test]
    async fn the_first_lines_read_as_newlines() {
        let (skipping, path) = store("title\r\n# note\na,b\n1,2\n", 2).await;
        let whole = skipping.get(&path).await.unwrap().bytes().await.unwrap();
        assert_eq!(whole, format!("{}a,b\n1,2\n", "\n".repeat(14)));
        // A range that starts inside the skipped lines, and one after them.
        let part = skipping.get_range(&path, 10..18).await.unwrap();
        assert_eq!(part, "\n\n\n\na,b\n");
        let part = skipping.get_ranges(&path, &[0..3, 16..20]).await.unwrap();
        assert_eq!(part, vec![Bytes::from("\n\n\n"), Bytes::from("b\n1,")]);
        assert_eq!(skipping.head(&path).await.unwrap().size, 22);
    }

    #[tokio::test]
    async fn a_file_with_fewer_lines_is_all_skipped() {
        let (skipping, path) = store("a,b\n1,2", 5).await;
        let whole = skipping.get(&path).await.unwrap().bytes().await.unwrap();
        assert_eq!(whole, "\n\n\n\n\n\n\n");
    }
}
