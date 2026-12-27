//! An adjacency's edge ids, built only when something reads them (#170).
//!
//! `edge_ids[k]` is the original edge row of CSR slot `k`. Only a kernel that
//! goes back to the rows reads it: a weight gather, an edge mask, an edge's
//! row in a result. An unweighted, unmasked pipeline (degree, PageRank,
//! components, BFS, triangles, label propagation over the whole graph) never
//! does, yet the array costs 4 B/edge in each built direction.
//!
//! So an [`EdgeIds`] is either built, or knows how to build itself on first
//! read, and caches what it built:
//!
//! - **identity**: rows already grouped by source (an edge list sorted by
//!   source) have `edge_ids[k] == k`, which costs nothing to rebuild (#155);
//! - **from the rows' sources**: a [`RowSource`] reads back the source of
//!   every row, and the build's stable counting sort is replayed over it
//!   (within a node's segment, its rows in row order);
//! - **the transpose of the out-adjacency's**: an in-adjacency's edge ids
//!   are each target's rows in row order, read off the out-adjacency, or
//!   counted off the rows' targets when the build kept those too (URSA-73).
//!
//! What any of them builds is exactly the array an eager build gives, so a
//! result never depends on whether the ids were built eagerly or late.

use std::fmt;
use std::ops::Deref;
use std::sync::{Arc, OnceLock};

use arrow::buffer::ScalarBuffer;

/// Reads back the source endpoint of every edge row, in row order, as the
/// dense ids the topology was built from (before any locality relabel): what
/// rebuilding an out-adjacency's edge ids needs (see [`EdgeIds`]).
///
/// Read whole when the out-adjacency's ids are built, and streamed a block
/// at a time when the in-adjacency is (its row order, and later its ids):
/// see [`transpose_rows`].
pub trait RowSource: Send + Sync {
    /// The number of rows.
    fn len(&self) -> usize;

    /// Whether there are no rows.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The sources of rows `start..start + out.len()`, into `out`.
    ///
    /// # Panics
    ///
    /// May panic if the rows can no longer be read (a spill file's read
    /// failing): there is no result to fall back on.
    fn read(&self, start: usize, out: &mut [u32]);

    /// The source of every row, in row order.
    fn sources(&self) -> Vec<u32> {
        let mut out = vec![0u32; self.len()];
        self.read(0, &mut out);
        out
    }
}

/// What a build does with its rows' sources (see
/// [`Topology::build_with_rows`]): keeps them somewhere it can read them back
/// from, and returns that, or returns `None` to have the edge ids built now.
///
/// [`Topology::build_with_rows`]: crate::topology::Topology::build_with_rows
pub type KeepRows<'a> = dyn FnMut(&[u32]) -> Option<Arc<dyn RowSource>> + 'a;

/// The rows' sources, held in memory: no saving, but the reference a test
/// compares a spilled source with.
impl RowSource for Vec<u32> {
    fn len(&self) -> usize {
        Vec::len(self)
    }

    fn read(&self, start: usize, out: &mut [u32]) {
        out.copy_from_slice(&self[start..start + out.len()]);
    }
}

/// The rows' sources written to an anonymous temporary file (created in
/// [`std::env::temp_dir`] and unlinked at once, so it is removed when the
/// last handle closes, even on a crash), read back on demand.
#[cfg(unix)]
#[derive(Debug)]
pub struct SpilledRows {
    file: std::fs::File,
    len: usize,
}

#[cfg(unix)]
impl SpilledRows {
    /// Write `sources` to a fresh temporary file. An error (no temporary
    /// directory, a full disk) leaves nothing behind, and the caller keeps
    /// the ids in memory instead.
    pub fn write(sources: &[u32]) -> std::io::Result<SpilledRows> {
        Self::write_in(&std::env::temp_dir(), sources)
    }

    /// The bytes one write or read call moves, at most.
    const PIECE: usize = 4 << 20;

