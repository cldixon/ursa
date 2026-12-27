//! Giving memory a long read has freed back to the operating system
//! (URSA-231).
//!
//! An index build frees as much as it reads: every batch the scan decodes is
//! dropped once its edges are interned. The batches' buffers are a hundred
//! kilobytes or so each, and glibc's allocator keeps freed blocks of that
//! size for later allocations, in an arena per thread, rather than unmap
//! them. What comes after the read allocates few large arrays, which are
//! mapped apart and reuse none of it: a build of 32M edges with string ids
//! went on into its algorithm with 0.5 GB of freed memory still counted as the
//! process's, where the index itself was 0.3 GB.
//!
//! So a read gives it back as it goes ([`FreedMemory`]). Only under glibc:
//! elsewhere this does nothing.

/// The rows read between two times memory is given back. Each time takes 1 to
/// 10 ms, and the pages the read goes on to use again are faulted in anew: no
/// difference in CPU time was measured between this, four times as many rows
/// and never. The peak of a weighted read of 40M edges was 0.99, 1.07 and
/// 1.42 GB.
const ROWS: usize = 1 << 21;

/// The fewest rows a read gives memory back for at its end.
const MIN_ROWS: usize = 1 << 20;

/// Gives back the memory a read of many rows has freed, as it goes and at its
/// end.
#[derive(Default)]
pub(crate) struct FreedMemory {
    rows: usize,
    since: usize,
}

impl FreedMemory {
    /// `rows` more rows have been read, and their batches dropped.
    pub(crate) fn read(&mut self, rows: usize) {
        self.rows += rows;
        self.since += rows;
        if self.since >= ROWS {
            self.since = 0;
            give_back();
        }
    }

    /// The read is over.
    pub(crate) fn done(self) {
        if self.rows >= MIN_ROWS {
            give_back();
        }
    }
}

/// Return the free pages of every arena to the operating system.
fn give_back() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: `malloc_trim` may be called at any time from any thread; it
        // locks each arena in turn and touches free memory only.
        unsafe { libc::malloc_trim(0) };
    }
}
