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
//! no bit. Weighted PageRank reads its weights so, and weighted closeness
//! walks a [`SlotWeighted`], which gathers the mask too. The copy takes 8 bytes per edge for the call (a bit per edge for
//! a mask) and is dropped with it: nothing is cached across calls here.

use std::borrow::Cow;

use crate::parallel::*;
use crate::topology::{Adjacency, Direction, EdgeMask, Topology};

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

/// One adjacency's weights, and kept slots under a mask, by its slots.
struct SlotSide<'a> {
    adj: &'a Adjacency,
    w: Cow<'a, [f64]>,
    keep: Option<SlotMask<'a>>,
}

impl SlotSide<'_> {
    /// `f(v, w)` for each kept neighbour `v` of `u` and its edge's weight,
    /// in slot order.
    #[inline(always)]
    fn visit(&self, u: u32, f: &mut impl FnMut(u32, f64)) {
        let lo = self.adj.offsets[u as usize] as usize;
        let hi = self.adj.offsets[u as usize + 1] as usize;
        let w = &self.w[lo..hi];
        match (self.adj.is_packed(), &self.keep) {
            (false, None) => {
                for (&v, &w) in self.adj.plain_neighbors(u).iter().zip(w) {
                    f(v, w);
                }
            }
            (false, Some(keep)) => {
                for (k, (&v, &w)) in self.adj.plain_neighbors(u).iter().zip(w).enumerate() {
                    if keep.keep(lo + k) {
                        f(v, w);
                    }
                }
            }
            (true, keep) => {
                let mut k = 0;
                self.adj.for_each_neighbor(u, |v| {
                    if keep.as_ref().is_none_or(|m| m.keep(lo + k)) {
                        f(v, w[k]);
                    }
                    k += 1;
                });
            }
        }
    }
}

/// A weighted graph walked by slot (URSA-41): the weights, and the mask if
/// there is one, gathered once into the slot order of each adjacency a
/// direction walks, so [`Self::for_each`] reads them in step with the
/// neighbours. It visits the same neighbours with the same weights in the
/// same order as [`Topology::for_each_weighted_neighbor`] (out-adjacency
/// first under `Both`), so a kernel that switches to it changes no bit.
///
/// Gathering costs a pass over the edges and 8 bytes per edge (and a bit
/// per edge under a mask) for each adjacency walked, held for the call. It
/// pays where the searches are lean and many, as in weighted closeness (a
/// Dijkstra from every node): about a quarter less CPU time measured on
/// R-MAT graphs. It did not pay for one Dijkstra (`dijkstra_distances`,
/// `shortest_path_weighted`), nor measurably for weighted Brandes on large
/// graphs, whose per-edge heap, distance and predecessor work hides the
/// random weight read; those still read by edge row.
pub(crate) struct SlotWeighted<'a> {
    out: Option<SlotSide<'a>>,
    inc: Option<SlotSide<'a>>,
}

impl<'a> SlotWeighted<'a> {
    /// `weights` (one per edge row) and `mask` by the slots of the
    /// adjacencies `dir` walks; builds the in-adjacency if `dir` needs it.
    ///
    /// # Panics
    ///
    /// If `weights` is not one per edge.
    pub(crate) fn new(
        topo: &'a Topology,
        weights: &'a [f64],
        dir: Direction,
        mask: Option<&'a EdgeMask>,
    ) -> Self {
        let (out, inc) = match dir {
            Direction::Out => (true, false),
            Direction::In => (false, true),
            Direction::Both => (true, true),
        };
        Self::over(
            out.then(|| topo.out()),
            inc.then(|| topo.incoming()),
            weights,
            mask,
        )
    }