    /// [`Self::write`], in the directory `dir`.
    pub fn write_in(dir: &std::path::Path, sources: &[u32]) -> std::io::Result<SpilledRows> {
        use std::io::Write;
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let path = dir.join(format!(
            "ursa-edge-rows-{}-{}-{nanos}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)?;
        // Unlinked now: the open handle keeps the data until it is dropped.
        let removed = std::fs::remove_file(&path);
        // The file is little-endian. On a little-endian machine that is the
        // slice as it lies in memory, so it is written as it is, a few MiB a
        // call, with no copy and no conversion: the spill runs on one thread
        // inside the build (URSA-72).
        let mut writer = &file;
        if cfg!(target_endian = "little") {
            // SAFETY: a `u32` is four initialized bytes, and the view spans
            // the slice exactly.
            let bytes: &[u8] = unsafe {
                std::slice::from_raw_parts(sources.as_ptr().cast(), size_of_val(sources))
            };
            for piece in bytes.chunks(Self::PIECE) {
                writer.write_all(piece)?;
            }
        } else {
            let mut bytes = Vec::with_capacity(Self::PIECE);
            for chunk in sources.chunks(Self::PIECE / 4) {
                bytes.clear();
                bytes.extend(chunk.iter().flat_map(|s| s.to_le_bytes()));
                writer.write_all(&bytes)?;
            }
        }
        removed?;
        Ok(SpilledRows {
            file,
            len: sources.len(),
        })
    }
}

#[cfg(unix)]
impl RowSource for SpilledRows {
    fn len(&self) -> usize {
        self.len
    }

    fn read(&self, start: usize, out: &mut [u32]) {
        use std::os::unix::fs::FileExt;
        assert!(
            start + out.len() <= self.len,
            "reading past the spilled rows"
        );
        // Little-endian values are read straight into `out` (URSA-72).
        if cfg!(target_endian = "little") {
            // SAFETY: any four bytes are a `u32`, and the view spans `out`
            // exactly.
            let bytes: &mut [u8] = unsafe {
                std::slice::from_raw_parts_mut(out.as_mut_ptr().cast(), size_of_val(out))
            };
            for (i, piece) in bytes.chunks_mut(Self::PIECE).enumerate() {
                self.file
                    .read_exact_at(piece, (start * 4 + i * Self::PIECE) as u64)
                    .unwrap_or_else(|e| panic!("reading back the spilled edge rows failed: {e}"));
            }
            return;
        }
        const PER: usize = SpilledRows::PIECE / 4;
        let mut bytes = vec![0u8; out.len().min(PER) * 4];
        for (i, chunk) in out.chunks_mut(PER).enumerate() {
            let buf = &mut bytes[..chunk.len() * 4];
            self.file
                .read_exact_at(buf, ((start + i * PER) * 4) as u64)
                .unwrap_or_else(|e| panic!("reading back the spilled edge rows failed: {e}"));
            for (v, b) in chunk.iter_mut().zip(buf.chunks_exact(4)) {
                *v = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            }
        }
    }
}

/// Ids that some other structure can compute (a graph with nodes removed
/// reads them off its parent's: [`crate::algo::without_nodes`]).
pub(crate) trait LateIds: Send + Sync {
    /// The ids, one per slot.
    fn ids(&self) -> Vec<u32>;
}

/// How an [`EdgeIds`] that is not built builds itself.
pub(crate) enum Rebuild {
    /// Built at construction: nothing to rebuild.
    Built,
    /// None: the adjacency was made without them, for a kernel that reads
    /// only neighbours ([`Topology::in_neighbors_for_call`]). Asking for them
    /// panics.
    ///
    /// [`Topology::in_neighbors_for_call`]: crate::topology::Topology::in_neighbors_for_call
    Absent,
    /// `edge_ids[k] == k`.
    Identity,
    /// Asked of whatever the adjacency was made from.
    Late(Arc<dyn LateIds>),
    /// The out-adjacency's: a stable counting sort of the rows by source,
    /// into the segments `offsets` gives. `node[o]` is the node of original
    /// id `o` when the nodes were relabelled. `targets`, when the build kept
    /// them, reads back each row's target node (after any relabel), from
    /// which the in-adjacency is one counting sort (URSA-73).
    Rows {
        offsets: ScalarBuffer<u64>,
        node: Option<Arc<[u32]>>,
        source: Arc<dyn RowSource>,
        targets: Option<Arc<dyn RowSource>>,
    },
    /// A compressed out-adjacency's (#173): the ids `rows` (each segment's
    /// rows in row order) with each segment sorted by the rows' targets,
    /// which `keys` reads back (`node[o]` the node of original id `o`), ties
    /// in row order: each segment's rows by `(target, row)`, the order its
    /// sorted neighbours are in.
    Sorted {
        offsets: ScalarBuffer<u64>,
        rows: EdgeIds,
        keys: Arc<dyn RowSource>,
        node: Option<Arc<[u32]>>,
    },
    /// A compressed in-adjacency's (#173): the transpose of the compressed
    /// out-adjacency `out`'s ids, read in its slot order, so each segment's
    /// rows by `(source, row)`.
    PackedTranspose {
        out: Box<crate::topology::Adjacency>,
        n_nodes: usize,
    },
    /// An in-adjacency's: the transpose of the out-adjacency's ids.
    Transpose {
        out_offsets: ScalarBuffer<u64>,
        out_targets: ScalarBuffer<u32>,
        out_ids: EdgeIds,
        n_nodes: usize,
    },
}

struct Inner {
    len: usize,
    built: OnceLock<ScalarBuffer<u32>>,
    rebuild: Rebuild,
}

/// The original edge row of each CSR slot of one [`Adjacency`], built when
/// first read (see the module docs). It reads as a `[u32]` (`&ids[..]`,
/// `ids[k]`), building itself the first time; [`EdgeIds::with`] reads it
/// without keeping what it built.
///
/// Cloning one shares it: a clone that builds the ids builds them for both.
///
/// [`Adjacency`]: crate::topology::Adjacency
#[derive(Clone)]
pub struct EdgeIds(Arc<Inner>);

impl EdgeIds {
    /// Ids already built.
    pub fn built(ids: ScalarBuffer<u32>) -> EdgeIds {
        let built = OnceLock::new();
        let len = ids.len();
        let _ = built.set(ids);
        EdgeIds(Arc::new(Inner {
            len,
            built,
            rebuild: Rebuild::Built,
        }))
    }

    /// The identity over `len` slots (`edge_ids[k] == k`), not built until
    /// read.
    pub fn identity(len: usize) -> EdgeIds {
        Self::lazy(len, Rebuild::Identity)
    }

    /// The out-adjacency ids of the rows whose sources `source` reads back,
    /// grouped into the segments `offsets` gives (node `node[o]` for
    /// original id `o`, when relabelled), not built until read. `targets`
    /// reads back each row's target node, when the build kept them.
    pub(crate) fn from_rows(
        len: usize,
        offsets: ScalarBuffer<u64>,
        node: Option<Arc<[u32]>>,
        source: Arc<dyn RowSource>,
        targets: Option<Arc<dyn RowSource>>,
    ) -> EdgeIds {
        Self::lazy(
            len,
            Rebuild::Rows {
                offsets,
                node,
                source,
                targets,
            },
        )
    }

    /// The edge ids of the transpose of `out`, a topology's out-adjacency
    /// over `n_nodes` nodes, built from `out`'s when first read: each
    /// in-segment's rows in row order (by `(source, row)` for a compressed
    /// `out`), exactly the ids [`Topology::incoming`] gives its
    /// in-adjacency. What a stored in-adjacency, which leaves its edge ids
    /// out (URSA-73), is read with.
    ///
    /// [`Topology::incoming`]: crate::topology::Topology::incoming
    pub fn of_transpose(out: &crate::topology::Adjacency, n_nodes: usize) -> EdgeIds {
        let m = out.n_slots();
        match out.is_packed() {
            true => Self::lazy(
                m,
                Rebuild::PackedTranspose {
                    out: Box::new(out.clone()),
                    n_nodes,
                },
            ),
            false => Self::lazy(
                m,
                Rebuild::Transpose {
                    out_offsets: out.offsets.clone(),
                    out_targets: out.targets.clone(),
                    out_ids: out.edge_ids.clone(),
                    n_nodes,
                },
            ),
        }
    }

    /// The ids `from` gives, `len` of them, not built until read.
    pub(crate) fn late(len: usize, from: Arc<dyn LateIds>) -> EdgeIds {
        Self::lazy(len, Rebuild::Late(from))
    }

    pub(crate) fn lazy(len: usize, rebuild: Rebuild) -> EdgeIds {
        EdgeIds(Arc::new(Inner {
            len,
            built: OnceLock::new(),
            rebuild,
        }))
    }

    /// The number of slots.
    #[inline]
    pub fn len(&self) -> usize {
        self.0.len
    }

    /// Whether there are no slots.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.0.len == 0
    }

    /// Whether the ids are held in memory (built at construction, or since).
    pub fn is_built(&self) -> bool {
        self.0.built.get().is_some()
    }

    /// Whether the ids were built since construction, when something read
    /// them: not built with the adjacency (or read from a file whole) and
    /// not the identity. What a store keeps of an in-adjacency once a query
    /// has paid for its ids (URSA-73).
    pub fn was_built_late(&self) -> bool {
        self.is_built() && !matches!(self.0.rebuild, Rebuild::Built | Rebuild::Identity)
    }

    /// Whether these are the identity (`edge_ids[k] == k`), known without
    /// reading them: rows grouped by source.
    pub fn is_identity(&self) -> bool {
        matches!(self.0.rebuild, Rebuild::Identity)
    }

    /// The ids, built and kept on first call.
    #[inline]
    pub fn get(&self) -> &ScalarBuffer<u32> {
        self.0.built.get_or_init(|| self.compute())
    }

    /// Call `f` with the ids, built for the call and then dropped if they
    /// were not built already: for one pass that should not keep them (a
    /// transpose, a stored index's write).
    pub fn with<R>(&self, f: impl FnOnce(&[u32]) -> R) -> R {
        match self.0.built.get() {
            Some(ids) => f(ids),
            None => f(&self.compute()),
        }
    }

    /// The rows these ids would be built from, when they are an
    /// out-adjacency's not yet built.
    pub(crate) fn rows_source(&self) -> Option<KeptRows<'_>> {
        match &self.0.rebuild {
            Rebuild::Rows {
                source,
                node,
                targets,
                ..
            } if !self.is_built() => Some(KeptRows {
                source: source.as_ref(),
                node: node.as_deref(),
                targets: targets.as_deref(),
            }),
            _ => None,
        }
    }

