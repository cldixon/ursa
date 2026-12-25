//! Propagation blocking: each node's sum of a per-source value over its
//! in-edges, pushed over the forward adjacency in bounded memory (URSA-69).
//!
//! A pull sums `share[v]` over a node's in-neighbours `v`: a random read per
//! edge of an array far larger than the cache, and it needs the reverse
//! adjacency. Propagation blocking (Beamer, Asanović and Patterson, 2017)
//! pushes over the forward adjacency instead, in two passes that each stay
//! in cache:
//!
//! 1. **Bin.** Each source writes its share once per out-edge into the bin
//!    of the edge's target (a bin is a run of consecutive targets). The
//!    writes go to one stream per bin, each sequential.
//! 2. **Sum.** Each bin adds its shares into its targets' sums: the sums of
//!    one bin fit in cache.
//!
//! **Bounded memory.** A binned edge takes 10 bytes: the low 16 bits of its
//! target (a bin is at most 2^16 targets wide) and its share. Binning every
//! edge at once would take 10 bytes per edge, so the edge slots are cut into
//! consecutive **chunks** that each fit a byte budget, and each chunk is
//! binned and then summed before the next: the sums persist across chunks,
//! the two buffers are reused. A chunk is a range of slots, not of sources,
//! so one source with more out-edges than a chunk holds is cut too. Beside
//! the buffers a run holds what [`Pushed::new`] lists, each bounded by the
//! budget or by the node count.
//!
//! **Order.** A chunk's slots are cut into **blocks**, binned in parallel,
//! each into its own part of the buffers. Slots are in source order, a block
//! bins its slots in order, a bin reads the blocks in order, and the chunks
//! are taken in order: every target receives its shares by ascending source
//! (the edges of one source to one target carry the same share, so their
//! order does not show). That is the order of a pull over in-segments sorted
//! by source, and it depends on nothing else: not on the budget, the bins,
//! the blocks or the threads.
//!
//! **Masked and weighted** (URSA-86): with [`Carried`], only the slots a
//! mask keeps are binned, and a slot carries its weight times its source's
//! value. The edges of one source to one target then differ, and they are
//! added in slot order: a block bins its slots in order, so the order above
//! holds slot for slot. Mask and weights are read by slot, in step with the
//! targets (URSA-41). A chunk is still a range of slots, kept or not, so its
//! buffers are within the budget and partly used.
//!
//! **Bins** are cut by in-edge count, not only by width: after the in-degree
//! relabel (#541) the first 2^16 nodes can receive half the edges, and a bin
//! is summed by one thread. A bin's boundary falls on a multiple of a
//! granule, a power-of-two run of targets, so that an edge's bin is one read
//! of a table that stays in cache. More bins are more streams to write, and
//! a core follows only a few at once (measured: from about 32 the bin pass
//! takes twice as long per edge), so a block gathers each bin's entries in
//! a small buffer of its own first and copies it to the stream when full.
//!
//! **Isolated nodes** (#326): with `linked`, sources, sums and shares are
//! over the linked nodes (compact ids). Bins stay runs of node ids, so
//! binning looks nothing up; the sum pass finds a target's place among its
//! bin's sums in a table whose part for the bin fits in cache with them.

use std::ops::Range;
use std::sync::Mutex;

use super::linked::Linked;
use super::slot_weights::SlotMask;
use crate::blocks::{block_count, for_each_task, Blocks};
use crate::parallel::*;
use crate::topology::{Adjacency, NeighborCursor};

/// The bytes of working memory an unmasked PageRank may hold at once
/// beside its per-node vectors, whatever the graph's size: as bin buffers
/// here, about 107M edges per chunk.
pub(crate) const BUDGET: usize = 1 << 30;

/// The bytes of one binned edge: its target's low 16 bits and its share.
const ENTRY: usize = 10;

/// The most targets a bin spans: their sums (512 KiB) fit in a core's cache,
/// and a target's place in its bin fits 16 bits.
const BIN_WIDTH: usize = 1 << 16;