    /// [`Self::new`] over adjacencies the caller holds, such as an
    /// in-adjacency read for one call ([`Topology::incoming_for_call`]).
    pub(crate) fn over(
        out: Option<&'a Adjacency>,
        inc: Option<&'a Adjacency>,
        weights: &'a [f64],
        mask: Option<&'a EdgeMask>,
    ) -> Self {
        let side = |adj: &'a Adjacency| SlotSide {
            adj,
            w: slot_weights(adj, weights),
            keep: mask.map(|m| slot_mask(adj, m)),
        };
        SlotWeighted {
            out: out.map(side),
            inc: inc.map(side),
        }
    }

    /// `f(v, w)` for each neighbour `v` of `u` along the direction, over the
    /// mask, and the weight `w` of the edge: see the type.
    #[inline(always)]
    pub(crate) fn for_each(&self, u: u32, mut f: impl FnMut(u32, f64)) {
        if let Some(side) = &self.out {
            side.visit(u, &mut f);
        }
        if let Some(side) = &self.inc {
            side.visit(u, &mut f);
        }
    }
}

/// The weighted neighbours of a node, however they are read: by slot
/// ([`SlotWeighted`]) or by edge row ([`RowWeighted`]), the same either way.
pub(crate) trait WeightedNeighbors {
    /// `f(v, w)` for each neighbour `v` of `u` and the weight `w` of the
    /// edge, in slot order.
    fn for_each(&self, u: u32, f: impl FnMut(u32, f64));
}

impl WeightedNeighbors for SlotWeighted<'_> {
    #[inline(always)]
    fn for_each(&self, u: u32, f: impl FnMut(u32, f64)) {
        SlotWeighted::for_each(self, u, f);
    }
}

/// The weights read by edge row at each visit, `weights[edge_ids[k]]`
/// ([`Topology::for_each_weighted_neighbor`]), as the weighted kernels did
/// before URSA-41: the reference the slot walk is checked against.
#[cfg(test)]
pub(crate) struct RowWeighted<'a> {
    pub(crate) topo: &'a Topology,
    pub(crate) weights: &'a [f64],
    pub(crate) dir: Direction,
    pub(crate) mask: Option<&'a EdgeMask>,
}

#[cfg(test)]
impl WeightedNeighbors for RowWeighted<'_> {
    #[inline(always)]
    fn for_each(&self, u: u32, f: impl FnMut(u32, f64)) {
        self.topo
            .for_each_weighted_neighbor(u, self.weights, self.dir, self.mask, f);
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

    /// A [`SlotWeighted`] walk visits what the row walk
    /// ([`Topology::for_each_weighted_neighbor`]) does, neighbour for
    /// neighbour and weight bit for weight bit, NaN, zero and negative
    /// weights among them, in every direction, masked or not, on the plain
    /// and the compressed layout, relabelled or not.
    #[test]
    fn slot_walk_visits_what_the_row_walk_does() {
        let odd = [0.0, -0.0, f64::NAN, -2.5, f64::INFINITY];
        for (seed, n, m) in [(5, 1, 0), (6, 7, 30), (7, 300, 4000)] {
            let mut st = seed;
            let weights: Vec<f64> = (0..m)
                .map(|_| match next(&mut st) % 8 {
                    r @ 0..=4 => odd[r as usize],
                    _ => (next(&mut st) % 1000) as f64 / 7.0,
                })
                .collect();
            let keep: Vec<bool> = (0..m).map(|_| !next(&mut st).is_multiple_of(3)).collect();
            let mask = EdgeMask::from_bools(&keep);
            for order in [NodeOrder::AsGiven, NodeOrder::InDegree] {
                for packed in [false, true] {
                    let (src, dst) = rows(seed, n, m);
                    let t = Topology::build_ordered(n as usize, src, dst, order);
                    let t = if packed { t.compressed(None) } else { t };
                    for dir in [Direction::Out, Direction::In, Direction::Both] {
                        for mask in [None, Some(&mask)] {
                            let sw = SlotWeighted::new(&t, &weights, dir, mask);
                            for u in 0..n {
                                let (mut got, mut want) = (Vec::new(), Vec::new());
                                sw.for_each(u, |v, w| got.push((v, w.to_bits())));
                                t.for_each_weighted_neighbor(u, &weights, dir, mask, |v, w| {
                                    want.push((v, w.to_bits()))
                                });
                                assert_eq!(got, want, "{dir:?} packed={packed} u={u}");
                            }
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