    /// Reads back the two end nodes of any rows, when these are an
    /// out-adjacency's ids and the build kept both ends of its rows
    /// (whether or not the ids have been built since).
    pub(crate) fn kept_ends(&self) -> Option<KeptEnds> {
        let (source, targets, node, renamed) = match &self.0.rebuild {
            Rebuild::Rows {
                source,
                node,
                targets: Some(targets),
                ..
            } => (source, targets, node, true),
            // A compressed adjacency's targets were kept before the relabel.
            Rebuild::Sorted {
                rows, keys, node, ..
            } => match &rows.0.rebuild {
                Rebuild::Rows { source, .. } => (source, keys, node, false),
                _ => return None,
            },
            _ => return None,
        };
        Some(KeptEnds {
            source: Arc::clone(source),
            targets: Arc::clone(targets),
            node: node.clone(),
            renamed,
        })
    }

    /// The ids, without keeping them if they are not held: the held ones
    /// (a reference, not a copy), or a fresh build that the caller owns.
    pub fn detached(&self) -> ScalarBuffer<u32> {
        match self.0.built.get() {
            Some(ids) => ids.clone(),
            None => self.compute(),
        }
    }

    /// The ids as a vector the caller owns: a copy of the held ones, or a
    /// fresh build, not kept.
    pub(crate) fn owned(&self) -> Vec<u32> {
        match self.0.built.get() {
            Some(ids) => ids.to_vec(),
            None => self.compute_vec(),
        }
    }

