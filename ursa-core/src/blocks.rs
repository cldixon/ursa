//! Edge-balanced parallel loops over nodes.
//!
//! A per-node parallel loop whose work grows with the node's degree, such as
//! `next.par_iter_mut().enumerate()` in PageRank's pull, is split by rayon
//! by node *count*: it halves the range a few times, about once per thread,
//! and runs each leaf sequentially. Rayon cannot split a leaf that is already
//! running, so when the heavy nodes are contiguous, as they are after the
//! in-degree relabel (#541) put the highest in-degrees at the lowest ids, one
//! or two threads get most of the edges and the rest wait (the round-6
//! regression: PageRank at 2.1 cores busy of 16).
//!
//! [`Blocks`] cuts `0..n` instead into contiguous blocks of about equal
//! *cost*, a node's cost being its degree plus one (the plus one stands for
//! the per-node work, so a run of degree-0 nodes is not free), and runs each
//! block as its own task: several blocks per thread, so that work stealing
//! evens out what the costs do not foresee. A heavy node can still make a
//! block of its own. A floor on the nodes per block keeps a small graph from
//! paying for many tiny tasks.
//!
//! Only the outer node loop is partitioned. Each node's work is the same
//! whatever block it falls in, and the per-block results are joined in block
//! order, so a kernel's output does not depend on the blocks (the
//! `edge_blocks` test checks that across block counts, see
//! [`set_block_count`]).

use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use crate::parallel::*;

/// Blocks per thread, so that stealing can even out what the costs miss.
const BLOCKS_PER_THREAD: usize = 8;

/// The fewest nodes a block holds on average: a smaller graph gets fewer
/// blocks.
const MIN_BLOCK_NODES: usize = if cfg!(test) { 4 } else { 1024 };

/// The items a [`Blocks::of_costs`] chunk sums before it looks closer.
const COST_CHUNK: usize = 1024;

/// A fixed block count overriding the default (0: none). See
/// [`set_block_count`].
static BLOCK_COUNT: AtomicUsize = AtomicUsize::new(0);

/// Fix the number of blocks every [`Blocks`] loop cuts its nodes into
/// (`None`: back to the default, a few per thread). Process-wide; for tests
/// that check a kernel's output does not depend on its blocks, not for
/// tuning.
#[doc(hidden)]
pub fn set_block_count(blocks: Option<usize>) {
    BLOCK_COUNT.store(blocks.unwrap_or(0), Relaxed);
}

/// The number of blocks to cut `n` items into.
pub(crate) fn block_count(n: usize) -> usize {
    match BLOCK_COUNT.load(Relaxed) {
        0 => (current_num_threads() * BLOCKS_PER_THREAD).min(n.div_ceil(MIN_BLOCK_NODES)),
        fixed => fixed.min(n),
    }
    .max(1)
}

/// `f(item)` for every item, in parallel, each a task of its own: for items
/// that are each a thread's fair share already.
pub(crate) fn for_each_task<T: Send>(items: Vec<T>, f: impl Fn(T) + Sync + Send) {
    #[cfg(feature = "rayon")]
    items.into_par_iter().with_max_len(1).for_each(f);
    #[cfg(not(feature = "rayon"))]
    items.into_iter().for_each(f);
}

/// Contiguous blocks of the items `0..n`, of about equal cost.
pub(crate) struct Blocks {
    /// `bounds[i]..bounds[i + 1]` is block `i`; `0` first and `n` last.
    bounds: Vec<usize>,
}

impl Blocks {
    /// Blocks of `0..n` where `before(i)` is the total degree of the items
    /// before `i` (`0..=n`, non-decreasing): a CSR's offsets.
    pub(crate) fn new(n: usize, before: impl Fn(usize) -> u64) -> Blocks {
        Blocks::with_count(n, block_count(n), before)
    }

