//! Where a table's files live: the few operations a graph table needs of an
//! object store.
//!
//! The one that carries the design is [`Store::put_if_absent`]: write an
//! object only if none has its name. On S3, R2, GCS and Azure that is a
//! `PUT` with `If-None-Match: *`; on a local disk it is `O_EXCL`. A table
//! commits by putting its next numbered manifest this way, so of two
//! writers racing for one number exactly one wins.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::error::{invalid, Error, Result};
use crate::io::{FileSource, MemSource, RangeSource};

/// A flat namespace of immutable objects (but for the one hint a table
/// overwrites, see [`crate::table`]).
pub trait Store: Send + Sync {
    /// The object's bytes, or [`Error::NotFound`].
    fn get(&self, name: &str) -> Result<Vec<u8>>;

    /// Write the object if no object has its name. `false` if one does:
    /// nothing was written.
    fn put_if_absent(&self, name: &str, bytes: &[u8]) -> Result<bool>;

    /// Write the object, replacing any with its name.
    fn put(&self, name: &str, bytes: &[u8]) -> Result<()>;

    /// The names that start with `prefix`, ascending.
    fn list(&self, prefix: &str) -> Result<Vec<String>>;

    /// Remove the object, if it is there.
    fn delete(&self, name: &str) -> Result<()>;

    /// A source of the object's byte ranges.
    fn source(&self, name: &str) -> Result<Box<dyn RangeSource>>;
}

impl<S: Store + ?Sized> Store for Arc<S> {
    fn get(&self, name: &str) -> Result<Vec<u8>> {
        (**self).get(name)
    }
    fn put_if_absent(&self, name: &str, bytes: &[u8]) -> Result<bool> {
        (**self).put_if_absent(name, bytes)
    }
    fn put(&self, name: &str, bytes: &[u8]) -> Result<()> {
        (**self).put(name, bytes)
    }
    fn list(&self, prefix: &str) -> Result<Vec<String>> {
        (**self).list(prefix)
    }
    fn delete(&self, name: &str) -> Result<()> {
        (**self).delete(name)
    }
    fn source(&self, name: &str) -> Result<Box<dyn RangeSource>> {
        (**self).source(name)
    }
}

/// A store in memory, for tests and for the browser.
#[derive(Debug, Default)]
pub struct MemStore {
    objects: Mutex<BTreeMap<String, Arc<Vec<u8>>>>,
}

impl MemStore {
    /// An empty store.
    pub fn new() -> Self {
        Self::default()
    }

    fn objects(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Arc<Vec<u8>>>> {
        self.objects.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Store for MemStore {
    fn get(&self, name: &str) -> Result<Vec<u8>> {
        self.objects()
            .get(name)
            .map(|b| b.to_vec())
            .ok_or_else(|| Error::NotFound(name.to_string()))
    }

    fn put_if_absent(&self, name: &str, bytes: &[u8]) -> Result<bool> {
        let mut objects = self.objects();
        if objects.contains_key(name) {
            return Ok(false);
        }
        objects.insert(name.to_string(), Arc::new(bytes.to_vec()));
        Ok(true)
    }

    fn put(&self, name: &str, bytes: &[u8]) -> Result<()> {
        self.objects()
            .insert(name.to_string(), Arc::new(bytes.to_vec()));
        Ok(())
    }

    fn list(&self, prefix: &str) -> Result<Vec<String>> {
        Ok(self
            .objects()
            .keys()
            .filter(|k| k.starts_with(prefix))
            .cloned()
            .collect())
    }

    fn delete(&self, name: &str) -> Result<()> {
        self.objects().remove(name);
        Ok(())
    }

    fn source(&self, name: &str) -> Result<Box<dyn RangeSource>> {
        let bytes = self
            .objects()
            .get(name)
            .cloned()
            .ok_or_else(|| Error::NotFound(name.to_string()))?;
        Ok(Box::new(MemSource(bytes)))
    }
}

/// A store that is a local directory. Object names are relative paths with
/// `/` between their parts.
#[derive(Debug, Clone)]
pub struct DirStore {
    root: PathBuf,
}

impl DirStore {
    /// The store at `root`, which is created if it is not there.
    pub fn new(root: impl AsRef<Path>) -> Result<Self> {
        fs::create_dir_all(root.as_ref())?;
        Ok(DirStore {
            root: root.as_ref().to_path_buf(),
        })
    }

    fn path(&self, name: &str) -> Result<PathBuf> {
        if name.is_empty()
            || name
                .split('/')
                .any(|p| p.is_empty() || p == "." || p == ".." || p.contains('\\'))
        {
            return Err(invalid!("{name:?} is not an object name"));
        }
        Ok(self.root.join(name))
    }

    fn walk(dir: &Path, prefix: &str, out: &mut Vec<String>) -> Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
            if entry.file_type()?.is_dir() {
                Self::walk(&entry.path(), &format!("{name}/"), out)?;
            } else {
                out.push(name);
            }
        }
        Ok(())
    }
}

/// A name for a temporary file beside `path` that no other write of this
/// process, or of another, uses.
fn temp_beside(path: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    path.with_extension(format!("tmp-{}-{n}", std::process::id()))
}

fn not_found(e: std::io::Error, name: &str) -> Error {
    if e.kind() == std::io::ErrorKind::NotFound {
        Error::NotFound(name.to_string())
    } else {
        Error::Io(e)
    }
}

impl Store for DirStore {
    fn get(&self, name: &str) -> Result<Vec<u8>> {
        fs::read(self.path(name)?).map_err(|e| not_found(e, name))
    }

    fn put_if_absent(&self, name: &str, bytes: &[u8]) -> Result<bool> {
        let path = self.path(name)?;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        // Write beside it and link into place, so that a reader never sees
        // half an object and a second writer of the name fails.
        let tmp = temp_beside(&path);
        {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(bytes)?;
            f.sync_all()?;
        }
        let linked = fs::hard_link(&tmp, &path);
        let _ = fs::remove_file(&tmp);
        match linked {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
            Err(e) => Err(Error::Io(e)),
        }
    }

    fn put(&self, name: &str, bytes: &[u8]) -> Result<()> {
        let path = self.path(name)?;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = temp_beside(&path);
        fs::write(&tmp, bytes)?;
        fs::rename(&tmp, &path)?;
        Ok(())
    }

    fn list(&self, prefix: &str) -> Result<Vec<String>> {
        let mut out = Vec::new();
        Self::walk(&self.root, "", &mut out)?;
        out.retain(|n| n.starts_with(prefix));
        out.sort();
        Ok(out)
    }

    fn delete(&self, name: &str) -> Result<()> {
        match fs::remove_file(self.path(name)?) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(Error::Io(e)),
        }
    }

    fn source(&self, name: &str) -> Result<Box<dyn RangeSource>> {
        let path = self.path(name)?;
        match FileSource::open(&path) {
            Ok(s) => Ok(Box::new(s)),
            Err(Error::Io(e)) => Err(not_found(e, name)),
            Err(e) => Err(e),
        }
    }
}