    /// Build the ids.
    fn compute(&self) -> ScalarBuffer<u32> {
        self.compute_vec().into()
    }

    /// Build the ids, as a vector.
    fn compute_vec(&self) -> Vec<u32> {
        let len = self.0.len;
        match &self.0.rebuild {
            // `built` was set at construction.
            Rebuild::Built => unreachable!("built edge ids are always held"),
            Rebuild::Absent => panic!("this adjacency was made without edge ids"),
            Rebuild::Identity => (0..len as u32).collect::<Vec<u32>>(),
            Rebuild::Late(from) => from.ids(),
            Rebuild::Sorted {
                offsets,
                rows,
                keys,
                node,
            } => {
                let mut ids = rows.owned();
                let keys = keys.sources();
                assert_eq!(
                    keys.len(),
                    len,
                    "the edge rows read back are not the rows the index was built from"
                );
                sort_rows_by(offsets, &mut ids, &keys, node.as_deref());
                ids
            }
            Rebuild::PackedTranspose { out, n_nodes } => out.edge_ids.with(|ids| {
                crate::topology::transpose_packed_parts(out, *n_nodes, false, Some(ids)).2
            }),
            Rebuild::Rows {
                offsets,
                node,
                source,
                ..
            } => {
                assert_eq!(
                    source.len(),
                    len,
                    "the edge rows read back are not the rows the index was built from"
                );
                rows_by_key(offsets, source.as_ref(), node.as_deref())
            }
            Rebuild::Transpose {
                out_offsets,
                out_targets,
                out_ids,
                n_nodes,
            } => {
                use crate::topology::{transpose_parts, TransposeIds};
                let parts = |ids: TransposeIds<'_>| {
                    transpose_parts(out_offsets, out_targets, ids, *n_nodes).2
                };
                let kept = out_ids.kept_ends().filter(|ends| ends.renamed);
                let ids = if let Some(KeptEnds {
                    source, targets, ..
                }) = &kept
                {
                    // Counted off the rows' targets, whether the out-ids are
                    // held or not: nothing beside the ids (URSA-231).
                    let (targets, source) = (targets.as_ref(), source.as_ref());
                    let (_, rows) = transpose_kept(*n_nodes, targets, source, None, InSlot::Row);
                    Some(rows)
                } else if out_ids.is_built() {
                    Some(transpose_ids(*n_nodes, out_targets, out_ids.get()))
                } else if out_ids.is_identity() {
                    parts(TransposeIds::Identity)
                } else if let Some(rows) = out_ids.rows_source() {
                    // Streamed from the rows: the out-ids are not built.
                    let (_, rows) = rows.transpose(out_offsets, out_targets, InSlot::Row);
                    Some(rows)
                } else {
                    Some(out_ids.with(|ids| transpose_ids(*n_nodes, out_targets, ids)))
                };
                ids.unwrap_or_default()
            }
        }
    }
}

impl Deref for EdgeIds {
    type Target = [u32];

    #[inline]
    fn deref(&self) -> &[u32] {
        self.get()
    }
}

impl PartialEq for EdgeIds {
    fn eq(&self, other: &EdgeIds) -> bool {
        self.len() == other.len() && self.with(|a| other.with(|b| a == b))
    }
}

impl PartialEq<Vec<u32>> for EdgeIds {
    fn eq(&self, other: &Vec<u32>) -> bool {
        self.len() == other.len() && self.with(|a| a == &other[..])
    }
}

impl PartialEq<ScalarBuffer<u32>> for EdgeIds {
    fn eq(&self, other: &ScalarBuffer<u32>) -> bool {
        self.len() == other.len() && self.with(|a| a == &other[..])
    }
}

impl fmt::Debug for EdgeIds {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let how = match &self.0.rebuild {
            Rebuild::Built => "built",
            Rebuild::Absent => "absent",
            Rebuild::Identity => "identity",
            Rebuild::Late(_) => "late",
            Rebuild::Rows { .. } => "from rows",
            Rebuild::Transpose { .. } => "transpose",
            Rebuild::Sorted { .. } => "sorted rows",
            Rebuild::PackedTranspose { .. } => "compressed transpose",
        };
        write!(
            f,
            "EdgeIds({} slots, {how}, {})",
            self.0.len,
            if self.is_built() { "held" } else { "not held" }
        )
    }
}

impl From<ScalarBuffer<u32>> for EdgeIds {
    fn from(ids: ScalarBuffer<u32>) -> EdgeIds {
        EdgeIds::built(ids)
    }
}