/// The most granules the targets are cut into, while a granule stays within
/// [`BIN_WIDTH`]: the granule-to-bin table is then 32 KiB, read once per
/// edge binned (measured: a table of 2^18 granules made the bin pass a
/// third slower).
const MAX_GRANULES: usize = 1 << 14;

/// A graph gets about one bin per this many edges, until it has
/// [`BINS_PER_THREAD`] per thread: fewer streams for a graph too small to
/// need them.
const MIN_BIN_EDGES: usize = 1 << 12;

/// The bins aimed at per thread, by in-edge count, when the targets do not
/// need more to keep each within [`BIN_WIDTH`]: enough that the sum pass
/// balances, and no more, as each bin is a stream to write.
const BINS_PER_THREAD: usize = 16;

/// The entries a block gathers per bin before it copies them to the bin's
/// stream (fewer when the threads' buffers together would pass an eighth of
/// the budget, down to [`MIN_HELD`]). Measured with 64 to 1024 bins: 256 at
/// a time is faster than 64, and 1024 no faster.
const HELD: usize = 256;

/// The fewest entries gathered per bin.
const MIN_HELD: usize = 16;

/// The most tasks the one-off count of in-edges per granule runs as: each
/// holds a count per granule.
const COUNT_TASKS: usize = 16;

/// The bins: consecutive runs of targets (node ids) of about equal in-edge
/// counts, each at most [`BIN_WIDTH`] wide.
struct Bins {
    /// A granule is `2^shift` consecutive targets.
    shift: u32,
    /// Each granule's bin.
    of: Vec<u16>,
    /// Bin `b` is the targets `lo[b]..lo[b + 1]`.
    lo: Vec<usize>,
    /// The in-edges of the bins before `b`.
    before: Vec<u64>,
}

impl Bins {
    fn new(out: &Adjacency, n: usize) -> Bins {
        let m = out.n_slots();
        let shift = (0..BIN_WIDTH.trailing_zeros())
            .find(|&s| (n >> s) <= MAX_GRANULES)
            .unwrap_or(BIN_WIDTH.trailing_zeros());
        let granules = ((n.max(1) - 1) >> shift) + 1;
        let hist = in_edges(out, n, shift, granules);

        let desired = (m / MIN_BIN_EDGES).clamp(1, BINS_PER_THREAD * current_num_threads());
        let target = (m as u64).div_ceil(desired as u64).max(1);
        let granule = 1usize << shift;
        let mut of = Vec::with_capacity(granules);
        let (mut lo, mut before) = (vec![0usize], vec![0u64]);
        let (mut count, mut width, mut total) = (0u64, 0usize, 0u64);
        for (g, &edges) in hist.iter().enumerate() {
            if width > 0 && (count + edges > target || width + granule > BIN_WIDTH) {
                lo.push(g << shift);
                before.push(total);
                (count, width) = (0, 0);
            }
            of.push((lo.len() - 1) as u16);
            count += edges;
            total += edges;
            width += granule;
        }
        lo.push(n);
        before.push(total);
        Bins {
            shift,
            of,
            lo,
            before,
        }
    }

    fn len(&self) -> usize {
        self.lo.len() - 1
    }
}

/// The in-edges of each granule of targets: one pass over the adjacency, in
/// a few tasks of about equal edge counts.
fn in_edges(out: &Adjacency, n: usize, shift: u32, granules: usize) -> Vec<u64> {
    let m = out.n_slots() as u128;
    let tasks = current_num_threads().clamp(1, COUNT_TASKS);
    let tasks = tasks.min(out.n_slots() / (1 << 16) + 1);
    // The first node of task `p`: the first whose slots start at or after
    // the task's share of them.
    let bound = |p: usize| {
        if p == tasks {
            return n;
        }
        let slot = (m * p as u128 / tasks as u128) as u64;
        out.offsets.partition_point(|&o| o < slot).min(n)
    };
    let counts: Vec<Vec<u64>> = (0..tasks)
        .into_par_iter()
        .map(|p| {
            let mut hist = vec![0u64; granules];
            let mut buf = Vec::new();
            for u in bound(p)..bound(p + 1) {
                for &t in out.neighbors_in(u as u32, &mut buf) {
                    hist[(t >> shift) as usize] += 1;
                }
            }
            hist
        })
        .collect();
    let mut counts = counts.into_iter();
    let mut hist = counts.next().unwrap_or_else(|| vec![0; granules]);
    for other in counts {
        for (sum, c) in hist.iter_mut().zip(other) {
            *sum += c;
        }
    }
    hist
}

