//! A per-row edge column in an adjacency's slot order (URSA-41).
//!
//! A weight column and an [`EdgeMask`] are per original edge **row**, and an
//! adjacency's `edge_ids[k]` is the row of slot `k`. A kernel that reads
//! `weights[edge_ids[k]]` at every slot makes a random 8-byte read per edge
//! per pass, over a column far larger than the cache: weighted PageRank
//! spent most of an iteration on it. Gathered once into slot order, the
//! column is read in step with the neighbours, sequentially.
//!
//! [`slot_weights`] and [`slot_mask`] make that copy for one call, in
//! parallel, and make none when the rows are grouped by source already
//! (`edge_ids[k] == k`): the column is then in slot order as it is.
//!
//! A kernel adopts it by gathering at the start of the call, over the
//! adjacency whose slots it walks (`topo.out()`, or `topo.incoming()` for a
//! kernel that reads the in-adjacency), and reading by slot:
//!
//! ```ignore
//! let w = slot_weights(adj, weights); // once per call
//! let lo = adj.offsets[u as usize] as usize;
//! let mut k = lo;
//! adj.for_each_neighbor(u, |v| {
//!     relax(v, w[k]); // was weights[adj.edge_ids(u)[k - lo] as usize]
//!     k += 1;
//! });
//! ```
//!
//! The values are the same ones in the same order, so a result changes by
//! no bit. The copy takes 8 bytes per edge for the call (a bit per edge for
//! a mask) and is dropped with it: nothing is cached across calls here.

use std::borrow::Cow;

use crate::parallel::*;
use crate::topology::{Adjacency, EdgeMask};

/// The slots gathered by one task.
const CHUNK: usize = 1 << 16;

/// `weights` (one per edge row) by `adj`'s slots: `w[k]` is the weight of
/// the edge in slot `k`, `weights[adj.edge_ids[k]]`. Borrowed when the rows
/// are in slot order already; otherwise one parallel pass, which builds the
/// adjacency's edge ids if nothing has yet.
///
/// # Panics
///
/// If `weights` is not one per slot.
pub(crate) fn slot_weights<'a>(adj: &Adjacency, weights: &'a [f64]) -> Cow<'a, [f64]> {
    assert_eq!(
        weights.len(),
        adj.n_slots(),
        "weights length must equal the edge count"
    );
    if adj.edge_ids.is_identity() {
        return Cow::Borrowed(weights);
    }
    let ids = &adj.edge_ids[..];
    let mut out = vec![0.0f64; ids.len()];
    out.par_chunks_mut(CHUNK)
        .zip(ids.par_chunks(CHUNK))
        .for_each(|(out, ids)| {
            for (w, &e) in out.iter_mut().zip(ids) {
                *w = weights[e as usize];
            }
        });
    Cow::Owned(out)
}

/// An [`EdgeMask`] by an adjacency's slots: see [`slot_mask`].
pub(crate) struct SlotMask<'a> {
    /// Slot `k` is kept when bit `k % 64` of word `k / 64` is set.
    words: Cow<'a, [u64]>,
}

/// `mask` (a bit per edge row) by `adj`'s slots: slot `k` is kept when the
/// mask keeps its row, `mask.keep(adj.edge_ids[k])`. Borrowed when the rows
/// are in slot order already; otherwise one parallel pass, which builds the
/// adjacency's edge ids if nothing has yet.
pub(crate) fn slot_mask<'a>(adj: &Adjacency, mask: &'a EdgeMask) -> SlotMask<'a> {
    let m = adj.n_slots();
    if adj.edge_ids.is_identity() && mask.n_edges() == m {
        return SlotMask {
            words: Cow::Borrowed(mask.words()),
        };
    }
    let ids = &adj.edge_ids[..];
    let mut words = vec![0u64; m.div_ceil(64)];
    words
        .par_chunks_mut(CHUNK / 64)
        .zip(ids.par_chunks(CHUNK))
        .for_each(|(words, ids)| {
            for (word, ids) in words.iter_mut().zip(ids.chunks(64)) {
                for (bit, &e) in ids.iter().enumerate() {
                    *word |= u64::from(mask.keep(e)) << bit;
                }
            }
        });
    SlotMask {
        words: Cow::Owned(words),
    }
}