impl From<Vec<u32>> for EdgeIds {
    fn from(ids: Vec<u32>) -> EdgeIds {
        EdgeIds::built(ids.into())
    }
}

/// The rows grouped by their key in `keys` (mapped through `node` when given)
/// into the segments `offsets` gives, each segment's rows ascending: the edge
/// ids of the counting sort that built the adjacency. Parallel above a size
/// threshold, with the same result. The keys are read a block at a time,
/// twice, so the memory beside the ids is the per-chunk cursors (URSA-231).
pub(crate) fn rows_by_key(offsets: &[u64], keys: &dyn RowSource, node: Option<&[u32]>) -> Vec<u32> {
    use crate::parallel::*;
    let n = offsets.len() - 1;
    let m = keys.len();
    let mut ids = vec![0u32; m];
    const PARALLEL_MIN_EDGES: usize = 1 << 16;
    let n_chunks = current_num_threads().min((m / n.max(1)).max(4));
    let serial = m < PARALLEL_MIN_EDGES || n_chunks <= 1 || n == 0 || in_worker();
    let chunk = m.div_ceil(if serial { 1 } else { n_chunks }).max(1);
    // Call `f(row, key)` for the rows of chunk `c`.
    let each = |c: usize, f: &mut dyn FnMut(usize, usize)| {
        const BLOCK: usize = 1 << 16;
        let (lo, hi) = (c * chunk, ((c + 1) * chunk).min(m));
        let mut buf = vec![0u32; BLOCK.min(hi - lo)];
        for at in (lo..hi).step_by(BLOCK) {
            let block = &mut buf[..BLOCK.min(hi - at)];
            keys.read(at, block);
            for (i, &k) in block.iter().enumerate() {
                f(at + i, node.map_or(k, |node| node[k as usize]) as usize);
            }
        }
    };
    if serial {
        if m > 0 {
            let mut cursor: Vec<u64> = offsets[..n].to_vec();
            each(0, &mut |row, k| {
                ids[cursor[k] as usize] = row as u32;
                cursor[k] += 1;
            });
        }
        return ids;
    }
    // As `Adjacency::build_parallel`: a histogram per contiguous chunk of
    // rows, turned into that chunk's cursor into every segment, then a
    // disjoint scatter.
    let mut hists: Vec<Vec<u32>> = (0..m.div_ceil(chunk))
        .into_par_iter()
        .map(|c| {
            let mut h = vec![0u32; n];
            each(c, &mut |_, k| h[k] += 1);
            h
        })
        .collect();
    crate::topology::hist_cursors(&mut hists, n, |k| offsets[k] as u32, false);
    let addr = ids.as_mut_ptr() as usize;
    hists.into_par_iter().enumerate().for_each(|(c, mut base)| {
        let ptr = addr as *mut u32;
        each(c, &mut |row, k| {
            // SAFETY: the cursors partition every segment among the chunks,
            // so each position is written once, and it is below `m`.
            unsafe { *ptr.add(base[k] as usize) = row as u32 };
            base[k] += 1;
        });
    });
    ids
}

/// Sort each segment of `ids` (rows, ascending within a segment) by the
/// rows' keys `keys[row]` (mapped through `node` when given), ties in row
/// order. Parallel over segments above a size threshold, with the same
/// result.
pub(crate) fn sort_rows_by(offsets: &[u64], ids: &mut [u32], keys: &[u32], node: Option<&[u32]>) {
    use crate::parallel::*;
    let n = offsets.len() - 1;
    let key = |r: u32| {
        let k = keys[r as usize];
        node.map_or(k, |node| node[k as usize])
    };
    let addr = ids.as_mut_ptr() as usize;
    let sort = |u: usize| {
        let (s, e) = (offsets[u] as usize, offsets[u + 1] as usize);
        // SAFETY: segments are disjoint and inside `ids`, which outlives the
        // pass.
        let seg = unsafe { std::slice::from_raw_parts_mut((addr as *mut u32).add(s), e - s) };
        seg.sort_unstable_by_key(|&r| (key(r), r));
    };
    if ids.len() < (1 << 16) || current_num_threads() <= 1 || in_worker() {
        (0..n).for_each(sort);
    } else {
        // Blocks of about equal degree (see `Blocks`).
        crate::blocks::Blocks::of_offsets(offsets).for_each(|nodes| nodes.for_each(sort));
    }
}

/// Both ends of every row, read back from where the build kept them (see
/// [`EdgeIds::kept_ends`]).
pub(crate) struct KeptEnds {
    source: Arc<dyn RowSource>,
    targets: Arc<dyn RowSource>,
    /// The node of each original id, when the nodes were relabelled.
    node: Option<Arc<[u32]>>,
    /// Whether `targets` were kept after the relabel, as nodes. The sources
    /// never are.
    renamed: bool,
}

impl KeptEnds {
    pub(crate) fn len(&self) -> usize {
        self.source.len()
    }

    /// The source and target nodes of rows `start..start + source.len()`.
    pub(crate) fn read(&self, start: usize, source: &mut [u32], target: &mut [u32]) {
        self.source.read(start, source);
        self.targets.read(start, target);
        if let Some(node) = &self.node {
            let rename = |ends: &mut [u32]| ends.iter_mut().for_each(|e| *e = node[*e as usize]);
            rename(source);
            if !self.renamed {
                rename(target);
            }
        }
    }
}