/// What a push reads of each edge beside its target, by the adjacency's
/// slots (URSA-86): by default every edge, carrying its source's value.
#[derive(Clone, Copy, Default)]
pub(crate) struct Carried<'a> {
    /// The slots to push, when not all.
    pub(crate) keep: Option<&'a SlotMask<'a>>,
    /// Each slot's weight: the edge carries it times its source's value.
    pub(crate) weights: Option<&'a [f64]>,
    /// With `weights`, each (compact) source's out-strength `s`: an edge of
    /// weight `w` then carries `value * w / s`, computed in that order, or 0
    /// unless both are above 0. That is personalized PageRank's split
    /// (URSA-236), which differs in the last bits from `w * (value / s)`.
    pub(crate) strengths: Option<&'a [f64]>,
}

impl Carried<'_> {
    /// Whether every edge carries its source's value as it is.
    fn is_plain(&self) -> bool {
        self.keep.is_none() && self.weights.is_none()
    }
}

/// A block: a run of edge slots binned by one task.
struct Block {
    /// Its slots.
    slots: Range<usize>,
    /// The (compact) source of its first slot.
    first: usize,
    /// In a compressed adjacency, where its first slot is read from.
    cursor: Option<NeighborCursor>,
}

/// A chunk: the consecutive blocks binned together, then summed.
struct Chunk {
    blocks: Range<usize>,
    slots: Range<usize>,
}

/// One thread's entries not yet copied to the bins' streams.
struct Held {
    /// The entries held per bin.
    fill: Vec<u32>,
    /// Bin `b`'s are at `b * held..`.
    low: Vec<u16>,
    val: Vec<f64>,
    /// Where each bin's next entries go in the block's part of the streams.
    next: Vec<u32>,
}

/// What is fixed for a run: the bins, the chunks and their blocks, and where
/// each block writes each bin.
struct Plan<'a> {
    out: &'a Adjacency,
    linked: Option<&'a Linked>,
    carried: Carried<'a>,
    bins: Bins,
    /// The bins grouped into tasks of about equal in-edge counts.
    groups: Blocks,
    /// Bin `b`'s sums are `piece[b]..piece[b + 1]` of the (compact) nodes.
    piece: Vec<usize>,
    /// Compact over linked nodes: each target's place among its bin's sums
    /// (a linked node's; any number for an isolated one, never a target).
    place: Vec<u16>,
    chunks: Vec<Chunk>,
    blocks: Vec<Block>,
    /// Per block, `bins + 1` numbers: bin `b`'s entries are
    /// `starts[b]..starts[b + 1]` of the block's part of the buffers.
    starts: Vec<u32>,
    /// The entries a block holds per bin before it copies them.
    held: usize,
    /// Each thread's [`Held`], made when it first bins a block.
    scratch: Vec<Mutex<Option<Held>>>,
}