impl SlotMask<'_> {
    /// Whether slot `k` is kept.
    #[inline(always)]
    pub(crate) fn keep(&self, k: usize) -> bool {
        (self.words[k >> 6] >> (k & 63)) & 1 == 1
    }

    /// How many of the slots `lo..hi` are kept.
    pub(crate) fn count(&self, lo: usize, hi: usize) -> usize {
        if lo >= hi {
            return 0;
        }
        let (first, last) = (lo >> 6, (hi - 1) >> 6);
        let from = !0u64 << (lo & 63);
        let upto = !0u64 >> (63 - ((hi - 1) & 63));
        if first == last {
            return (self.words[first] & from & upto).count_ones() as usize;
        }
        let whole: usize = self.words[first + 1..last]
            .iter()
            .map(|w| w.count_ones() as usize)
            .sum();
        (self.words[first] & from).count_ones() as usize
            + whole
            + (self.words[last] & upto).count_ones() as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::algo::linked::testing::next;
    use crate::topology::{NodeOrder, Topology};

    /// Random rows, sources and targets drawn alike: not grouped by source.
    fn rows(seed: u64, n: u32, m: usize) -> (Vec<u32>, Vec<u32>) {
        let mut st = seed;
        let mut pick = || (next(&mut st) % u64::from(n)) as u32;
        (0..m).map(|_| (pick(), pick())).unzip()
    }

    /// Every slot reads its row's weight and its row's bit, in both
    /// directions, on the plain and the compressed layout, relabelled or
    /// not; and a range's count is the count of its kept slots.
    #[test]
    fn slots_read_their_rows() {
        for (seed, n, m) in [(1, 1, 0), (2, 5, 3), (3, 40, 500), (4, 3000, 70_000)] {
            let mut st = seed;
            let weights: Vec<f64> = (0..m)
                .map(|_| (next(&mut st) % 1000) as f64 / 7.0)
                .collect();
            let keep: Vec<bool> = (0..m).map(|_| !next(&mut st).is_multiple_of(3)).collect();
            let mask = EdgeMask::from_bools(&keep);
            for order in [NodeOrder::AsGiven, NodeOrder::InDegree] {
                for packed in [false, true] {
                    let (src, dst) = rows(seed, n, m);
                    let t = Topology::build_ordered(n as usize, src, dst, order);
                    let t = if packed { t.compressed(None) } else { t };
                    for adj in [t.out(), t.incoming()] {
                        let w = slot_weights(adj, &weights);
                        let kept = slot_mask(adj, &mask);
                        let ids = &adj.edge_ids[..];
                        for (k, &e) in ids.iter().enumerate() {
                            assert_eq!(w[k].to_bits(), weights[e as usize].to_bits());
                            assert_eq!(kept.keep(k), keep[e as usize]);
                        }
                        for (lo, hi) in [(0, m), (m / 3, m / 2), (m / 2, m / 2), (1, 64.min(m))] {
                            let want = (lo..hi).filter(|&k| keep[ids[k] as usize]).count();
                            assert_eq!(kept.count(lo, hi), want, "{lo}..{hi} of {m}");
                        }
                    }
                }
            }
        }
    }

    /// Rows grouped by source are in slot order: nothing is copied.
    #[test]
    fn rows_grouped_by_source_are_borrowed() {
        let t = Topology::build(4, vec![0, 0, 1, 3], vec![1, 2, 0, 0]);
        let weights = [1.0, 2.0, 3.0, 4.0];
        let mask = EdgeMask::from_bools(&[true, false, true, true]);
        let out = t.out();
        if out.edge_ids.is_identity() {
            assert!(matches!(slot_weights(out, &weights), Cow::Borrowed(_)));
            assert!(matches!(slot_mask(out, &mask).words, Cow::Borrowed(_)));
        }
        let kept = slot_mask(out, &mask);
        assert_eq!(
            (0..4).map(|k| kept.keep(k)).collect::<Vec<_>>(),
            [true, false, true, true]
        );
        assert_eq!(&slot_weights(out, &weights)[..], &weights[..]);
    }
}