/// The rows an out-adjacency's edge ids are built from, when they are not
/// built (see [`EdgeIds::rows_source`]).
pub(crate) struct KeptRows<'a> {
    /// Each row's source, as given to the build.
    pub(crate) source: &'a dyn RowSource,
    /// The node of each original id, when the nodes were relabelled.
    pub(crate) node: Option<&'a [u32]>,
    /// Each row's target node, when the build kept them (URSA-73).
    pub(crate) targets: Option<&'a dyn RowSource>,
}

impl KeptRows<'_> {
    /// The in-adjacency of the out-adjacency `out_offsets`/`out_targets`
    /// these rows built: its offsets, and each in-slot's source or row
    /// (`what`), each in-segment in row order. A counting sort over the
    /// rows' targets when the build kept them ([`transpose_kept`]), else
    /// streamed from the sources alone ([`transpose_rows`]): the same arrays
    /// either way.
    pub(crate) fn transpose(
        &self,
        out_offsets: &[u64],
        out_targets: &[u32],
        what: InSlot,
    ) -> (Vec<u64>, Vec<u32>) {
        match self.targets {
            Some(targets) => {
                transpose_kept(out_offsets.len() - 1, targets, self.source, self.node, what)
            }
            None => transpose_rows(out_offsets, out_targets, self.source, self.node, what),
        }
    }
}

/// The in-adjacency over `n` nodes of the rows whose target nodes `targets`
/// reads back and whose sources `source` does (node `node[o]` for original
/// id `o`): its offsets, and for each in-slot the row's source node or the
/// row itself (`what`). A stable counting sort of the rows by target, so
/// each in-segment lists its rows in row order: exactly what
/// [`transpose_rows`] gives, and what the build's counting sort gives over
/// the rows' targets and sources (URSA-73).
///
/// Where [`transpose_rows`] recovers each row's target from its source's
/// next out-slot (a random gather, and a transient column of 4 B/edge),
/// this reads the targets back: twice (the histograms, then the scatter),
/// a block at a time, and the sources once for the in-adjacency's targets.
/// The only memory beside the result is the per-chunk cursors, capped at
/// about 4 B/edge as in the build. In parallel over contiguous chunks of
/// rows above a size threshold, with the same result.
pub(crate) fn transpose_kept(
    n: usize,
    targets: &dyn RowSource,
    source: &dyn RowSource,
    node: Option<&[u32]>,
    what: InSlot,
) -> (Vec<u64>, Vec<u32>) {
    use crate::parallel::*;
    use crate::topology::{hist_cursors, hist_offsets};
    let m = targets.len();
    assert_eq!(
        source.len(),
        m,
        "the edge rows read back are not the rows the index was built from"
    );
    let key = |k: u32| node.map_or(k, |node| node[k as usize]);
    const PARALLEL_MIN_EDGES: usize = 1 << 16;
    let serial = m < PARALLEL_MIN_EDGES || n == 0 || current_num_threads() <= 1 || in_worker();
    // One `n`-long histogram a chunk, within about 4 B/edge.
    let n_chunks = if serial {
        1
    } else {
        current_num_threads().min((m / n).max(2))
    };
    let chunk = m.div_ceil(n_chunks).max(1);
    let ranges: Vec<(usize, usize)> = (0..n_chunks)
        .map(|c| (c * chunk, ((c + 1) * chunk).min(m)))
        .collect();
    const BLOCK: usize = 1 << 16;
    // Call `f(row, target, source)` for rows `lo..hi`, reading a block at a
    // time (the sources only if `with_sources`; 0 otherwise).
    let each =
        |(lo, hi): (usize, usize), with_sources: bool, f: &mut dyn FnMut(usize, usize, u32)| {
            let len = BLOCK.min(hi.saturating_sub(lo));
            let mut t = vec![0u32; len];
            let mut s = vec![0u32; if with_sources { len } else { 0 }];
            let mut at = lo;
            while at < hi {
                let len = (hi - at).min(BLOCK);
                targets.read(at, &mut t[..len]);
                if with_sources {
                    source.read(at, &mut s[..len]);
                }
                for i in 0..len {
                    let s = if with_sources { key(s[i]) } else { 0 };
                    f(at + i, t[i] as usize, s);
                }
                at += len;
            }
        };
    // Pass 1: each chunk's rows per target.
    let hist = |&r: &(usize, usize)| {
        let mut h = vec![0u32; n];
        each(r, false, &mut |_, v, _| h[v] += 1);
        h
    };
    let mut hists: Vec<Vec<u32>> = if serial {
        ranges.iter().map(hist).collect()
    } else {
        ranges.par_iter().map(hist).collect()
    };
    let offsets = hist_offsets(&hists, n, serial);
    assert_eq!(
        offsets[n], m as u64,
        "the edge rows read back are not the rows the index was built from"
    );
    hist_cursors(&mut hists, n, |v| offsets[v] as u32, serial);
    // Pass 2: the scatter. Each chunk owns its cursors' slots (they
    // partition every segment), so the writes never overlap.
    let mut slots = vec![0u32; m];
    let addr = slots.as_mut_ptr() as usize;
    let scatter = |(c, mut pos): (usize, Vec<u32>)| {
        let with_sources = what == InSlot::Source;
        each(ranges[c], with_sources, &mut |row, v, s| {
            let at = pos[v] as usize;
            pos[v] += 1;
            let value = if with_sources { s } else { row as u32 };
            // SAFETY: `at < m` (the offsets end at `m`), and claimed by this
            // (chunk, row) alone.
            unsafe { *(addr as *mut u32).add(at) = value };
        });
    };
    if serial {
        hists.into_iter().enumerate().for_each(scatter);
    } else {
        hists.into_par_iter().enumerate().for_each(scatter);
    }
    (offsets, slots)
}