impl Plan<'_> {
    /// The node of (compact) source `c`.
    #[inline(always)]
    fn node(&self, c: usize) -> usize {
        self.linked.map_or(c, |l| l.nodes()[c] as usize)
    }

    /// Block `i`'s starts.
    fn starts(&self, i: usize) -> &[u32] {
        let row = self.bins.len() + 1;
        &self.starts[i * row..(i + 1) * row]
    }

    /// `f(c, slot, targets)` for every source with a slot in `block`, in
    /// order: `c` the (compact) source, `targets` those of its slots in the
    /// block, the first of them slot `slot`. `buf` is scratch for a
    /// compressed segment.
    #[inline(always)]
    fn segments(&self, block: &Block, buf: &mut Vec<u32>, mut f: impl FnMut(usize, usize, &[u32])) {
        let out = self.out;
        let width = self.linked.map_or(out.offsets.len() - 1, Linked::len);
        let (mut at, hi) = (block.slots.start, block.slots.end);
        let mut c = block.first;
        while at < hi && c < width {
            let u = self.node(c);
            let (start, end) = (out.offsets[u] as usize, out.offsets[u + 1] as usize);
            // Unmasked, consecutive linked nodes' slots are consecutive: the
            // nodes between them have none. Under a mask such a node can
            // have slots, none of them kept: they are passed over.
            if start >= hi {
                break;
            }
            at = at.max(start);
            let stop = end.min(hi);
            if !out.is_packed() {
                f(c, at, &out.targets[at..stop]);
            } else if at == start && end <= hi {
                f(c, at, out.neighbors_in(u as u32, buf));
            } else {
                // A source cut by the block: from the block's first slot, or
                // up to its last.
                let mut cursor = match block.cursor {
                    Some(cursor) if at > start => cursor,
                    _ => out.cursor(u as u32),
                };
                buf.clear();
                for _ in at..stop {
                    let (t, _) = out.advance(&mut cursor).expect("a slot of the segment");
                    buf.push(t);
                }
                f(c, at, buf);
            }
            at = stop;
            c += 1;
        }
    }
}

/// Sums over in-edges by propagation blocking, a chunk of edges at a time.
pub(crate) struct Pushed<'a> {
    plan: Plan<'a>,
    /// A chunk's binned edges: each one's target, as its low 16 bits, and
    /// its share.
    low: Vec<u16>,
    val: Vec<f64>,
}