    /// [`Blocks::new`], cut into `parts` blocks (fewer when `n` is smaller,
    /// or a heavy item spans several shares), unless [`set_block_count`]
    /// fixes the count: for a loop whose blocks each cost a thread-sized
    /// setup.
    pub(crate) fn with_count(n: usize, parts: usize, before: impl Fn(usize) -> u64) -> Blocks {
        let parts = match BLOCK_COUNT.load(Relaxed) {
            0 => parts,
            fixed => fixed,
        }
        .clamp(1, n.max(1));
        // Each item costs its degree plus one.
        let cost = |i: usize| before(i) - before(0) + i as u64;
        let total = cost(n) as u128;
        let mut bounds = Vec::with_capacity(parts + 1);
        bounds.push(0);
        for p in 1..parts {
            let target = (total * p as u128 / parts as u128) as u64;
            // The first item whose cost before it reaches `target`.
            let (mut lo, mut hi) = (*bounds.last().unwrap(), n);
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                if cost(mid) < target {
                    lo = mid + 1;
                } else {
                    hi = mid;
                }
            }
            if lo > *bounds.last().unwrap() && lo < n {
                bounds.push(lo);
            }
        }
        bounds.push(n);
        Blocks { bounds }
    }

    /// Blocks of the CSR nodes `0..offsets.len() - 1`, by degree.
    pub(crate) fn of_offsets(offsets: &[u64]) -> Blocks {
        Blocks::new(offsets.len().saturating_sub(1), |i| offsets[i])
    }

    /// Blocks of `0..n` where item `i` has degree `degree(i)`, for a list of
    /// nodes (a frontier, the nodes left) with no offsets of its own: one
    /// parallel pass sums the degrees by chunk, and only the chunks a bound
    /// falls in are summed again, item by item.
    pub(crate) fn of_costs(n: usize, degree: impl Fn(usize) -> u64 + Sync) -> Blocks {
        let sums: Vec<u64> = (0..n.div_ceil(COST_CHUNK))
            .into_par_iter()
            .map(|c| {
                (c * COST_CHUNK..((c + 1) * COST_CHUNK).min(n))
                    .map(&degree)
                    .sum()
            })
            .collect();
        let mut chunk_before = Vec::with_capacity(sums.len() + 1);
        chunk_before.push(0u64);
        for s in sums {
            chunk_before.push(chunk_before.last().unwrap() + s);
        }
        Blocks::new(n, |i| {
            let c = i / COST_CHUNK;
            chunk_before[c] + (c * COST_CHUNK..i).map(&degree).sum::<u64>()
        })
    }

    /// The blocks, in order.
    pub(crate) fn ranges(&self) -> impl Iterator<Item = Range<usize>> + '_ {
        self.bounds.windows(2).map(|w| w[0]..w[1])
    }

    /// The number of blocks.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.bounds.len() - 1
    }

    /// `f(block)` for every block, in parallel.
    pub(crate) fn for_each(&self, f: impl Fn(Range<usize>) + Sync + Send) {
        self.map(f);
    }

    /// `f(block)` for every block, in parallel, the results in block order.
    pub(crate) fn map<R: Send>(&self, f: impl Fn(Range<usize>) -> R + Sync + Send) -> Vec<R> {
        if self.bounds.len() == 2 {
            // Not worth waking a thread for.
            return vec![f(0..self.bounds[1])];
        }
        let ranges: Vec<Range<usize>> = self.ranges().collect();
        // One task per block: a block is already a thread's fair share.
        #[cfg(feature = "rayon")]
        return ranges.into_par_iter().with_max_len(1).map(f).collect();
        #[cfg(not(feature = "rayon"))]
        ranges.into_iter().map(f).collect()
    }

    /// `f(block, piece)` for every block, in parallel, `piece` the block's
    /// part of `out` (`out.len()` is the item count).
    pub(crate) fn for_each_mut<T: Send>(
        &self,
        out: &mut [T],
        f: impl Fn(Range<usize>, &mut [T]) + Sync + Send,
    ) {
        self.map_mut(out, f);
    }

    /// [`Blocks::for_each_mut`] where each item has `width` places in `out`,
    /// end to end.
    pub(crate) fn for_each_rows_mut<T: Send>(
        &self,
        out: &mut [T],
        width: usize,
        f: impl Fn(Range<usize>, &mut [T]) + Sync + Send,
    ) {
        assert_eq!(out.len(), self.bounds.last().unwrap() * width);
        let mut pieces = Vec::with_capacity(self.bounds.len() - 1);
        let mut rest = out;
        for r in self.ranges() {
            let (piece, tail) = rest.split_at_mut(r.len() * width);
            pieces.push((r, piece));
            rest = tail;
        }
        for_each_task(pieces, |(r, piece)| f(r, piece));
    }

    /// [`Blocks::for_each_mut`], the results in block order.
    pub(crate) fn map_mut<T: Send, R: Send>(
        &self,
        out: &mut [T],
        f: impl Fn(Range<usize>, &mut [T]) -> R + Sync + Send,
    ) -> Vec<R> {
        assert_eq!(out.len(), *self.bounds.last().unwrap());
        if self.bounds.len() == 2 {
            return vec![f(0..self.bounds[1], out)];
        }
        let mut pieces = Vec::with_capacity(self.bounds.len() - 1);
        let mut rest = out;
        for r in self.ranges() {
            let (piece, tail) = rest.split_at_mut(r.len());
            pieces.push((r, piece));
            rest = tail;
        }
        #[cfg(feature = "rayon")]
        return pieces
            .into_par_iter()
            .with_max_len(1)
            .map(|(r, piece)| f(r, piece))
            .collect();
        #[cfg(not(feature = "rayon"))]
        pieces.into_iter().map(|(r, piece)| f(r, piece)).collect()
    }

    /// The items `i` of `list` (the blocks' items) with `keep(i)`, in order,
    /// tested in parallel by block.
    pub(crate) fn filter<T: Copy + Send + Sync>(
        &self,
        list: &[T],
        keep: impl Fn(T) -> bool + Sync + Send,
    ) -> Vec<T> {
        self.flat_map(list, |x, out| {
            if keep(x) {
                out.push(x);
            }
        })
    }

    /// What `f(item, out)` pushes for every item of `list` (the blocks'
    /// items), in parallel by block, joined in order.
    pub(crate) fn flat_map<T: Copy + Send + Sync, R: Send>(
        &self,
        list: &[T],
        f: impl Fn(T, &mut Vec<R>) + Sync + Send,
    ) -> Vec<R> {
        assert_eq!(list.len(), *self.bounds.last().unwrap());
        let parts = self.map(|r| {
            let mut out = Vec::new();
            for &x in &list[r] {
                f(x, &mut out);
            }
            out
        });
        let mut all = Vec::with_capacity(parts.iter().map(Vec::len).sum());
        for part in parts {
            all.extend(part);
        }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(b: &Blocks, n: usize) {
        let r: Vec<_> = b.ranges().collect();
        assert_eq!(r.first().unwrap().start, 0);
        assert_eq!(r.last().unwrap().end, n);
        for w in r.windows(2) {
            assert_eq!(w[0].end, w[1].start);
        }
        assert!(n == 0 || r.iter().all(|r| !r.is_empty()));
    }

    #[test]
    fn heavy_nodes_get_blocks_of_their_own() {
        // Node 0 holds 1000 edges, 1..4096 one each.
        let mut offsets = vec![0u64, 1000];
        for _ in 1..4096 {
            offsets.push(offsets.last().unwrap() + 1);
        }
        let b = Blocks::of_offsets(&offsets);
        check(&b, 4096);
        let first = b.ranges().next().unwrap();
        assert!(first.len() < 512, "the hub's block is short: {first:?}");
        let by_cost = Blocks::of_costs(4096, |i| offsets[i + 1] - offsets[i]);
        assert_eq!(b.bounds, by_cost.bounds);
    }

    #[test]
    fn edges_cases_cover_every_item() {
        for n in [0usize, 1, 2, 3, 7, 100, 5000] {
            let offsets: Vec<u64> = (0..=n as u64).map(|i| i * i).collect();
            let b = Blocks::of_offsets(&offsets);
            check(&b, n);
            let mut got = vec![0; n];
            b.for_each_mut(&mut got, |r, piece| {
                for (slot, i) in piece.iter_mut().zip(r) {
                    *slot = i * 2;
                }
            });
            assert_eq!(got, (0..n).map(|i| i * 2).collect::<Vec<_>>());
            let mut rows = vec![0; n * 3];
            b.for_each_rows_mut(&mut rows, 3, |r, piece| {
                for (row, i) in piece.chunks_mut(3).zip(r) {
                    row.fill(i);
                }
            });
            assert_eq!(rows, (0..n * 3).map(|i| i / 3).collect::<Vec<_>>());
            let list: Vec<usize> = (0..n).collect();
            assert_eq!(b.filter(&list, |x| x % 3 == 0).len(), n.div_ceil(3));
            assert!(b.len() >= 1);
        }
    }
}