/// The edge ids of the in-adjacency over `n` nodes of the out-adjacency
/// whose slots hold the targets `out_targets` and the rows `out_ids`: each
/// in-segment's rows in row order, as [`transpose_parts`] gives them with
/// [`TransposeIds::Rows`], without sorting a segment or building the
/// in-adjacency's targets again (URSA-73).
///
/// Each row's target is written at the row (a scatter through the ids, a
/// transient column of 4 B/edge), and the rows are then counted into their
/// targets' segments in row order ([`transpose_kept`]). This is how an
/// in-adjacency read from a stored index, which leaves its ids out, has
/// them, from the out-adjacency's.
///
/// [`transpose_parts`]: crate::topology::transpose_parts
/// [`TransposeIds::Rows`]: crate::topology::TransposeIds::Rows
pub(crate) fn transpose_ids(n: usize, out_targets: &[u32], out_ids: &[u32]) -> Vec<u32> {
    let m = out_targets.len();
    assert_eq!(out_ids.len(), m, "the edge ids do not match the targets");
    let mut target = vec![0u32; m];
    #[cfg(feature = "rayon")]
    if m >= (1 << 16) && crate::parallel::current_num_threads() > 1 && !crate::parallel::in_worker()
    {
        use crate::parallel::*;
        use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
        // SAFETY: `AtomicU32` has the size, alignment and bit validity of
        // `u32`, and `target` is borrowed mutably for as long as `slots` is
        // used. The ids are a permutation of the rows, so each slot is
        // written once; ids that were not (a damaged file) could only make
        // the result wrong, never a data race, the writes being atomic.
        let slots = unsafe { &*(target.as_mut_slice() as *mut [u32] as *const [AtomicU32]) };
        out_ids
            .par_chunks(1 << 16)
            .zip(out_targets.par_chunks(1 << 16))
            .for_each(|(ids, targets)| {
                for (&row, &v) in ids.iter().zip(targets) {
                    slots[row as usize].store(v, Relaxed);
                }
            });
        let (_, rows) = transpose_kept(n, &target, &target, None, InSlot::Row);
        return rows;
    }
    for (&row, &v) in out_ids.iter().zip(out_targets) {
        target[row as usize] = v;
    }
    let (_, rows) = transpose_kept(n, &target, &target, None, InSlot::Row);
    rows
}

/// What [`transpose_rows`] writes into each in-slot.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum InSlot {
    /// The row's source: the in-adjacency's targets.
    Source,
    /// The row itself: the in-adjacency's edge ids.
    Row,
}