impl<'a> Pushed<'a> {
    /// The plan for summing over the in-edges of `out`'s targets, compact
    /// over `linked` when given, within `budget` bytes of bin buffers (and
    /// one edge at least). `carried` says which edges, and what each
    /// carries.
    ///
    /// Beside the buffers it holds, for the run: each block's starts (at
    /// most an eighth of the budget, unless a chunk is one block), the
    /// threads' held entries (an eighth, unless [`MIN_HELD`] each is more),
    /// the bins' tables (a few bytes per 2^16 nodes and 32 KiB) and, compact,
    /// 2 bytes per node. Two passes over the edges set it up: one counts
    /// the in-edges per granule, one each block's edges per bin.
    pub(crate) fn new(
        out: &'a Adjacency,
        linked: Option<&'a Linked>,
        carried: Carried<'a>,
        budget: usize,
    ) -> Self {
        let n = out.offsets.len().saturating_sub(1);
        let m = out.n_slots();
        let width = linked.map_or(n, Linked::len);
        let threads = current_num_threads();
        let bins = Bins::new(out, n);
        let n_bins = bins.len();
        let groups = Blocks::with_count(n_bins, threads * 8, |b| bins.before[b]);
        let piece: Vec<usize> = bins
            .lo
            .iter()
            .map(|&v| match linked {
                Some(l) if v < n => l.compact(v as u32) as usize,
                Some(_) => width,
                None => v,
            })
            .collect();
        // A lookup in the rank directory per edge summed costs a population
        // count; a bin's part of this table stays in cache with its sums.
        let place: Vec<u16> = match linked {
            None => Vec::new(),
            Some(l) => (0..n as u32)
                .into_par_iter()
                .map(|t| {
                    let bin = bins.of[(t >> bins.shift) as usize] as usize;
                    (l.compact(t) as usize - piece[bin]) as u16
                })
                .collect(),
        };

        // Chunks of equal slot counts within the budget (a block's starts
        // are 32 bits).
        let cap = (budget / ENTRY).clamp(1, u32::MAX as usize);
        let n_chunks = m.div_ceil(cap).max(1);
        let cut =
            |i: usize, parts: usize, len: usize| (len as u128 * i as u128 / parts as u128) as usize;
        let most_blocks = (budget / 8 / 4 / (n_bins + 1) / n_chunks).max(1);
        let node = |c: usize| linked.map_or(c, |l| l.nodes()[c] as usize);
        let mut chunks = Vec::with_capacity(n_chunks);
        let mut blocks: Vec<Block> = Vec::new();
        for i in 0..n_chunks {
            let slots = cut(i, n_chunks, m)..cut(i + 1, n_chunks, m);
            let len = slots.len();
            let parts = block_count(len).min(most_blocks).min(len);
            let from = blocks.len();
            for p in 0..parts {
                let lo = slots.start + cut(p, parts, len);
                let hi = slots.start + cut(p + 1, parts, len);
                // The first source whose slots end after `lo`.
                let (mut a, mut z) = (blocks.last().map_or(0, |b| b.first), width);
                while a < z {
                    let mid = a + (z - a) / 2;
                    if out.offsets[node(mid) + 1] as usize <= lo {
                        a = mid + 1;
                    } else {
                        z = mid;
                    }
                }
                blocks.push(Block {
                    slots: lo..hi,
                    first: a,
                    cursor: None,
                });
            }
            chunks.push(Chunk {
                blocks: from..blocks.len(),
                slots,
            });
        }
        if out.is_packed() {
            // A block that starts inside a segment reads on from where the
            // block before it stopped, so a segment is decoded once however
            // many blocks cut it.
            let mut prev: Option<(usize, NeighborCursor)> = None;
            for block in &mut blocks {
                // Under a mask the slots left can all be nodes' with no
                // kept edge: the block then reads none.
                if block.first >= width {
                    continue;
                }
                let mut cursor = match prev {
                    Some((c, cursor)) if c == block.first => cursor,
                    _ => out.cursor(node(block.first) as u32),
                };
                while cursor.slot() < block.slots.start {
                    out.advance(&mut cursor);
                }
                block.cursor = Some(cursor);
                prev = Some((block.first, cursor));
            }
        }

        let mut plan = Plan {
            out,
            linked,
            carried,
            bins,
            groups,
            piece,
            place,
            chunks,
            blocks,
            starts: Vec::new(),
            held: (budget / 8 / (threads * n_bins * ENTRY)).clamp(MIN_HELD, HELD),
            scratch: (0..threads).map(|_| Mutex::new(None)).collect(),
        };
        // Count each block's edges per bin, then sum them into starts.
        let row = n_bins + 1;
        let mut starts = vec![0u32; plan.blocks.len() * row];
        starts
            .par_chunks_mut(row)
            .zip(plan.blocks.par_iter())
            .for_each(|(starts, block)| {
                let (of, shift) = (&plan.bins.of[..], plan.bins.shift);
                plan.segments(block, &mut Vec::new(), |_, slot, targets| {
                    match plan.carried.keep {
                        None => count(targets, of, shift, &mut starts[1..]),
                        Some(keep) => count_kept(targets, slot, keep, of, shift, &mut starts[1..]),
                    }
                });
                for b in 0..n_bins {
                    starts[b + 1] += starts[b];
                }
            });
        plan.starts = starts;

        let longest = plan.chunks.iter().map(|c| c.slots.len()).max().unwrap_or(0);
        Pushed {
            plan,
            low: vec![0; longest],
            val: vec![0.0; longest],
        }
    }

    /// `out[t] = finish(Σ share[v])` over the in-edges `v -> t` of every
    /// (compact) node `t`, the sum taken from `0.0` by ascending source.
    /// With [`Carried`], over the kept in-edges, each adding its weight
    /// times `share[v]`, by ascending source and then slot.
    pub(crate) fn sums(
        &mut self,
        share: &[f64],
        out: &mut [f64],
        finish: impl Fn(f64) -> f64 + Sync,
    ) {
        let Pushed { plan, low, val } = self;
        let last = plan.chunks.len() - 1;
        for (i, chunk) in plan.chunks.iter().enumerate() {
            bin(plan, chunk, share, low, val);
            let finish = (i == last).then_some(&finish);
            add(plan, chunk, low, val, out, i == 0, finish);
        }
    }
}

/// Bin `chunk`'s edges: each block, in parallel, writes its sources' shares
/// to its part of the buffers, bin by bin.
fn bin(plan: &Plan, chunk: &Chunk, share: &[f64], low: &mut [u16], val: &mut [f64]) {
    let n_bins = plan.bins.len();
    let mut tasks = Vec::with_capacity(chunk.blocks.len());
    let (mut low, mut val) = (low, val);
    for i in chunk.blocks.clone() {
        let len = plan.blocks[i].slots.len();
        let (l, low_rest) = low.split_at_mut(len);
        let (v, val_rest) = val.split_at_mut(len);
        tasks.push((i, l, v));
        (low, val) = (low_rest, val_rest);
    }
    for_each_task(tasks, |(i, low, val)| {
        let width = plan.held;
        // The thread's own: nothing else waits for it, but a thread of
        // another pool with the same index.
        let mut scratch = plan.scratch[worker_index() % plan.scratch.len()]
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let held = scratch.get_or_insert_with(|| Held {
            fill: vec![0; n_bins],
            low: vec![0; n_bins * width],
            val: vec![0.0; n_bins * width],
            next: vec![0; n_bins],
        });
        held.next.copy_from_slice(&plan.starts(i)[..n_bins]);
        let (of, shift) = (&plan.bins.of[..], plan.bins.shift);
        let carried = plan.carried;
        plan.segments(&plan.blocks[i], &mut Vec::new(), |c, slot, targets| {
            let s = share[c];
            if carried.is_plain() {
                scatter(targets, s, of, shift, width, held, low, val);
                return;
            }
            let keep = carried.keep;
            // One loop per way to value an edge.
            macro_rules! carry {
                ($value:expr) => {
                    scatter_carried(
                        targets, slot, keep, $value, of, shift, width, held, low, val,
                    )
                };
            }
            let weights = carried.weights.map(|w| &w[slot..slot + targets.len()]);
            match (weights, carried.strengths) {
                (None, _) => carry!(|_| s),
                (Some(w), None) => carry!(|i| super::pagerank::weighted(w[i], s)),
                (Some(w), Some(strengths)) => {
                    let strength = strengths[c];
                    carry!(|i| super::personalized::flow(s, w[i], strength))
                }
            }
        });
        // What is still held.
        for b in 0..n_bins {
            let (k, f) = (held.next[b] as usize, held.fill[b] as usize);
            low[k..k + f].copy_from_slice(&held.low[b * width..b * width + f]);
            val[k..k + f].copy_from_slice(&held.val[b * width..b * width + f]);
            held.fill[b] = 0;
        }
    });
}

/// Count `targets` by bin.
#[inline]
fn count(targets: &[u32], of: &[u16], shift: u32, counts: &mut [u32]) {
    for &t in targets {
        counts[of[(t >> shift) as usize] as usize] += 1;
    }
}

/// Hold share `s` for each of `targets` in its bin, copying a bin's `width`
/// held entries to its stream (`low`, `val`) when it has them.
#[inline]
#[allow(clippy::too_many_arguments)]
fn scatter(
    targets: &[u32],
    s: f64,
    of: &[u16],
    shift: u32,
    width: usize,
    held: &mut Held,
    low: &mut [u16],
    val: &mut [f64],
) {
    let (fill, next) = (&mut held.fill[..], &mut held.next[..]);
    let (held_low, held_val) = (&mut held.low[..], &mut held.val[..]);
    for &t in targets {
        let b = of[(t >> shift) as usize] as usize;
        let f = fill[b] as usize;
        let at = b * width + f;
        held_low[at] = t as u16;
        held_val[at] = s;
        if f + 1 < width {
            fill[b] = f as u32 + 1;
        } else {
            let k = next[b] as usize;
            low[k..k + width].copy_from_slice(&held_low[b * width..(b + 1) * width]);
            val[k..k + width].copy_from_slice(&held_val[b * width..(b + 1) * width]);
            next[b] += width as u32;
            fill[b] = 0;
        }
    }
}

/// [`count`] of the targets whose slots `keep` keeps: `targets[i]` is in
/// slot `slot + i`.
#[inline]
fn count_kept(
    targets: &[u32],
    slot: usize,
    keep: &SlotMask,
    of: &[u16],
    shift: u32,
    counts: &mut [u32],
) {
    for (i, &t) in targets.iter().enumerate() {
        if keep.keep(slot + i) {
            counts[of[(t >> shift) as usize] as usize] += 1;
        }
    }
}