/// The in-adjacency of an out-adjacency whose segments hold their rows in
/// row order (`out_offsets`, `out_targets`), its rows' sources read from
/// `source` (node `node[o]` for original id `o`): its offsets, and for each
/// in-slot the row's source or the row itself (`what`). Each in-segment
/// lists its rows in row order, as the eager transpose leaves it, without
/// building the out-adjacency's edge ids or sorting a segment (#170).
///
/// The sources are streamed in row order, and each row's target is read off
/// the out-adjacency: row `r` with source `s` is the next unread slot of
/// `s`'s segment, its rows being in row order. A stable counting sort by
/// target then places it. In parallel, over contiguous chunks of rows, as
/// [`rows_by_key`] does: the sources are read a block at a time, up to
/// three times (each chunk's sources, then its targets, then the scatter,
/// which reads them only to write them), and the transient memory is the
/// per-chunk cursors and the rows' targets (4 B/edge).
pub(crate) fn transpose_rows(
    out_offsets: &[u64],
    out_targets: &[u32],
    source: &dyn RowSource,
    node: Option<&[u32]>,
    what: InSlot,
) -> (Vec<u64>, Vec<u32>) {
    use crate::parallel::*;
    let n = out_offsets.len() - 1;
    let m = out_targets.len();
    assert_eq!(
        source.len(),
        m,
        "the edge rows read back are not the rows the index was built from"
    );
    let key = |k: u32| node.map_or(k, |node| node[k as usize]) as usize;
    const PARALLEL_MIN_EDGES: usize = 1 << 16;
    let serial = m < PARALLEL_MIN_EDGES || n == 0 || current_num_threads() <= 1 || in_worker();
    // Two sets of `n`-long cursors a chunk: chunks are capped at `m / n`
    // over two, within about 4 B/edge, as in the build.
    let n_chunks = if serial {
        1
    } else {
        current_num_threads().min((m / n / 2).max(2))
    };
    let chunk = m.div_ceil(n_chunks).max(1);
    let ranges: Vec<(usize, usize)> = (0..n_chunks)
        .map(|c| (c * chunk, ((c + 1) * chunk).min(m)))
        .collect();
    // Call `f(row, source node)` for rows `lo..hi`, reading a block at a time.
    let each = |(lo, hi): (usize, usize), f: &mut dyn FnMut(usize, usize)| {
        const BLOCK: usize = 1 << 16;
        let mut buf = vec![0u32; BLOCK.min(hi.saturating_sub(lo))];
        let mut at = lo;
        while at < hi {
            let len = (hi - at).min(BLOCK);
            source.read(at, &mut buf[..len]);
            for (i, &s) in buf[..len].iter().enumerate() {
                f(at + i, key(s));
            }
            at += len;
        }
    };
    let map_chunks = |f: &(dyn Fn((usize, usize)) -> Vec<u32> + Sync)| -> Vec<Vec<u32>> {
        if serial {
            ranges.iter().map(|&r| f(r)).collect()
        } else {
            ranges.par_iter().map(|&r| f(r)).collect()
        }
    };
    use crate::topology::{hist_cursors, hist_offsets};

    // Pass 1: each chunk's rows per source, made its cursors into the
    // out-segments.
    let mut outs = map_chunks(&|r| {
        let mut h = vec![0u32; n];
        each(r, &mut |_, s| h[s] += 1);
        h
    });
    hist_cursors(&mut outs, n, |v| out_offsets[v] as u32, serial);
    // Pass 2: each row's target, read off its source's next out-slot (a
    // transient column, 4 B/edge, so the scatter reads it in order rather
    // than gathering it again), and each chunk's rows per target.
    let mut dst = vec![0u32; m];
    let d_addr = dst.as_mut_ptr() as usize;
    let targets_of = |(c, mut cur): (usize, Vec<u32>)| {
        let mut h = vec![0u32; n];
        each(ranges[c], &mut |row, s| {
            let v = out_targets[cur[s] as usize];
            cur[s] += 1;
            h[v as usize] += 1;
            // SAFETY: `row < m`, and in this chunk's rows alone.
            unsafe { *(d_addr as *mut u32).add(row) = v };
        });
        h
    };
    let mut ins: Vec<Vec<u32>> = if serial {
        outs.into_iter().enumerate().map(targets_of).collect()
    } else {
        outs.into_par_iter().enumerate().map(targets_of).collect()
    };
    let offsets = hist_offsets(&ins, n, serial);
    hist_cursors(&mut ins, n, |v| offsets[v] as u32, serial);
    // Pass 3: a stable counting sort of the rows by target. Each chunk owns
    // its cursors' slots (they partition every segment), so the writes
    // never overlap.
    let mut slots = vec![0u32; m];
    let addr = slots.as_mut_ptr() as usize;
    let dst = &dst;
    let scatter = |(c, mut pos): (usize, Vec<u32>)| {
        let mut put = |row: usize, value: u32| {
            let v = dst[row] as usize;
            let at = pos[v] as usize;
            pos[v] += 1;
            // SAFETY: `at < m`, and claimed by this (chunk, row) alone.
            unsafe { *(addr as *mut u32).add(at) = value };
        };
        match what {
            InSlot::Source => each(ranges[c], &mut |row, s| put(row, s as u32)),
            InSlot::Row => (ranges[c].0..ranges[c].1).for_each(|row| put(row, row as u32)),
        }
    };
    if serial {
        ins.into_iter().enumerate().for_each(scatter);
    } else {
        ins.into_par_iter().enumerate().for_each(scatter);
    }
    (offsets, slots)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// URSA-72: the spill file is the sources as little-endian `u32`s, and
    /// any range of them reads back, across more than one write or read
    /// call's worth.
    #[test]
    fn spilled_rows_are_little_endian_and_read_back() {
        use std::os::unix::fs::FileExt;
        let n = SpilledRows::PIECE / 4 * 2 + 12_345;
        let sources: Vec<u32> = (0..n as u32)
            .map(|i| i.wrapping_mul(0x9E37_79B9) ^ 0x0102_0304)
            .collect();
        let spilled = SpilledRows::write(&sources).unwrap();
        assert_eq!(RowSource::len(&spilled), n);
        assert_eq!(spilled.file.metadata().unwrap().len(), 4 * n as u64);
        let mut bytes = vec![0u8; 4 * n];
        spilled.file.read_exact_at(&mut bytes, 0).unwrap();
        let expect: Vec<u8> = sources.iter().flat_map(|s| s.to_le_bytes()).collect();
        assert!(bytes == expect, "the file is not the little-endian sources");
        assert!(spilled.sources() == sources);
        for (start, len) in [(0, 0), (0, 1), (7, 3), (n - 5, 5), (3, n - 4)] {
            let mut out = vec![0u32; len];
            spilled.read(start, &mut out);
            assert!(out == sources[start..start + len], "{start}+{len}");
        }
        let empty = SpilledRows::write(&[]).unwrap();
        assert!(empty.sources().is_empty());
    }
}