/// [`scatter`] with [`Carried`]: `targets[i]` is in slot `slot + i`, is
/// held only if its slot is kept, and holds `value(i)`.
#[inline]
#[allow(clippy::too_many_arguments)]
fn scatter_carried(
    targets: &[u32],
    slot: usize,
    keep: Option<&SlotMask>,
    value: impl Fn(usize) -> f64,
    of: &[u16],
    shift: u32,
    width: usize,
    held: &mut Held,
    low: &mut [u16],
    val: &mut [f64],
) {
    let (fill, next) = (&mut held.fill[..], &mut held.next[..]);
    let (held_low, held_val) = (&mut held.low[..], &mut held.val[..]);
    for (i, &t) in targets.iter().enumerate() {
        if keep.is_some_and(|keep| !keep.keep(slot + i)) {
            continue;
        }
        let b = of[(t >> shift) as usize] as usize;
        let f = fill[b] as usize;
        let at = b * width + f;
        held_low[at] = t as u16;
        held_val[at] = value(i);
        if f + 1 < width {
            fill[b] = f as u32 + 1;
        } else {
            let k = next[b] as usize;
            low[k..k + width].copy_from_slice(&held_low[b * width..(b + 1) * width]);
            val[k..k + width].copy_from_slice(&held_val[b * width..(b + 1) * width]);
            next[b] += width as u32;
            fill[b] = 0;
        }
    }
}

/// `sums[t] += share` for each binned edge, `t` its target's place in a bin
/// that starts at a target whose low 16 bits are `lo`: the bin is at most
/// 2^16 wide, so the place is the difference of the low bits.
#[inline]
fn add_entries(sums: &mut [f64], low: &[u16], val: &[f64], lo: u16) {
    for (&x, &s) in low.iter().zip(val) {
        sums[x.wrapping_sub(lo) as usize] += s;
    }
}

/// [`add_entries`] into sums over the linked nodes: `place` is each of the
/// bin's targets' place among its sums.
#[inline]
fn add_entries_compact(sums: &mut [f64], low: &[u16], val: &[f64], lo: u16, place: &[u16]) {
    for (&x, &s) in low.iter().zip(val) {
        sums[place[x.wrapping_sub(lo) as usize] as usize] += s;
    }
}

/// Add `chunk`'s binned shares into the sums: each bin, in parallel, reads
/// the blocks in order. The first chunk starts the sums from `0.0`; the last
/// applies `finish`.
fn add<F: Fn(f64) -> f64 + Sync>(
    plan: &Plan,
    chunk: &Chunk,
    low: &[u16],
    val: &[f64],
    out: &mut [f64],
    first: bool,
    finish: Option<&F>,
) {
    let mut pieces = Vec::with_capacity(plan.bins.len());
    let mut rest = out;
    for w in plan.piece.windows(2) {
        let (piece, tail) = rest.split_at_mut(w[1] - w[0]);
        pieces.push(piece);
        rest = tail;
    }
    plan.groups.for_each_mut(&mut pieces, |bins, pieces| {
        for (b, sums) in bins.zip(pieces.iter_mut()) {
            if first {
                sums.fill(0.0);
            }
            let (lo, hi) = (plan.bins.lo[b], plan.bins.lo[b + 1]);
            for i in chunk.blocks.clone() {
                let starts = plan.starts(i);
                let base = plan.blocks[i].slots.start - chunk.slots.start;
                let entries = base + starts[b] as usize..base + starts[b + 1] as usize;
                let (low, val) = (&low[entries.clone()], &val[entries]);
                match plan.linked {
                    None => add_entries(sums, low, val, lo as u16),
                    Some(_) => add_entries_compact(sums, low, val, lo as u16, &plan.place[lo..hi]),
                }
            }
            if let Some(finish) = finish {
                for sum in sums.iter_mut() {
                    *sum = finish(*sum);
                }
            }
        }
    });
}
