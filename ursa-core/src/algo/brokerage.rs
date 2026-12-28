//! Structural holes and local structure (URSA-191): who stands between
//! groups that are not joined otherwise.
//!
//! - [`constraint`] and [`effective_size`] are Burt's measures (*Structural
//!   Holes*, 1992). Both read the ties of a node with their *mutual weight*
//!   `m_uv = a_uv + a_vu`, the weight of the rows each way between two nodes
//!   (see [`super::undirected::mutual_weights`]), self-loops dropped: a node
//!   is no contact of its own.
//! - [`local_efficiency`] is Latora and Marchiori's (2001): how well a node's
//!   neighbours reach each other without it.
//! - [`local_bridges`] are the edges whose ends have no common neighbour
//!   (Granovetter 1973), each with its *span*, how far apart its ends are
//!   without it.
//!
//! The first three read a node's *ego net*: its neighbours and the ties
//! between them, which are triangles of the graph. Each kernel finds a
//! triangle as few times as the order of its sums lets it:
//!
//! - the unweighted effective size is a sum in integers, so each triangle is
//!   found once, over oriented lists ([`Forward`]);
//! - constraint sums over the common neighbours of a tie's ends, so each tie
//!   is taken once, for both ends ([`each_tie`]);
//! - local efficiency searches the ego nets themselves, each tie of one found
//!   once, over the oriented lists ([`Ego`]);
//! - the weighted effective size is one long sum per node in the order of its
//!   neighbours, so each tie of each ego net is needed at both its ends: found
//!   in the shorter lists, and put in its place in the sum ([`Rows`]).
//!
//! All mark the neighbours of one node in a bitmap and look those of others up
//! in it, `O(m^1.5)` in all at worst. Every sum of floats belongs to one node or
//! one tie and runs in the order of the neighbours, so the results are the same
//! bits on any thread count.

use std::cmp::Reverse;
use std::ops::Range;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::Mutex;

use super::biconnected::Lowpoint;
use super::triangle::{lower_bound, undirected_view, Forward};
use super::two_edge::TwoEdge;
use super::undirected::mutual_weights;
use crate::blocks::{for_each_task, Blocks};
use crate::parallel::*;
use crate::prefetch::prefetch;
use crate::topology::{EdgeMask, Topology, UndirectedCsr};

/// How many nodes one task takes, and the degree from which a node is one of
/// its own.
const BLOCK: usize = 8;
const ALONE: usize = if cfg!(test) { 16 } else { 256 };

/// `f(u, scratch)` for each of the nodes `0..n`, in parallel, in order.
///
/// What a node costs here grows faster than its degree, up to the square of it,
/// so the nodes of high degree are taken first, the highest before the others.
/// Many of them can be next to each other, where the nodes are numbered by
/// degree all of them: in blocks, one task would have the most of the work,
/// and one that begins late would outlast the rest.
fn each_with<S: Default + Send, T: Send>(
    n: usize,
    degree: impl Fn(usize) -> usize + Sync,
    f: impl Fn(usize, &mut S) -> T + Sync,
) -> Vec<T> {
    let mut hubs: Vec<usize> = (0..n).filter(|&u| degree(u) >= ALONE).collect();
    hubs.sort_by_key(|&u| Reverse(degree(u)));
    // The tasks in the order they are to be begun, whichever thread is free.
    let next = AtomicUsize::new(0);
    let mut done: Vec<(usize, Vec<T>)> =
        each_of(hubs.len() + n.div_ceil(BLOCK), 1, |_, scratch: &mut S| {
            let task = next.fetch_add(1, Relaxed);
            if let Some(&u) = hubs.get(task) {
                return (task, vec![f(u, scratch)]);
            }
            let first = (task - hubs.len()) * BLOCK;
            let nodes = (first..(first + BLOCK).min(n)).filter(|&u| degree(u) < ALONE);
            (task, nodes.map(|u| f(u, scratch)).collect())
        });
    done.sort_unstable_by_key(|d| d.0);
    let others = done.split_off(hubs.len());
    let of_hubs = done.into_iter().flat_map(|d| d.1);
    let mut of_hubs: Vec<(usize, T)> = hubs.into_iter().zip(of_hubs).collect();
    of_hubs.sort_unstable_by_key(|h| h.0);
    let mut of_hubs = of_hubs.into_iter().peekable();
    let mut others = others.into_iter().flat_map(|d| d.1);
    let one = |u| match of_hubs.next_if(|h| h.0 == u) {
        Some((_, x)) => x,
        None => others.next().expect("one per node"),
    };
    (0..n).map(one).collect()
}

/// `f(i, scratch)` for each of `0..n`, in parallel, in order, `block` to a
/// task. A task takes a scratch that an earlier one is done with, so there are
/// about as many as threads.
fn each_of<S: Default + Send, T: Send>(
    n: usize,
    block: usize,
    f: impl Fn(usize, &mut S) -> T + Sync,
) -> Vec<T> {
    each_from(&Mutex::default(), n, block, f)
}

/// [`each_of`] with the scratches of `pool`, which it leaves there.
fn each_from<S: Default + Send, T: Send>(
    pool: &Mutex<Vec<S>>,
    n: usize,
    block: usize,
    f: impl Fn(usize, &mut S) -> T + Sync,
) -> Vec<T> {
    let blocks: Vec<Vec<T>> = (0..n.div_ceil(block))
        .into_par_iter()
        .map(|b| {
            let mut scratch = pool.lock().unwrap().pop().unwrap_or_default();
            let done = (b * block..((b + 1) * block).min(n))
                .map(|i| f(i, &mut scratch))
                .collect();
            pool.lock().unwrap().push(scratch);
            done
        })
        .collect();
    blocks.into_iter().flatten().collect()
}

/// `of(weights of u's ties)` for each node `u`.
fn per_node(adj: &UndirectedCsr, m: &[f64], of: impl Fn(&[f64]) -> f64 + Sync) -> Vec<f64> {
    (0..adj.offsets.len() - 1)
        .into_par_iter()
        .map(|u| of(&m[adj.offsets[u] as usize..adj.offsets[u + 1] as usize]))
        .collect()
}

/// Burt's constraint of each node over the edges `mask` keeps: how far its
/// ties lead back to one group,
///
/// ```text
/// c(u) = sum over neighbours v of (p_uv + sum over q of p_uq p_qv)^2
/// ```
///
/// with `p_uv` the share of `u`'s mutual weight that is with `v`, and `q` the
/// neighbours the two have in common. `None` for a node with no tie.
pub fn constraint(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
) -> Vec<Option<f64>> {
    let (adj, m) = mutual_weights(topo, weights, mask);
    let total = per_node(&adj, &m, |m| m.iter().sum());
    // Per slot `u, v`, what `u` has with `v`, straight and through each common
    // neighbour, times `u`'s total: the bits of an `f64`. Both slots of a tie
    // come out of one pass over the common neighbours, in their order.
    let bits = |x: f64| AtomicU64::new(x.to_bits());
    let invested: Vec<AtomicU64>;
    if weights.is_some() {
        invested = m.par_iter().map(|&m| bits(m)).collect();
        each_tie(
            &adj,
            |uq, q| (m[uq], total[q as usize], m[uq] / total[q as usize]),
            |there, back| (m[there], m[back]),
            |(there, back), &(m_uq, total, share), vq| {
                *there += m_uq * (m[vq] / total);
                *back += m[vq] * share;
            },
            |there, back, sums| {
                invested[there].store(sums.0.to_bits(), Relaxed);
                invested[back].store(sums.1.to_bits(), Relaxed);
            },
        );
    } else {
        // Every mutual weight is 1 or 2, by which a product is exact: both
        // sums are the same to the bit, and a byte holds a weight.
        let bytes: Vec<u8> = m.par_iter().map(|&m| m as u8).collect();
        drop(m);
        let m = bytes;
        invested = m.par_iter().map(|&m| bits(f64::from(m))).collect();
        each_tie(
            &adj,
            |uq, q| f64::from(m[uq]) / total[q as usize],
            |there, _| f64::from(m[there]),
            |sum, share, vq| *sum += f64::from(m[vq]) * share,
            |there, back, sum| {
                invested[there].store(sum.to_bits(), Relaxed);
                invested[back].store(sum.to_bits(), Relaxed);
            },
        );
    }
    (0..topo.n_nodes())
        .into_par_iter()
        .map(|u| {
            let mine = &invested[adj.offsets[u] as usize..adj.offsets[u + 1] as usize];
            let share = |x: &AtomicU64| f64::from_bits(x.load(Relaxed)) / total[u];
            (!mine.is_empty()).then(|| mine.iter().map(|x| share(x).powi(2)).sum())
        })
        .collect()
}

/// Adds something up over the common neighbours of the ends of each tie `u - v`
/// of `adj` that has any, each tie taken once, in parallel: from
/// `begin(slot of v in u's list, slot of u in v's)`, `add(sum, what `about`
/// says, slot of q in v's list)` for each common neighbour `q`, ascending, then
/// `end` with the slots `begin` had and the sum. `about(slot of q in u's list,
/// q)` is asked once for all of `u`'s ties.
///
/// `u` is the end of higher degree. Its neighbours are marked, and the list of
/// each `v` below it is read once: over all ties, the lengths of the shorter
/// lists.
fn each_tie<N: Send, A>(
    adj: &UndirectedCsr,
    about: impl Fn(usize, u32) -> N + Sync,
    begin: impl Fn(usize, usize) -> A + Sync,
    add: impl Fn(&mut A, &N, usize) + Sync,
    end: impl Fn(usize, usize, A) + Sync,
) {
    struct Scratch<N> {
        near: Marks,
        /// Of the nodes in `near`, their places in the current node's list.
        place: Vec<u32>,
        about: Vec<N>,
        /// Where in the list of `v` the common neighbours are.
        shared: Vec<u32>,
    }
    impl<N> Default for Scratch<N> {
        fn default() -> Self {
            Scratch {
                near: Marks::default(),
                place: Vec::new(),
                about: Vec::new(),
                shared: Vec::new(),
            }
        }
    }
    let n = adj.offsets.len() - 1;
    let degree = |u: usize| adj.degree(u as u32);
    each_with(n, degree, |u, scratch: &mut Scratch<N>| {
        let (from, mine) = (adj.offsets[u] as usize, adj.neighbors(u as u32));
        if mine.len() < 2 {
            return;
        }
        let near = &mut scratch.near;
        near.set(n, mine.iter().copied());
        scratch.place.resize(n, 0);
        scratch.about.clear();
        for (i, &v) in mine.iter().enumerate() {
            scratch.place[v as usize] = i as u32;
            scratch.about.push(about(from + i, v));
        }
        for (i, &v) in mine.iter().enumerate() {
            let offsets = |v| prefetch(&adj.offsets, v as usize);
            whole_ahead(mine, i, offsets, |_, v| {
                if adj.degree(v) <= mine.len() {
                    fetch_first(adj.neighbors(v));
                }
            });
            let (start, theirs) = (adj.offsets[v as usize] as usize, adj.neighbors(v));
            if theirs.len() < 2 || !lower(adj, v, u as u32) {
                continue;
            }
            let shared = near.gather(theirs, &mut scratch.shared);
            if shared.is_empty() {
                continue;
            }
            let back = theirs.binary_search(&(u as u32));
            let back = start + back.expect("a tie is in both lists");
            let mut sum = begin(from + i, back);
            for &k in shared {
                let q = theirs[k as usize] as usize;
                let about = &scratch.about[scratch.place[q] as usize];
                add(&mut sum, about, start + k as usize);
            }
            end(from + i, back, sum);
        }
        near.clear(mine.iter().copied());
    });
}

/// [`effective_size`]'s two columns, one entry per node, `None` for a node
/// with no tie.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EffectiveSize {
    /// The neighbours, less what is redundant between them.
    pub size: Vec<Option<f64>>,
    /// `size` over the number of neighbours.
    pub efficiency: Vec<Option<f64>>,
}

/// Burt's effective size of each node's network over the edges `mask` keeps:
/// its neighbours, less how far each is reached through the others too,
///
/// ```text
/// e(u) = sum over neighbours v of (1 - sum over q of p_uq m_vq / max(m_v))
/// ```
///
/// with `p_uq` as in [`constraint`], `max(m_v)` the weight of `v`'s strongest
/// tie, and `q` the neighbours the two have in common. With all ties equal it
/// is Borgatti's `n - 2t / n`, for `n` neighbours with `t` ties between them.
pub fn effective_size(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
) -> EffectiveSize {
    if weights.is_none() {
        if let Some(ties) = Forward::gather_ways(topo, mask) {
            return effective_size_of(topo.n_nodes(), &ties);
        }
    }
    effective_size_by_ties(mutual_weights(topo, weights, mask))
}

/// [`effective_size`] over the ties and their mutual weights.
fn effective_size_by_ties((adj, m): (UndirectedCsr, Vec<f64>)) -> EffectiveSize {
    let strongest = per_node(&adj, &m, |m| m.iter().copied().fold(0.0, f64::max));
    let above = Above::of(&adj, &m);
    let degree = |u: usize| adj.degree(u as u32);
    let size = each_with(adj.offsets.len() - 1, degree, |u, rows: &mut Rows| {
        let mine = &m[adj.offsets[u] as usize..adj.offsets[u + 1] as usize];
        if mine.is_empty() {
            return None;
        }
        let redundant = rows.redundant(&adj, &m, &strongest, &above, u as u32);
        Some(mine.len() as f64 - redundant / mine.iter().sum::<f64>())
    });
    let efficiency = size
        .iter()
        .enumerate()
        .map(|(u, s)| s.map(|s| s / adj.degree(u as u32) as f64))
        .collect();
    EffectiveSize { size, efficiency }
}

/// Of each node with [`WAIT_LEAST`] ties or more, those to the nodes above it:
/// of higher degree ([`lower`]). At most `sqrt(2 m)` per node, and side by side
/// with their weights.
struct Above {
    offsets: Vec<u64>,
    ends: Vec<u32>,
    weights: Vec<f64>,
}

impl Above {
    fn of(adj: &UndirectedCsr, m: &[f64]) -> Above {
        let blocks = Blocks::of_offsets(&adj.offsets);
        let is_above = |v: u32| move |w: &u32| lower(adj, v, *w);
        let has_any = |v: &usize| adj.degree(*v as u32) >= WAIT_LEAST;
        let mut offsets = Vec::with_capacity(adj.offsets.len());
        offsets.push(0);
        let counts = blocks.map(|nodes| {
            let count = |v| adj.neighbors(v).iter().filter(|w| is_above(v)(w)).count();
            let count = |v| if has_any(&v) { count(v as u32) } else { 0 };
            nodes.map(|v| count(v) as u64).collect::<Vec<_>>()
        });
        for count in counts.iter().flatten() {
            offsets.push(offsets.last().unwrap() + count);
        }
        let size = *offsets.last().unwrap() as usize;
        let (mut ends, mut weights) = (vec![0; size], vec![0.0; size]);
        let mut parts = Vec::new();
        let (mut ends_left, mut weights_left) = (&mut ends[..], &mut weights[..]);
        for nodes in blocks.ranges() {
            let size = (offsets[nodes.end] - offsets[nodes.start]) as usize;
            let (e, w);
            (e, ends_left) = ends_left.split_at_mut(size);
            (w, weights_left) = weights_left.split_at_mut(size);
            parts.push((nodes, e, w));
        }
        for_each_task(parts, |(nodes, ends, weights)| {
            let mut to = ends.iter_mut().zip(weights);
            for v in nodes.filter(has_any) {
                let first = adj.offsets[v] as usize;
                for (&w, m) in adj.neighbors(v as u32).iter().zip(&m[first..]) {
                    if is_above(v as u32)(&w) {
                        let (end, weight) = to.next().expect("as many as were counted");
                        (*end, *weight) = (w, *m);
                    }
                }
            }
        });
        Above {
            offsets,
            ends,
            weights,
        }
    }

    /// The ends of `v`'s ties, ascending, and their weights.
    fn ties(&self, v: u32) -> (&[u32], &[f64]) {
        let list = self.offsets[v as usize] as usize..self.offsets[v as usize + 1] as usize;
        (&self.ends[list.clone()], &self.weights[list])
    }
}

/// Adds up what is redundant between the neighbours of one node `u` after
/// another: over each neighbour `v`, a row, the neighbours `q` that `v` and `u`
/// have in common.
///
/// A row is read from `v`'s list, which for most ties is the shorter one or not
/// much longer. Where it is far longer the row waits, and is put together from
/// the other side: a `q` whose list is read has `v` in it, and one that waits
/// too is found with `v` in the list of the lower of the two ([`Above`]). The
/// terms are then added up row by row, each in the order of `q`.
#[derive(Default)]
struct Rows {
    near: Marks,
    /// Of the nodes in `near`, their places among the neighbours of `u`.
    place: Vec<u32>,
    shared: Vec<u32>,
    /// Of each neighbour of `u`, the number of its row among those that wait,
    /// from 1, or 0.
    row: Vec<u32>,
    /// The terms of the rows that do not, in order, and how many each has.
    terms: Vec<f64>,
    counts: Vec<u32>,
    /// The rows that wait, by the place of `q`: the weight of the tie between
    /// `v` and `q`, and a bit where there is one. All bits are 0 between nodes.
    /// Row 0 takes what belongs to none.
    weights: Vec<f64>,
    filled: Vec<u64>,
}

/// How many times longer than `u`'s list one is that is not read for `u`.
const WAIT_RATIO: usize = 2;

/// How many weights are asked for ahead of the one read: few of them are in
/// one cache line, which makes them the most of what is read.
const FETCHED: usize = 32;

/// Brings the weights at the places `shared[some]` into cache.
#[inline(always)]
fn fetch_at(weights: &[f64], shared: &[u32], some: Range<usize>) {
    let end = some.end.min(shared.len());
    for &k in shared.get(some.start..end).unwrap_or_default() {
        prefetch(weights, k as usize);
    }
}

/// The least degree of a node whose row waits: less is soon read.
const WAIT_LEAST: usize = 64;

/// How many entries the rows that wait may have room for in all.
const MOST_WAITING: usize = 1 << 21;

impl Rows {
    fn redundant(
        &mut self,
        adj: &UndirectedCsr,
        m: &[f64],
        strongest: &[f64],
        above: &Above,
        u: u32,
    ) -> f64 {
        let near = adj.neighbors(u);
        if near.len() < 2 {
            return 0.0;
        }
        let n = adj.offsets.len() - 1;
        let mine = &m[adj.offsets[u as usize] as usize..][..near.len()];
        self.near.set(n, near.iter().copied());
        self.place.resize(n, 0);
        for (i, &v) in near.iter().enumerate() {
            self.place[v as usize] = i as u32;
        }
        self.row.clear();
        self.row.resize(near.len(), 0);
        let words = near.len().div_ceil(64);
        let most_rows = MOST_WAITING / near.len();
        let mut waiting = 0;
        if !above.ends.is_empty() {
            let least = WAIT_LEAST.max(WAIT_RATIO * near.len());
            for (&v, row) in near.iter().zip(&mut self.row) {
                if adj.degree(v) >= least && waiting + 1 < most_rows {
                    waiting += 1;
                    *row = waiting as u32;
                }
            }
        }
        if waiting > 0 {
            let size = (waiting + 1) * near.len();
            self.weights.resize(size.max(self.weights.len()), 0.0);
            let size = (waiting + 1) * words;
            self.filled.resize(size.max(self.filled.len()), 0);
        }
        self.terms.clear();
        self.counts.clear();
        let mut sum = 0.0;
        for (i, &v) in near.iter().enumerate() {
            let offsets = |v| prefetch(&adj.offsets, v as usize);
            whole_ahead(near, i, offsets, |i, v| {
                fetch_first(match self.row[i] {
                    0 => adj.neighbors(v),
                    _ => above.ties(v).0,
                });
            });
            if self.row[i] != 0 {
                let (theirs, weights) = above.ties(v);
                let shared = self.near.gather(theirs, &mut self.shared);
                fetch_at(weights, shared, 0..FETCHED);
                for (at, &k) in shared.iter().enumerate() {
                    fetch_at(weights, shared, at + FETCHED..at + FETCHED + 1);
                    let j = self.place[theirs[k as usize] as usize] as usize;
                    for (row, q) in [(self.row[i], j), (self.row[j], i)] {
                        let row = row as usize;
                        self.weights[row * near.len() + q] = weights[k as usize];
                        self.filled[row * words + q / 64] |= 1 << (q % 64);
                    }
                }
                continue;
            }
            let theirs = adj.neighbors(v);
            let weights = &m[adj.offsets[v as usize] as usize..][..theirs.len()];
            let shared = self.near.gather(theirs, &mut self.shared);
            if shared.is_empty() && waiting == 0 {
                continue;
            }
            let most = strongest[v as usize];
            let place = &self.place[..];
            fetch_at(weights, shared, 0..FETCHED);
            let fetch = |at| fetch_at(weights, shared, at + FETCHED..at + FETCHED + 1);
            // With none waiting, neither has this one to.
            if waiting == 0 {
                for (at, &k) in shared.iter().enumerate() {
                    fetch(at);
                    let j = place[theirs[k as usize] as usize] as usize;
                    sum += mine[j] * (weights[k as usize] / most);
                }
                continue;
            }
            self.counts.push(shared.len() as u32);
            let (word, bit) = (i / 64, 1u64 << (i % 64));
            let (row, waiting) = (&self.row[..], &mut self.weights[..]);
            let filled = &mut self.filled[..];
            self.terms.extend(shared.iter().enumerate().map(|(at, &k)| {
                fetch(at);
                let j = place[theirs[k as usize] as usize] as usize;
                let weight = weights[k as usize];
                // Which wait is as good as random: no branch on it.
                let row = row[j] as usize;
                waiting[row * near.len() + i] = weight;
                filled[row * words + word] |= bit;
                mine[j] * (weight / most)
            }));
        }
        self.near.clear(near.iter().copied());
        if waiting == 0 {
            return sum;
        }

        self.filled[..words].fill(0);
        let mut terms = &self.terms[..];
        let mut counts = self.counts.iter();
        for (&v, &row) in near.iter().zip(&self.row) {
            if row == 0 {
                let count = *counts.next().expect("one per row read");
                let (row, rest) = terms.split_at(count as usize);
                row.iter().for_each(|term| sum += term);
                terms = rest;
                continue;
            }
            let most = strongest[v as usize];
            let row = row as usize;
            let weights = &self.weights[row * near.len()..][..near.len()];
            let filled = &mut self.filled[row * words..][..words];
            for (word, bits) in filled.iter_mut().enumerate() {
                while *bits != 0 {
                    let q = word * 64 + bits.trailing_zeros() as usize;
                    sum += mine[q] * (weights[q] / most);
                    *bits &= *bits - 1;
                }
            }
        }
        sum
    }
}

/// [`effective_size`] without weights, over the lists of
/// [`Forward::gather_ways`].
///
/// A tie then weighs 1 or 2, so every term of `redundant` is a multiple of
/// 1/2, and it is added up in halves, in integers: in any order, each triangle
/// found once, as [`super::per_node_triangles`] finds them. That sum is exact
/// in an `f64` too (a term is at most 2, and there are fewer than 2^33), so
/// the result is that of the sum in order, to the bit.
fn effective_size_of(n: usize, ties: &Forward) -> EffectiveSize {
    let ranked = ties.order.len();
    let zeros = || (0..ranked).map(|_| AtomicU32::new(0)).collect::<Vec<_>>();
    // Per rank, how many ties, and how many of them run both ways.
    let (degree, both) = (zeros(), zeros());
    Blocks::of_offsets(&ties.offsets).for_each(|ranks| {
        for u in ranks {
            let list = ties.list(u as u32);
            degree[u].fetch_add(list.len() as u32, Relaxed);
            for &tie in list {
                degree[tie as usize >> 1].fetch_add(1, Relaxed);
                if tie & 1 == 1 {
                    both[tie as usize >> 1].fetch_add(1, Relaxed);
                    both[u].fetch_add(1, Relaxed);
                }
            }
        }
    });
    // The halves in 1 over the weight of a rank's strongest tie.
    let halves = |r: u32| match both[r as usize].load(Relaxed) {
        0 => 2,
        _ => 1,
    };
    let redundant: Vec<AtomicU64> = (0..ranked).map(|_| AtomicU64::new(0)).collect();

    /// Of an entry of the marked list: the weight of its tie, its halves, and
    /// what the triangles found with it add to its own sum.
    type Above = (u32, u32, u64);
    #[derive(Default)]
    struct Scratch {
        near: Marks,
        /// Of the ranks in `near`, their places in the current list.
        place: Vec<u32>,
        above: Vec<Above>,
        shared: Vec<u32>,
    }
    let above = |u: usize| ties.list(u as u32).len();
    each_with(ranked, above, |u, scratch: &mut Scratch| {
        let list = ties.list(u as u32);
        if list.len() < 2 {
            return;
        }
        let Scratch {
            near,
            place,
            above,
            shared,
        } = scratch;
        place.resize(ranked, 0);
        above.clear();
        for (i, &tie) in list.iter().enumerate() {
            place[tie as usize >> 1] = i as u32;
            above.push(((tie & 1) + 1, halves(tie >> 1), 0));
        }
        near.set(ranked, list.iter().map(|tie| tie >> 1));
        let last = list[list.len() - 1] | 1;
        let of_u = halves(u as u32);
        let mut sum_u = 0;
        for (i, &tie) in list[..list.len() - 1].iter().enumerate() {
            let theirs = ties.list(tie >> 1);
            let rest = &list[i + 1..];
            let (uv, of_v, _) = above[i];
            let mut sum_v = 0;
            // The triangle of `u`, `v` and `w`, at place `j` in `u`'s list.
            let mut close = |j: usize, tie: u32| {
                let (uw, of_w, sum_w) = &mut above[j];
                let vw = (tie & 1) + 1;
                sum_u += u64::from(vw * (*uw * of_v + uv * *of_w));
                sum_v += u64::from(*uw * (vw * of_u + uv * *of_w));
                *sum_w += u64::from(uv * (vw * of_u + *uw * of_v));
            };
            if rest.len() * 16 < theirs.len() {
                let mut at = 0;
                for (j, &tie) in rest.iter().enumerate() {
                    at = lower_bound(theirs, at, tie & !1);
                    match theirs.get(at) {
                        None => break,
                        Some(&found) if found >> 1 == tie >> 1 => close(i + 1 + j, found),
                        _ => {}
                    }
                }
            } else {
                shared.resize(theirs.len().max(shared.len()), 0);
                let mut count = 0;
                for &tie in theirs {
                    if tie > last {
                        break;
                    }
                    shared[count] = tie;
                    count += usize::from(near.has(tie >> 1));
                }
                for &tie in &shared[..count] {
                    close(place[tie as usize >> 1] as usize, tie);
                }
            }
            above[i].2 += sum_v;
        }
        near.clear(list.iter().map(|tie| tie >> 1));
        if sum_u > 0 {
            redundant[u].fetch_add(sum_u, Relaxed);
            for (&tie, &(_, _, sum)) in list.iter().zip(&*above) {
                if sum > 0 {
                    redundant[tie as usize >> 1].fetch_add(sum, Relaxed);
                }
            }
        }
    });
    let (mut size, mut efficiency) = (vec![None; n], vec![None; n]);
    for (r, &v) in ties.order.iter().enumerate() {
        let degree = f64::from(degree[r].load(Relaxed));
        let weight = degree + f64::from(both[r].load(Relaxed));
        let redundant = redundant[r].load(Relaxed) as f64 / 2.0;
        let s = degree - redundant / weight;
        size[v as usize] = Some(s);
        efficiency[v as usize] = Some(s / degree);
    }
    EffectiveSize { size, efficiency }
}

/// The local efficiency of each node over the edges `mask` keeps, read as
/// undirected: the mean, over the pairs of its neighbours, of one over the
/// distance between them in the subgraph of the neighbours alone, 0 where
/// there is no path. 0 for a node of fewer than two neighbours.
///
/// The distances of one ego net take a breadth-first search from each
/// neighbour, 512 of them run as one ([`batch_counts`]). Those of a hub
/// of `d` neighbours with `e` ties between them cost up to `d e / 512` steps a
/// level, less what the order of the searches saves, which on a graph with
/// large hubs is still more than finding the ties. The ego nets of the largest
/// hubs are taken one at a time, each by all threads: any one of them can be
/// most of the work, and several at once most of the memory.
pub fn local_efficiency(topo: &Topology, mask: Option<&EdgeMask>) -> Vec<f64> {
    let view = undirected_view(topo, mask);
    let adj = view.get();
    let (ties, rank1) = Forward::ranked(adj);
    let n = topo.n_nodes();
    let degree = |u: usize| adj.degree(u as u32);
    let mean = |u: usize, ego: &mut Ego, search: &mut Search, pool: Option<&_>| {
        let k = degree(u) as u64;
        let ordered = k * k.saturating_sub(1);
        if !ego.gather(&ties, &rank1, adj.neighbors(u as u32), pool.is_some()) {
            return 0.0;
        }
        if ego.targets.len() as u64 == ordered {
            return 1.0;
        }
        let counts = distance_counts(ego, search, pool);
        let sum: f64 = (1u32..)
            .zip(&counts)
            .map(|(d, &pairs)| pairs as f64 / f64::from(d))
            .sum();
        sum / ordered as f64
    };
    // The hubs one after another, the work of each shared out: their ego nets
    // are the large ones, and there is one at a time.
    let is_hub = |u: usize| degree(u) >= SHARED_OUT;
    let of_hubs: Vec<(usize, f64)> = {
        let (mut ego, mut search) = (Ego::default(), Search::default());
        let pool = Mutex::default();
        (0..n)
            .filter(|&u| is_hub(u))
            .map(|u| (u, mean(u, &mut ego, &mut search, Some(&pool))))
            .collect()
    };
    let mut means = each_with(n, degree, |u, (ego, search): &mut (Ego, Search)| {
        if is_hub(u) {
            return 0.0;
        }
        mean(u, ego, search, None)
    });
    for (u, mean) in of_hubs {
        means[u] = mean;
    }
    means
}

/// The ties between a node's neighbours: a small graph of those that have one,
/// numbered by component, and in it by falling rank ([`Forward`]). The nodes
/// that most lists have in common are then side by side in memory, and first in
/// every list, each ascending.
#[derive(Default)]
struct Ego {
    offsets: Vec<usize>,
    targets: Vec<u32>,
    /// The components, of two nodes or more each.
    parts: Vec<Range<usize>>,
    // What `gather` works in, `i` being a neighbour's place among the others.
    /// The rank at `i`, falling.
    ranks: Vec<u32>,
    /// The ranks in `ranks`, and the `i` of each.
    near: Marks,
    place: Vec<u32>,
    /// The ties, each at its later end: those of `i` are
    /// `found[starts[i]..starts[i + 1]]`, ascending.
    found: Vec<u32>,
    starts: Vec<usize>,
    /// How many ties `i` has, those at their other ends too.
    degree: Vec<u32>,
    /// The first of `i`'s component, once each is found; before, an earlier
    /// one of it.
    first: Vec<u32>,
    /// Of a component's first, how many it has, then the next one's number.
    next: Vec<u32>,
    /// The number of `i` in the graph.
    number: Vec<u32>,
}

impl Ego {
    /// The graph of the ties between the nodes `near`. False where there is
    /// none.
    ///
    /// The result is the same `shared` out among the threads or not.
    fn gather(&mut self, ties: &Forward, rank1: &[u32], near: &[u32], shared: bool) -> bool {
        self.ranks.clear();
        let ranks = near.iter().map(|&v| rank1[v as usize]);
        self.ranks.extend(ranks.filter(|r| *r != 0).map(|r| r - 1));
        self.ranks.sort_unstable_by_key(|&r| Reverse(r));
        if self.ranks.len() < 2 {
            return false;
        }
        match shared {
            true => self.find_shared(ties),
            false => self.find(ties),
        }
        if self.found.is_empty() {
            return false;
        }
        self.split();
        match shared {
            true => self.fill_shared(),
            false => self.fill(),
        }
        true
    }

    /// Finds each tie once, in the oriented list of its lower end.
    fn find(&mut self, ties: &Forward) {
        self.begin(ties);
        let mut found = std::mem::take(&mut self.found);
        for i in 0..self.ranks.len() {
            self.place[self.ranks[i] as usize] = i as u32;
            let first = found.len();
            self.find_of(ties, i, &mut found);
            for &j in &found[first..] {
                self.degree[j as usize] += 1;
            }
            self.degree[i] = (found.len() - first) as u32;
            self.starts.push(found.len());
        }
        self.found = found;
        self.near.clear(self.ranks.iter().copied());
    }

    /// [`Ego::find`], a block of nodes to a task.
    fn find_shared(&mut self, ties: &Forward) {
        self.begin(ties);
        for (i, &r) in self.ranks.iter().enumerate() {
            self.place[r as usize] = i as u32;
        }
        let ego = &*self;
        let blocks = Blocks::of_costs(ego.ranks.len(), |i| ties.list(ego.ranks[i]).len() as u64);
        let parts: Vec<(Vec<u32>, Vec<u32>)> = blocks.map(|nodes| {
            let (mut found, mut counts) = (Vec::new(), Vec::new());
            for i in nodes {
                let first = found.len();
                ego.find_of(ties, i, &mut found);
                counts.push((found.len() - first) as u32);
            }
            (found, counts)
        });
        for (found, counts) in parts {
            for count in counts {
                self.degree[self.starts.len() - 1] = count;
                self.starts
                    .push(self.starts.last().unwrap() + count as usize);
            }
            self.found.extend(found);
        }
        // How many ties each has at their other ends.
        let k = self.ranks.len();
        let blocks = Blocks::with_count(k, current_num_threads(), |i| self.starts[i] as u64);
        let counts = blocks.map(|nodes| {
            let mut counts = vec![0; k];
            for &j in &self.found[self.starts[nodes.start]..self.starts[nodes.end]] {
                counts[j as usize] += 1;
            }
            counts
        });
        for counts in counts {
            for (d, count) in self.degree.iter_mut().zip(counts) {
                *d += count;
            }
        }
        self.near.clear(self.ranks.iter().copied());
    }

    fn begin(&mut self, ties: &Forward) {
        let k = self.ranks.len();
        self.near.set(ties.order.len(), self.ranks.iter().copied());
        self.place.resize(ties.order.len(), 0);
        self.found.clear();
        self.starts.clear();
        self.starts.push(0);
        self.degree.clear();
        self.degree.resize(k, 0);
    }

    /// Appends the ties of `i` to those before it, the higher ranks, whose
    /// places are known.
    #[inline(always)]
    fn find_of(&self, ties: &Forward, i: usize, all: &mut Vec<u32>) {
        let offsets = |r| prefetch(&ties.offsets, r as usize);
        whole_ahead(&self.ranks, i, offsets, |_, r| fetch_first(ties.list(r)));
        let (first, above) = (all.len(), ties.list(self.ranks[i]));
        if i * 16 < above.len() {
            let mut at = 0;
            for (j, q) in self.ranks[..i].iter().enumerate().rev() {
                at = lower_bound(above, at, *q);
                match above.get(at) {
                    None => break,
                    Some(found) if found == q => all.push(j as u32),
                    _ => {}
                }
            }
        } else {
            // With no branch on which are shared, as good as random.
            all.resize(first + above.len(), 0);
            let found = &mut all[first..];
            let mut count = 0;
            for &q in above {
                found[count] = q;
                count += usize::from(self.near.has(q));
            }
            for q in &mut found[..count] {
                *q = self.place[*q as usize];
            }
            all.truncate(first + count);
        }
        all[first..].reverse();
    }

    /// The ties of `i` to those before it.
    fn before(&self, i: usize) -> &[u32] {
        &self.found[self.starts[i]..self.starts[i + 1]]
    }

    /// Finds the components, and numbers the nodes.
    fn split(&mut self) {
        fn top(first: &mut [u32], mut i: u32) -> u32 {
            while first[i as usize] != i {
                first[i as usize] = first[first[i as usize] as usize];
                i = first[i as usize];
            }
            i
        }
        let k = self.ranks.len();
        let mut first = std::mem::take(&mut self.first);
        first.clear();
        first.extend(0..k as u32);
        // How many components are left to join, were it all one.
        let mut apart = self.degree.iter().filter(|d| **d > 0).count() - 1;
        // Mostly the first tie of each node is enough.
        let (one, rest) = (0..1, 1..usize::MAX);
        'joined: for some in [one, rest] {
            for i in 0..k {
                let before = self.before(i);
                for &j in &before[some.start.min(before.len())..some.end.min(before.len())] {
                    let (a, b) = (top(&mut first, i as u32), top(&mut first, j));
                    if a != b {
                        first[a.max(b) as usize] = a.min(b);
                        apart -= 1;
                        if apart == 0 {
                            break 'joined;
                        }
                    }
                }
            }
        }
        self.next.clear();
        self.next.resize(k, 0);
        for i in 0..k as u32 {
            // Nothing comes before a component's first.
            let of = top(&mut first, i);
            first[i as usize] = of;
            self.next[of as usize] += 1;
        }
        self.parts.clear();
        self.number.clear();
        let mut start = 0;
        for (i, &of) in first.iter().enumerate() {
            let of = of as usize;
            if of == i {
                let nodes = self.next[i] as usize;
                self.next[i] = start as u32;
                if nodes > 1 {
                    self.parts.push(start..start + nodes);
                    start += nodes;
                }
            }
            self.number.push(self.next[of]);
            self.next[of] += 1;
        }
        self.first = first;
    }

    /// The lists: a node's own ties, then those found at later nodes, in turn,
    /// so each ascending.
    fn fill(&mut self) {
        self.begin_lists();
        self.targets.clear();
        self.targets.resize(2 * self.found.len(), 0);
        for (i, &x) in self.number.iter().enumerate() {
            let before = &self.found[self.starts[i]..self.starts[i + 1]];
            if before.is_empty() {
                continue;
            }
            let own = self.offsets[x as usize + 1];
            self.offsets[x as usize + 1] += before.len();
            for (t, &j) in (own..).zip(before) {
                let y = self.number[j as usize];
                self.targets[t] = y;
                let end = &mut self.offsets[y as usize + 1];
                self.targets[*end] = x;
                *end += 1;
            }
        }
    }

    /// [`Ego::fill`], a block of nodes to a task: how many ties each block has
    /// for a list says where in it the block's own go.
    fn fill_shared(&mut self) {
        self.begin_lists();
        let nodes = self.offsets.len() - 1;
        let k = self.ranks.len();
        let blocks = Blocks::with_count(k, current_num_threads(), |i| self.starts[i] as u64);
        let mut ends: Vec<Vec<u32>> = blocks.map(|some| {
            let mut counts = vec![0; nodes];
            for &j in &self.found[self.starts[some.start]..self.starts[some.end]] {
                counts[self.number[j as usize] as usize] += 1;
            }
            counts
        });
        // Each count becomes the block's place, from the list's start; a
        // node's own ties are the first.
        let mut lens = vec![0u32; nodes];
        for i in (0..k).filter(|&i| self.degree[i] > 0) {
            lens[self.number[i] as usize] = (self.starts[i + 1] - self.starts[i]) as u32;
        }
        for counts in &mut ends {
            for (count, len) in counts.iter_mut().zip(&mut lens) {
                (*count, *len) = (*len, *len + *count);
            }
        }
        // `offsets[x + 1]` is the start of `x`'s list, then its end.
        let start = |x: u32| self.offsets[x as usize + 1];
        let mut targets = std::mem::take(&mut self.targets);
        // Every place is written.
        targets.resize(2 * self.found.len(), 0);
        let targets: Vec<AtomicU32> = targets.into_iter().map(AtomicU32::new).collect();
        for_each_task(blocks.ranges().zip(ends).collect(), |(some, mut ends)| {
            for i in some {
                let x = self.number[i];
                let before = self.before(i);
                if before.is_empty() {
                    continue;
                }
                for (t, &j) in (start(x)..).zip(before) {
                    let y = self.number[j as usize];
                    targets[t].store(y, Relaxed);
                    let end = &mut ends[y as usize];
                    targets[start(y) + *end as usize].store(x, Relaxed);
                    *end += 1;
                }
            }
        });
        self.targets = targets.into_iter().map(AtomicU32::into_inner).collect();
        for (end, len) in self.offsets[1..].iter_mut().zip(lens) {
            *end += len as usize;
        }
    }

    /// Where each list starts: `offsets[x + 1]` for node `x`, until it is
    /// filled.
    fn begin_lists(&mut self) {
        let nodes = self.parts.last().map_or(0, |p| p.end);
        self.offsets.clear();
        self.offsets.resize(nodes + 1, 0);
        for (&d, &x) in self.degree.iter().zip(&self.number) {
            if d > 0 && x as usize + 2 <= nodes {
                self.offsets[x as usize + 2] = d as usize;
            }
        }
        for x in 0..nodes {
            self.offsets[x + 1] += self.offsets[x];
        }
    }

    fn list(&self, x: usize) -> &[u32] {
        &self.targets[self.offsets[x]..self.offsets[x + 1]]
    }
}

/// What the searches in an ego net work in.
#[derive(Default)]
struct Search {
    turn: Turn,
    /// For a component of few nodes, and of more.
    few: Reach<[u64; 1]>,
    many: Reach<Wide>,
}

/// Adds up how many pairs there are at distance 1, 2 and so on.
#[derive(Default)]
struct Counts(Vec<u64>);

impl Counts {
    fn add(&mut self, found: Vec<u64>) {
        self.0.resize(found.len().max(self.0.len()), 0);
        for (c, f) in self.0.iter_mut().zip(found) {
            *c += f;
        }
    }
}

/// How many ordered pairs of nodes of `ego` are at distance 1, 2 and so on.
/// With a `pool` the searches in a component of many are shared out among the
/// threads, which take what they work in from there.
fn distance_counts(
    ego: &Ego,
    search: &mut Search,
    pool: Option<&Mutex<Vec<Reach<Wide>>>>,
) -> Vec<u64> {
    let mut counts = Counts::default();
    let Search { turn, few, many } = search;
    for part in &ego.parts {
        let (n, ties) = (part.len(), ego.offsets[part.end] - ego.offsets[part.start]);
        if ties == n * (n - 1) {
            counts.add(vec![ties as u64]);
            continue;
        }
        turn.alike_together(ego, part.clone());
        if n <= 64 {
            counts.add(batch_counts(ego, turn, part.clone(), 0, few));
            continue;
        }
        let batches = n.div_ceil(Wide::SOURCES);
        match pool {
            Some(pool) if batches >= SHARED_BATCHES => {
                let turn = &*turn;
                let found = each_from(pool, batches, 1, |batch, rows: &mut Reach<Wide>| {
                    batch_counts(ego, turn, part.clone(), batch, rows)
                });
                found.into_iter().for_each(|f| counts.add(f));
            }
            _ => {
                for batch in 0..batches {
                    counts.add(batch_counts(ego, turn, part.clone(), batch, many));
                }
            }
        }
    }
    counts.0
}

/// The degree from which a node's ego net is taken on its own, its work shared
/// out among the threads.
const SHARED_OUT: usize = if cfg!(test) { 100 } else { 1 << 13 };

/// How many batches are enough to share out.
const SHARED_BATCHES: usize = if cfg!(test) { 2 } else { 4 };

/// Whose turn as a source of the searches it is.
#[derive(Default)]
struct Turn {
    /// The nodes of a component, numbered from 0 in it, in turn.
    order: Vec<u32>,
    /// The place of each in `order`.
    place: Vec<u32>,
    /// What to sort by: the first two neighbours, and the node.
    keys: Vec<(u64, u32)>,
}

/// How many nodes have their turn first, by rank: the hubs, whose rows are then
/// made only when another one asks for them.
const HUBS_FIRST: usize = 512;

impl Turn {
    fn as_numbered(&mut self, n: usize) {
        self.order.clear();
        self.order.extend(0..n as u32);
        self.place.clear();
        self.place.extend(0..n as u32);
    }

    /// After the hubs, nodes that have their highest neighbours in common
    /// come one after another: what reaches one source of a batch then reaches
    /// most of them at once, and those that are hard to reach are few batches.
    fn alike_together(&mut self, ego: &Ego, part: Range<usize>) {
        self.as_numbered(part.len());
        if part.len() <= HUBS_FIRST {
            return;
        }
        self.keys.clear();
        self.keys.extend((HUBS_FIRST..part.len()).map(|x| {
            let near = ego.list(part.start + x);
            let at = |i| u64::from(near.get(i).copied().unwrap_or(u32::MAX));
            (at(0) << 32 | at(1), x as u32)
        }));
        self.keys.sort_unstable();
        for (i, &(_, x)) in (HUBS_FIRST..).zip(&self.keys) {
            self.order[i] = x;
            self.place[x as usize] = i as u32;
        }
    }
}

/// The sources of a batch, a bit each.
trait Row: Copy + Send {
    /// How many there are.
    const SOURCES: usize;
    const NONE: Self;
    fn words(&self) -> &[u64];
    fn words_mut(&mut self) -> &mut [u64];

    /// Whether these are `all`.
    #[inline(always)]
    fn is(&self, all: &Self) -> bool {
        // In line and with no branch: a comparison of slices is a call.
        let both = self.words().iter().zip(all.words());
        both.fold(0, |d, (a, b)| d | (a ^ b)) == 0
    }

    /// How many of `all` are not here.
    #[inline(always)]
    fn missing(&self, all: &Self) -> u32 {
        if self.is(all) {
            return 0;
        }
        let both = self.words().iter().zip(all.words());
        both.map(|(a, b)| (b & !a).count_ones()).sum()
    }
}

/// How many neighbours are read between looks at whether a row is full.
const LOOK: usize = 8;

/// Adds the sources in `rows[y - base]` to `row` for the nodes `y` in `near`,
/// until all of `all` are there.
#[inline(never)] // Inlined into the recursion it was measured to be slower.
fn take<R: Row>(row: &mut R, all: &R, near: &[u32], rows: &[R], base: usize) {
    for some in near.chunks(LOOK) {
        if row.is(all) {
            return;
        }
        for &y in some {
            let theirs = rows[y as usize - base].words();
            for (r, s) in row.words_mut().iter_mut().zip(theirs) {
                *r |= s;
            }
        }
    }
}

/// [`take`] from the rows of the batch's own neighbours, which `any` marks: the
/// others are empty.
#[inline(never)]
fn take_marked<R: Row>(row: &mut R, all: &R, near: &[u32], rows: &[R], any: &[u64], base: usize) {
    for some in near.chunks(LOOK) {
        if row.is(all) {
            return;
        }
        for &y in some {
            let y = y as usize - base;
            if any[y / 64] >> (y % 64) & 1 == 1 {
                for (r, s) in row.words_mut().iter_mut().zip(rows[y].words()) {
                    *r |= s;
                }
            }
        }
    }
}

impl Row for [u64; 1] {
    const SOURCES: usize = 64;
    const NONE: Self = [0];
    #[inline(always)]
    fn words(&self) -> &[u64] {
        self
    }
    #[inline(always)]
    fn words_mut(&mut self) -> &mut [u64] {
        self
    }
}

/// As many sources as a cache line has bits, and one line.
#[derive(Clone, Copy)]
#[repr(align(64))]
struct Wide([u64; 8]);

impl Row for Wide {
    const SOURCES: usize = 512;
    const NONE: Self = Wide([0; 8]);
    #[inline(always)]
    fn words(&self) -> &[u64] {
        &self.0
    }
    #[inline(always)]
    fn words_mut(&mut self) -> &mut [u64] {
        &mut self.0
    }
}

/// How many rows are more than a near cache holds, and how many nodes ahead they
/// are then asked for.
const FAR: usize = 1 << 13;
const AHEAD: usize = 6;

/// How many times fewer than the nodes the neighbours of a batch are where only
/// their rows are looked at.
const FEW: usize = 4;

/// How many levels of a search are kept side by side.
const KEPT: usize = 4;

/// What a batch works in.
struct Reach<R> {
    /// `rows[l][x]` is the sources within `l + 1` steps of node `x`, a bit
    /// each, for `l < made[x]`.
    rows: [Vec<R>; KEPT],
    made: Vec<u8>,
    /// Which of `rows[0]` hold any source, a bit each.
    any: Vec<u64>,
    /// Whether those are few.
    few: bool,
    /// How many sources are farther from node `x` than those of the last level
    /// that was counted.
    left: Vec<u32>,
    all: R,
}

impl<R: Row> Default for Reach<R> {
    fn default() -> Self {
        Reach {
            rows: Default::default(),
            made: Vec::new(),
            any: Vec::new(),
            few: false,
            left: Vec::new(),
            all: R::NONE,
        }
    }
}

/// How many ordered pairs of nodes of the component `part` are at distance 1, 2
/// and so on, of those with an end in its `batch`-th [`Row::SOURCES`] nodes and
/// none in the batches before.
///
/// The searches from the nodes of the batch, the sources, run at once, a bit of
/// each node's row for each (Then et al., "The More the Merrier", 2014): a
/// node's row at a level is all of its neighbours' at the level before. Two
/// things keep the hubs' long lists from being read time and again. A row is
/// done with when it is full, which it is after the first few neighbours, the
/// hubs, for most. And as a pair needs to be found from one end only, the rows
/// of the nodes before the batch, which are the hubs, are made only when
/// another one asks for them.
fn batch_counts<R: Row>(
    ego: &Ego,
    turn: &Turn,
    part: Range<usize>,
    batch: usize,
    reach: &mut Reach<R>,
) -> Vec<u64> {
    let (n, base) = (part.len(), part.start);
    let from = batch * R::SOURCES;
    let to = (from + R::SOURCES).min(n);
    let sources = &turn.order[from..to];
    reach.made.clear();
    reach.made.resize(n, 1);
    if reach.rows[0].len() < n {
        reach.rows[0].resize(n, R::NONE);
        reach.any.resize(n.div_ceil(64), 0);
        reach.left.resize(n, 0);
    }
    let ends: usize = sources
        .iter()
        .map(|&x| ego.list(base + x as usize).len())
        .sum();
    reach.few = ends * FEW < n;
    reach.all = R::NONE;
    for (i, &x) in sources.iter().enumerate() {
        let (word, bit) = (i / 64, 1u64 << (i % 64));
        reach.all.words_mut()[word] |= bit;
        reach.rows[0][x as usize].words_mut()[word] |= bit;
        let near = ego.list(base + x as usize);
        for &y in near {
            reach.rows[0][y as usize - base].words_mut()[word] |= bit;
        }
        if reach.few {
            for y in near.iter().map(|&y| y as usize - base).chain([x as usize]) {
                reach.any[y / 64] |= 1 << (y % 64);
            }
        }
    }
    // A pair in the batch is found from both ends, another is counted for both.
    let pairs = |found: [u64; 2]| found[0] + 2 * found[1];
    let mut left = pairs([
        ((to - from) * (to - from - 1)) as u64,
        ((to - from) * (n - to)) as u64,
    ]);
    // The pairs of distance 1 are counted beside those of 2.
    let (mut counts, mut near) = (vec![0], [0, 0]);
    // A component has no pair without a path.
    for level in 1..KEPT {
        reach.rows[level].resize(n.max(reach.rows[level].len()), R::NONE);
        let mut found = [0, 0];
        for (x, &place) in turn.place.iter().enumerate() {
            let place = place as usize;
            if place < from {
                continue;
            }
            let after = usize::from(place >= to);
            if level == 1 {
                // Not the node itself.
                let others = (to - from - 1 + after) as u32;
                reach.left[x] = match reach.few && reach.any[x / 64] >> (x % 64) & 1 == 0 {
                    true => others,
                    false => reach.rows[0][x].missing(&reach.all),
                };
                near[after] += u64::from(others - reach.left[x]);
            }
            if reach.left[x] > 0 {
                if level > 1 && n > FAR && x + AHEAD < n {
                    for &y in ego.list(base + x + AHEAD).iter().take(2 * LOOK) {
                        prefetch(&reach.rows[level - 1], y as usize - base);
                    }
                }
                reach.make(ego, base, level, x);
                let missing = reach.rows[level][x].missing(&reach.all);
                found[after] += u64::from(reach.left[x] - missing);
                reach.left[x] = missing;
            }
        }
        if level == 1 {
            counts[0] = pairs(near);
            left -= counts[0];
            if left == 0 {
                break;
            }
        }
        counts.push(pairs(found));
        left -= pairs(found);
        if left == 0 {
            break;
        }
    }
    if left == 0 {
        reach.empty(n);
        return counts;
    }
    // A long way round: all rows, two levels at a time.
    for x in 0..n {
        reach.make(ego, base, KEPT - 1, x);
    }
    let [.., next, now] = &mut reach.rows;
    while left > 0 {
        let mut found = [0, 0];
        for (x, &place) in turn.place.iter().enumerate() {
            let place = place as usize;
            let mut row = now[x];
            take(&mut row, &reach.all, ego.list(base + x), now, base);
            if place >= from {
                let missing = row.missing(&reach.all);
                found[usize::from(place >= to)] += u64::from(reach.left[x] - missing);
                reach.left[x] = missing;
            }
            next[x] = row;
        }
        counts.push(pairs(found));
        left -= pairs(found);
        std::mem::swap(now, next);
    }
    reach.empty(n);
    counts
}

impl<R: Row> Reach<R> {
    /// Empties the first rows of `n` nodes.
    fn empty(&mut self, n: usize) {
        if !self.few {
            self.rows[0][..n].fill(R::NONE);
            return;
        }
        for (i, word) in self.any[..n.div_ceil(64)].iter_mut().enumerate() {
            while *word != 0 {
                self.rows[0][i * 64 + word.trailing_zeros() as usize] = R::NONE;
                *word &= *word - 1;
            }
        }
    }

    /// Makes the rows of node `x` of the component from `base` up to `level`,
    /// and those they need.
    fn make(&mut self, ego: &Ego, base: usize, level: usize, x: usize) {
        let near = ego.list(base + x);
        while usize::from(self.made[x]) <= level {
            let level = usize::from(self.made[x]);
            let mut row = self.rows[level - 1][x];
            if level == 1 {
                if self.few {
                    take_marked(&mut row, &self.all, near, &self.rows[0], &self.any, base);
                } else {
                    take(&mut row, &self.all, near, &self.rows[0], base);
                }
            } else {
                for some in near.chunks(LOOK) {
                    if row.is(&self.all) {
                        break;
                    }
                    for &y in some {
                        if usize::from(self.made[y as usize - base]) < level {
                            self.make(ego, base, level - 1, y as usize - base);
                        }
                    }
                    take(&mut row, &self.all, some, &self.rows[level - 1], base);
                }
            }
            self.rows[level][x] = row;
            self.made[x] += 1;
        }
    }
}

/// The local bridges of a graph, as parallel vectors in edge order, each
/// named by the first of the rows joining its ends, as [`super::edge_support`]
/// names an edge.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalBridges {
    pub src: Vec<u32>,
    pub dst: Vec<u32>,
    pub edge: Vec<u32>,
    /// The edges on a shortest path between the two ends without this one, at
    /// least 3; `None` where there is no other path: a bridge.
    pub span: Vec<Option<u32>>,
}

/// The local bridges of `topo` over the edges `mask` keeps (see
/// [`local_bridges_from`]).
pub fn local_bridges(topo: &Topology, mask: Option<&EdgeMask>) -> LocalBridges {
    local_bridges_from(topo, mask, None)
}

/// The edges of the simple undirected view whose ends have no common
/// neighbour, with their spans. `search` is the lowpoint search over the same
/// `topo` and `mask`, where it has been run; without it the bridges are found
/// for less ([`TwoEdge`]).
///
/// Each edge is taken at its end of higher degree. That end's neighbours are
/// marked, and the other end's are read until one is: at once for most edges
/// of a graph with triangles. Which of the edges left are bridges, and have no
/// other path to look for, is known before. Each other edge is on a cycle,
/// mostly a short one, and the work of finding it is shared by all the edges
/// taken at one node:
///
/// - the ways round of 3 and 4 edges are found from the nodes two steps from
///   it, marked once ([`Ball`]);
/// - the longer ones by one search of the rings around it ([`Rings`]), or, if
///   that has been seen to read more, one at a time: from the ball again, or
///   where that is not enough by a breadth-first search from both ends at once
///   that stops where they meet, halfway round the shortest cycle
///   ([`Detour`]). On one long cycle every edge reads all of it.
///
/// Where the ball would read far more than that saves, as beside a hub, each
/// edge is searched for on its own from the start.
///
/// Which of these runs depends on what the searches before it cost
/// ([`Costs`]), so on the threads. What they find does not: each gives the
/// length of a shortest way round, or leaves the edge to the next.
pub fn local_bridges_from(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    search: Option<&Lowpoint>,
) -> LocalBridges {
    #[derive(Default)]
    struct Scratch {
        near: Marks,
        rings: Rings,
        ball: Ball,
        detour: Detour,
        costs: Costs,
        /// The current node's other ends whose way round is to be found.
        around: Vec<u32>,
    }
    let view = undirected_view(topo, mask);
    let adj = view.get();
    let n = topo.n_nodes();
    let groups = search.is_none().then(|| TwoEdge::of(adj));
    let is_only_way = |a: u32, b: u32| match (search, &groups) {
        (Some(search), _) => search.is_only_way(a, b),
        (None, groups) => groups.as_ref().is_some_and(|g| g.is_only_way(a, b)),
    };
    // Whether `a` and `b` have no common neighbour, those of `a` in `near`.
    let alone = |near: &Marks, b: u32| !adj.neighbors(b).iter().any(|&w| near.has(w));

    // The edges of a node with a large share of all are shared out: one task
    // for it could outlast all the others.
    let share = adj.targets.len() / (256 * current_num_threads());
    let is_hub = |a: u32| adj.degree(a) >= share.max(LEAST_HUB);
    let hubs = (0..n as u32).filter(|&a| is_hub(a));
    let of_hubs: Vec<Vec<(u32, u32)>> = hubs
        .map(|a| {
            let mine = adj.neighbors(a);
            let mut near = Marks::default();
            near.set(n, mine.iter().copied());
            let reads = mine.iter().map(|&x| adj.degree(x)).sum();
            let blocks = mine.len().div_ceil(HUB_BLOCK);
            let rows = each_of(blocks, 1, |i, detour: &mut Detour| {
                let some = &mine[i * HUB_BLOCK..mine.len().min((i + 1) * HUB_BLOCK)];
                let below = some.iter().filter(|b| lower(adj, **b, a));
                let rows = below.filter(|b| alone(&near, **b)).map(|&b| {
                    let span = match is_only_way(a, b) {
                        true => None,
                        false => detour.length(adj, &near, reads, a, b),
                    };
                    (b, span.unwrap_or(0))
                });
                rows.collect::<Vec<_>>()
            });
            rows.concat()
        })
        .collect();

    // Per node, its local bridges to nodes below it: the other end, ascending,
    // and the span, 0 for a bridge.
    let degree = |a: usize| adj.degree(a as u32);
    let mut found: Vec<Vec<(u32, u32)>> = each_with(n, degree, |a, scratch: &mut Scratch| {
        let Scratch {
            near,
            rings,
            ball,
            detour,
            costs,
            around,
        } = scratch;
        let a = a as u32;
        if is_hub(a) {
            return Vec::new();
        }
        let mine = adj.neighbors(a);
        near.set(n, mine.iter().copied());
        let below = mine.iter().copied().filter(|&b| lower(adj, b, a));
        let rows: Vec<(u32, u32)> = below.filter(|&b| alone(near, b)).map(|b| (b, 0)).collect();
        around.clear();
        let other_way = |b: &u32| !is_only_way(a, *b);
        around.extend(rows.iter().map(|r| r.0).filter(other_way));
        let rows = spans(adj, a, rows, near, rings, ball, detour, costs, around);
        near.clear(mine.iter().copied());
        rows
    });
    for (a, rows) in (0..n as u32).filter(|&a| is_hub(a)).zip(of_hubs) {
        found[a as usize] = rows;
    }
    first_rows(topo, mask, adj, &found)
}

/// The least degree of a node whose edges [`local_bridges_from`] shares out, and
/// how many of them are one task.
const LEAST_HUB: usize = if cfg!(test) { 64 } else { 1 << 14 };
const HUB_BLOCK: usize = if cfg!(test) { 16 } else { 256 };

/// `rows`, the edges from `a` to its neighbours below it that it has no common
/// neighbour with, with the spans of those to `around`, which have one. The
/// neighbours of `a` are in `near`; `around` is used up.
#[allow(clippy::too_many_arguments)] // The parts of one scratch.
fn spans(
    adj: &UndirectedCsr,
    a: u32,
    mut rows: Vec<(u32, u32)>,
    near: &Marks,
    rings: &mut Rings,
    ball: &mut Ball,
    detour: &mut Detour,
    costs: &mut Costs,
    around: &mut Vec<u32>,
) -> Vec<(u32, u32)> {
    if around.is_empty() {
        return rows;
    }
    let mut set = |b: u32, span: Option<u32>| {
        let at = rows.binary_search_by_key(&b, |r| r.0);
        rows[at.expect("one of them")].1 = span.unwrap_or(0);
    };
    // Where few ways round are short, the search for the long ones finds
    // those too.
    if costs.rarely_short() && rings.serves(adj, a, around.len()) {
        rings.search(adj, a, around, |b, span| set(b, Some(span)));
        if around.is_empty() {
            return rows;
        }
    }
    let all: usize = adj.neighbors(a).iter().map(|&x| adj.degree(x)).sum();
    let Some(reads) = ball.mark(adj, a, around) else {
        for &b in around.iter() {
            set(b, detour.length(adj, near, all, a, b));
        }
        return rows;
    };
    let edges = around.len();
    around.retain(|&b| match ball.short(adj, a, b, reads) {
        Short::Is(span) => {
            set(b, Some(span));
            false
        }
        Short::Longer => true,
        Short::Costly => {
            set(b, detour.length(adj, near, all, a, b));
            false
        }
    });
    costs.longer.add(around.len() as f32 / edges as f32);
    if !around.is_empty() {
        let asked = around.len();
        let together = costs.together(asked) && rings.serves(adj, a, asked);
        let before = rings.reads + ball.reads + detour.reads;
        if together {
            rings.search(adj, a, around, |b, span| set(b, Some(span)));
        }
        for &b in around.iter() {
            let long = ball.long(adj, a, b, reads);
            set(b, long.or_else(|| detour.length(adj, near, all, a, b)));
        }
        let spent = rings.reads + ball.reads + detour.reads - before;
        costs.learn(together, asked, spent);
    }
    ball.clear(adj, a);
    rows
}

/// Whether the edge between `b` and `a` is taken at `a`: the end of higher
/// degree, of equal ones the higher node.
fn lower(adj: &UndirectedCsr, b: u32, a: u32) -> bool {
    (adj.degree(b), b) < (adj.degree(a), a)
}

/// The local bridges `found` in `adj`, the view of `topo` over `mask`, each
/// under the first of its rows.
fn first_rows(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    adj: &UndirectedCsr,
    found: &[Vec<(u32, u32)>],
) -> LocalBridges {
    let mut start = Vec::with_capacity(found.len() + 1);
    start.push(0usize);
    for near in found {
        start.push(start.last().unwrap() + near.len());
    }
    let all = start[found.len()];
    // Per local bridge, its first row, doubled, plus one if that row runs from
    // the lower end.
    let first: Vec<AtomicU64> = (0..all).map(|_| AtomicU64::new(u64::MAX)).collect();
    let out = topo.out();
    // Built once here, not on first read inside the parallel pass.
    out.edge_ids.get();
    Blocks::of_offsets(&out.offsets).for_each(|nodes| {
        for u in nodes.map(|u| u as u32) {
            out.for_each_neighbor_row(u, |v, e| {
                if u == v || !mask.is_none_or(|m| m.keep(e)) {
                    return;
                }
                let up = lower(adj, u, v);
                let (a, b) = if up { (v, u) } else { (u, v) };
                if let Ok(i) = found[a as usize].binary_search_by_key(&b, |r| r.0) {
                    let row = u64::from(e) << 1 | u64::from(up);
                    first[start[a as usize] + i].fetch_min(row, Relaxed);
                }
            });
        }
    });
    // In edge order: a bit per row that is a first one, and before each word
    // of them how many there are, give each its place.
    let first: Vec<u64> = first.into_iter().map(AtomicU64::into_inner).collect();
    let mut is_first = vec![0u64; topo.n_edges().div_ceil(64)];
    for row in first.iter().map(|f| f >> 1) {
        is_first[row as usize / 64] |= 1 << (row % 64);
    }
    let mut count = 0;
    let before: Vec<u32> = is_first
        .iter()
        .map(|word| {
            count += word.count_ones();
            count - word.count_ones()
        })
        .collect();
    let mut rows = LocalBridges {
        src: vec![0; all],
        dst: vec![0; all],
        edge: vec![0; all],
        span: vec![None; all],
    };
    let edges = (0..).zip(found).flat_map(|(a, near)| {
        let row = move |&(b, span): &(u32, u32)| (a, b, span);
        near.iter().map(row)
    });
    for ((a, b, span), first) in edges.zip(first) {
        let (row, up) = (first >> 1, first & 1 == 1);
        let word = row as usize / 64;
        let earlier = is_first[word] & ((1 << (row % 64)) - 1);
        let at = (before[word] + earlier.count_ones()) as usize;
        (rows.src[at], rows.dst[at]) = if up { (b, a) } else { (a, b) };
        rows.edge[at] = row as u32;
        rows.span[at] = (span != 0).then_some(span);
    }
    rows
}

/// How many entries ahead a list is asked for: twelve cache lines.
const LATER: usize = 192;

/// Brings what is read some time after the `i`-th entry of a list into cache,
/// for a scan so fast that the machine's own guess is short of it.
#[inline]
fn fetch_later(list: &[u32], i: usize) {
    if i + LATER < list.len() {
        prefetch(list, i + LATER);
    }
}

/// [`ahead`] for lists that are read to the end: `offsets(v)`, then
/// `list(place of v, v)`, for nodes of `nodes` some places after the `i`-th, by
/// which each asks for what is to be read of `v`.
#[inline(always)]
fn whole_ahead(nodes: &[u32], i: usize, offsets: impl Fn(u32), list: impl Fn(usize, u32)) {
    const OFFSETS: usize = 12;
    const LISTS: usize = 6;
    if i == 0 {
        nodes.iter().take(OFFSETS).for_each(|&v| offsets(v));
        let first = nodes.iter().enumerate().take(LISTS);
        first.for_each(|(i, &v)| list(i, v));
    }
    if let Some(&v) = nodes.get(i + OFFSETS) {
        offsets(v);
    }
    if let Some(&v) = nodes.get(i + LISTS) {
        list(i + LISTS, v);
    }
}

/// Brings the first entries of a list into cache, up to where
/// [`fetch_later`] takes over.
#[inline]
fn fetch_first(list: &[u32]) {
    for at in (0..list.len().min(LATER)).step_by(16) {
        prefetch(list, at);
    }
}

/// A set of nodes, a bit each. Empty between nodes.
#[derive(Default)]
struct Marks(Vec<u64>);

impl Marks {
    /// Marks `list`, of a graph of `n` nodes.
    fn set(&mut self, n: usize, list: impl IntoIterator<Item = u32>) {
        self.0.resize(n.div_ceil(64), 0);
        for v in list {
            self.add(v);
        }
    }

    fn add(&mut self, v: u32) {
        self.0[v as usize / 64] |= 1 << (v % 64);
    }

    fn has(&self, v: u32) -> bool {
        self.0[v as usize / 64] >> (v % 64) & 1 == 1
    }

    /// The places in `list` of the nodes marked, ascending, written to `places`.
    ///
    /// Which those are is as good as random, so there is no branch on it.
    fn gather<'a>(&self, list: &[u32], places: &'a mut Vec<u32>) -> &'a [u32] {
        places.resize(list.len().max(places.len()), 0);
        let mut count = 0;
        for (some, first) in list.chunks(16).zip((0u32..).step_by(16)) {
            fetch_later(list, first as usize);
            for (k, &v) in (first..).zip(some) {
                places[count] = k;
                count += usize::from(self.has(v));
            }
        }
        &places[..count]
    }

    fn clear(&mut self, list: impl IntoIterator<Item = u32>) {
        for v in list {
            self.0[v as usize / 64] = 0;
        }
    }
}

/// The nodes around one node `a`, ring by ring, to find the shortest ways round
/// all of its edges in one search.
///
/// Each node reached is labelled with the neighbour of `a` its shortest paths
/// from `a` start with, or as [`SEVERAL`]. A shortest cycle through the edge to
/// a neighbour `b` leaves `a` by `b` and comes back by another, so somewhere on
/// it the label `b` meets one that is not: at a node `k + 1` steps away that is
/// reached with both, which makes a way round of `2 k + 1` edges, or across an
/// edge between two nodes `k` steps away, which makes one of `2 k`. And where
/// they meet there is a way round: a shortest path from `a` that starts with
/// another neighbour does not use the edge to `b`.
#[derive(Default)]
struct Rings {
    /// Per node, its label: 0 where it is not reached, one more than the place
    /// of the neighbour in `a`'s list, or [`SEVERAL`]. All 0 between nodes.
    label: Vec<u8>,
    /// The nodes no farther than the ring being read.
    within: Marks,
    /// The nodes reached, nearest first, and in a ring those found from the
    /// nodes of one run of the ring before side by side.
    reached: Vec<u32>,
    count: usize,
    /// Where in `reached` the ring being read ends.
    end: usize,
    /// The runs of the ring being read, and of the next: each the nodes found
    /// from those of one label, or in part [`SEVERAL`].
    runs: Vec<Run>,
    next: Vec<Run>,
    /// Per label, the shortest way round found so far, or [`UNKNOWN`].
    span: Vec<u32>,
    /// Per label, whether its way round is asked for.
    asked: Vec<bool>,
    /// How many of those have no way round yet.
    unknown: usize,
    /// How many neighbours may still be read.
    left: usize,
    /// How many were, in all searches.
    reads: u64,
    /// In the last ring, the nodes come to, each at a bit that others share.
    filter: Vec<u64>,
    /// The nodes come to whose bit was set, with the label they were come to
    /// from.
    hits: Vec<(u32, u8)>,
}

/// How many runs go into the filter between looks at what they met: enough
/// for those looks, a cache miss each, to overlap.
const RUNS: usize = 4;

/// The bits of [`Rings::filter`]: few enough to stay in a near cache, and
/// enough that few nodes share one (of 2^18 to 2^20, the last was fastest).
const FILTER_BITS: usize = 1 << 20;

/// The nodes `from..to` of [`Rings::reached`]; those before `from` are read.
struct Run {
    label: u8,
    from: usize,
    to: usize,
}

/// The label of a node reached by shortest paths through several neighbours.
const SEVERAL: u8 = u8::MAX;

const UNKNOWN: u32 = u32::MAX;

/// How many neighbours [`Rings`] may read per edge it serves before the edges
/// left are searched one at a time.
const RINGS_PER_EDGE: usize = 1 << 13;

/// How many neighbours those of a node may have per edge asked for, for
/// [`Rings`] to be tried: beside a hub the search runs into it at once, and
/// the ways round are short.
const RINGS_NEAR: usize = 256;

/// The search took too long.
struct TooFar;

impl Rings {
    /// Whether to search around `a` for the ways round `asked` of its edges.
    fn serves(&self, adj: &UndirectedCsr, a: u32, asked: usize) -> bool {
        let mine = adj.neighbors(a);
        let reads: usize = mine.iter().map(|&x| adj.degree(x)).sum();
        mine.len() < usize::from(SEVERAL) && reads <= RINGS_NEAR * asked
    }

    /// `set(b, span)` for those of `a`'s neighbours `around` whose way round it
    /// finds, in order. The others stay in `around`.
    fn search(
        &mut self,
        adj: &UndirectedCsr,
        a: u32,
        around: &mut Vec<u32>,
        mut set: impl FnMut(u32, u32),
    ) {
        let (n, mine) = (adj.offsets.len() - 1, adj.neighbors(a));
        debug_assert!(mine.len() < usize::from(SEVERAL));
        self.label.resize(n, 0);
        self.within.set(n, []);
        self.span.clear();
        self.span.resize(mine.len() + 1, UNKNOWN);
        self.asked.clear();
        self.asked.resize(mine.len() + 1, false);
        self.runs.clear();
        self.next.clear();
        self.reached.resize(self.reached.len().max(mine.len()), 0);
        self.reached[..mine.len()].copy_from_slice(mine);
        self.count = mine.len();
        let mut others = around.iter().peekable();
        for (i, &x) in mine.iter().enumerate() {
            let label = i as u8 + 1;
            self.label[x as usize] = label;
            self.asked[i + 1] = others.next_if(|b| **b == x).is_some();
            self.runs.push(Run {
                label,
                from: i,
                to: i + 1,
            });
        }
        // An end of every edge read in the first ring, and no way round.
        self.label[a as usize] = SEVERAL;
        self.within.add(a);
        self.unknown = around.len();
        let most = RINGS_PER_EDGE * around.len();
        self.left = most;

        let mut steps = 1;
        let mut ring = 0;
        // A bridge has no way round: the rings run out.
        while self.unknown > 0 && ring < self.count {
            let end = self.count;
            self.end = end;
            // A ring that is likely the last to be read whole: were the edges
            // drawn at random, the nodes past it found from one neighbour
            // would have a few edges to those found from the others.
            let reads = ((end - ring) * (adj.targets.len() / n + 1)) as u64;
            if steps > 1 && reads.saturating_mul(reads) > 4 * n as u64 {
                // What it did not find stays unknown.
                let _ = self.last_ring(adj, steps);
                break;
            }
            for &x in &self.reached[ring..end] {
                self.within.add(x);
            }
            if self.read_ring(adj, a, steps).is_err() {
                break;
            }
            ring = end;
            steps += 1;
        }

        for &x in &self.reached[..self.count] {
            self.label[x as usize] = 0;
            self.within.0[x as usize / 64] = 0;
        }
        self.label[a as usize] = 0;
        self.within.0[a as usize / 64] = 0;
        self.reads += (most - self.left) as u64;
        let mut at = 0;
        around.retain(|&b| {
            while mine[at] != b {
                at += 1;
            }
            let span = self.span[at + 1];
            if span != UNKNOWN {
                set(b, span);
            }
            span == UNKNOWN
        });
    }

    /// Reads the neighbours of the ring `steps` from `a`: to the end, unless
    /// no way round is unknown before.
    fn read_ring(&mut self, adj: &UndirectedCsr, a: u32, steps: u32) -> Result<(), TooFar> {
        let mut runs = std::mem::take(&mut self.runs);
        // An edge inside the ring makes the shorter way round, so first all
        // from the neighbours without one.
        for i in 0..runs.len() {
            let label = usize::from(runs[i].label);
            // Those found in this ring are over `2 steps`.
            if self.asked[label] && self.span[label] > 2 * steps {
                if let Err(e) = self.read_run(adj, a, steps, &mut runs[i], true) {
                    self.forget(runs[i..].iter().map(|r| r.label), 2 * steps + 1);
                    return Err(e);
                }
            }
        }
        for run in &mut runs {
            if self.unknown == 0 {
                break;
            }
            self.read_run(adj, a, steps, run, false)?;
        }
        runs.clear();
        self.runs = std::mem::replace(&mut self.next, runs);
        Ok(())
    }

    /// Reads the neighbours of the nodes of `run`, `steps` from `a`, until all
    /// is known that is asked for: for `own`, the way round for the run's own
    /// label, or else any.
    fn read_run(
        &mut self,
        adj: &UndirectedCsr,
        a: u32,
        steps: u32,
        run: &mut Run,
        own: bool,
    ) -> Result<(), TooFar> {
        let first = self.count;
        let mut result = Ok(());
        while run.from < run.to {
            let done = match own {
                true => self.span[usize::from(run.label)] <= 2 * steps,
                false => self.unknown == 0,
            };
            if done {
                break;
            }
            far_ahead(adj, &self.reached[..self.end], run.from);
            let x = self.reached[run.from];
            let theirs = adj.neighbors(x);
            match self.left.checked_sub(theirs.len()) {
                None => {
                    result = Err(TooFar);
                    break;
                }
                Some(left) => self.left = left,
            }
            let label = self.label[x as usize];
            if self.reached.len() < self.count + theirs.len() {
                self.reached.resize(2 * (self.count + theirs.len()), 0);
            }
            let found = &mut self.reached[self.count..self.count + theirs.len()];
            let labels = &mut self.label[..];
            let (mut count, mut met) = (0, 0);
            for &w in theirs {
                // Most are new and few make a way round: no branch on either.
                let old = labels[w as usize];
                found[count] = w;
                count += usize::from(old == 0);
                labels[w as usize] = if old == 0 { label } else { old };
                met += usize::from((old != 0) & (old != label));
            }
            self.count += count;
            if met > 0 {
                for &w in theirs {
                    let old = self.label[w as usize];
                    if old != label && w != a {
                        let inside = self.within.has(w);
                        if !inside {
                            self.label[w as usize] = SEVERAL;
                        }
                        self.meet([old, label], 2 * steps + u32::from(!inside));
                    }
                }
            }
            run.from += 1;
        }
        if self.count > first {
            self.next.push(Run {
                label: run.label,
                from: first,
                to: self.count,
            });
        }
        result
    }

    /// [`Rings::read_ring`] for a ring after which few ways round are left to
    /// find, and a look into the next one for those.
    ///
    /// The nodes past the ring get no label, which would cost most of the
    /// time, only a bit in a filter. Where that is set already, the node's own
    /// neighbours tell which labels meet there.
    fn last_ring(&mut self, adj: &UndirectedCsr, steps: u32) -> Result<(), TooFar> {
        let runs = std::mem::take(&mut self.runs);
        self.filter.clear();
        self.filter.resize(FILTER_BITS / 64, 0);
        for &x in runs.iter().flat_map(|r| &self.reached[r.from..r.to]) {
            let bit = x as usize % FILTER_BITS;
            self.filter[bit / 64] |= 1 << (bit % 64);
        }
        // As in `read_ring`, first from the neighbours without a way round of
        // `2 steps`, which an edge inside the ring makes.
        let (mut first, mut rest) = (Vec::new(), Vec::new());
        for run in &runs {
            match self.asked[usize::from(run.label)] {
                true => first.push(run),
                false => rest.push(run),
            }
        }
        for i in (0..first.len()).step_by(RUNS) {
            let some = &first[i..first.len().min(i + RUNS)];
            if let Err(e) = self.filter_runs(adj, some, steps) {
                self.forget(first[i..].iter().map(|r| r.label), 2 * steps + 1);
                return Err(e);
            }
        }
        for some in rest.chunks(RUNS) {
            if self.unknown == 0 {
                return Ok(());
            }
            self.filter_runs(adj, some, steps)?;
        }
        for run in first {
            if self.span[usize::from(run.label)] == UNKNOWN {
                self.look_past(adj, run, steps)?;
            }
        }
        Ok(())
    }

    /// Forgets the ways round of `length` of `labels`: there may be a shorter
    /// one.
    fn forget(&mut self, labels: impl Iterator<Item = u8>, length: u32) {
        for label in labels {
            let span = &mut self.span[usize::from(label)];
            if *span == length {
                *span = UNKNOWN;
            }
        }
    }

    /// Reads the neighbours of the nodes of `runs`, `steps` from `a`, into the
    /// filter, then sees what is met there.
    fn filter_runs(
        &mut self,
        adj: &UndirectedCsr,
        runs: &[&Run],
        steps: u32,
    ) -> Result<(), TooFar> {
        let mut count = 0;
        for i in runs.iter().flat_map(|r| r.from..r.to) {
            far_ahead(adj, &self.reached[..self.end], i);
            let x = self.reached[i];
            let theirs = adj.neighbors(x);
            self.left = self.left.checked_sub(theirs.len()).ok_or(TooFar)?;
            let label = self.label[x as usize];
            if self.hits.len() < count + theirs.len() {
                self.hits.resize(2 * (count + theirs.len()), (0, 0));
            }
            let hits = &mut self.hits[count..count + theirs.len()];
            let filter = &mut self.filter[..FILTER_BITS / 64];
            let mut found = 0;
            for &w in theirs {
                let bit = w as usize % FILTER_BITS;
                let word = &mut filter[bit / 64];
                hits[found] = (w, label);
                found += (*word >> (bit % 64) & 1) as usize;
                *word |= 1 << (bit % 64);
            }
            count += found;
        }
        for i in 0..count {
            if let Some(&(w, _)) = self.hits[..count].get(i + 32) {
                prefetch(&self.label, w as usize);
                prefetch(&adj.offsets, w as usize);
            }
            if let Some(&(w, _)) = self.hits[..count].get(i + 16) {
                if self.label[w as usize] == 0 {
                    ahead_of(adj, w);
                }
            }
            let (w, label) = self.hits[i];
            match self.label[w as usize] {
                // Past the ring, or never come to.
                0 => self.look_back(adj, w, label, 2 * steps + 1)?,
                // In it, or the node that the run's is reached from.
                old if old != label => self.meet([old, label], 2 * steps),
                _ => {}
            }
        }
        Ok(())
    }

    /// Finds the labels that meet `label` at `w`, a node with none, which makes
    /// a way round of `length`.
    fn look_back(
        &mut self,
        adj: &UndirectedCsr,
        w: u32,
        label: u8,
        length: u32,
    ) -> Result<(), TooFar> {
        let near = adj.neighbors(w);
        self.left = self.left.checked_sub(near.len()).ok_or(TooFar)?;
        for &z in near {
            let other = self.label[z as usize];
            if other != 0 && other != label {
                self.meet([other, label], length);
            }
        }
        Ok(())
    }

    /// Looks for an edge from a node past the ring that is found from `run` to
    /// one that is found from another label, all of the ring being in the
    /// filter: a way round of `2 steps + 2`.
    fn look_past(&mut self, adj: &UndirectedCsr, run: &Run, steps: u32) -> Result<(), TooFar> {
        for i in run.from..run.to {
            for &z in adj.neighbors(self.reached[i]) {
                if self.label[z as usize] != 0 {
                    continue;
                }
                let theirs = adj.neighbors(z);
                self.left = self.left.checked_sub(theirs.len()).ok_or(TooFar)?;
                for &w in theirs {
                    let bit = w as usize % FILTER_BITS;
                    if self.filter[bit / 64] >> (bit % 64) & 1 == 1 && self.label[w as usize] == 0 {
                        self.look_back(adj, w, run.label, 2 * steps + 2)?;
                        if self.span[usize::from(run.label)] != UNKNOWN {
                            return Ok(());
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Two `labels` meet, which makes a way round of `length` for both.
    fn meet(&mut self, labels: [u8; 2], length: u32) {
        for label in labels.into_iter().filter(|l| *l != SEVERAL) {
            let label = usize::from(label);
            if self.span[label] == UNKNOWN {
                self.unknown -= usize::from(self.asked[label]);
            }
            self.span[label] = self.span[label].min(length);
        }
    }
}

/// The nodes two steps from one node `a`, to find the short ways round its
/// edges: marked once, and read by the searches from the other ends.
#[derive(Default)]
struct Ball {
    /// Two bits per node `w`: how many of `a`'s neighbours are `w`'s too, as
    /// 0 for none, 1 for one, 3 for more. All 0 between nodes. Small enough
    /// to stay in a near cache where a word per node is not.
    ways: Vec<u64>,
    /// The nodes two steps from the other end of an edge.
    reached: Vec<u32>,
    seen: Marks,
    /// How often the last level has been come to, how often it was read, and
    /// how often it had a way.
    asked: u32,
    read: u32,
    hits: u32,
    /// How many neighbours the last levels read, in all.
    reads: u64,
}

/// The nodes a word of [`Ball::ways`] holds.
const WAYS: usize = 32;

impl Ball {
    /// Marks the ball of `a`, whose edges to `others` are asked for, and
    /// returns how many neighbours that read; `None`, nothing marked, where
    /// it would read far more than the searches it saves.
    fn mark(&mut self, adj: &UndirectedCsr, a: u32, others: &[u32]) -> Option<usize> {
        let reads: usize = adj.neighbors(a).iter().map(|&x| adj.degree(x)).sum();
        let mut saved = 0;
        for &b in others {
            if saved >= reads {
                break;
            }
            saved += BALL_PER_EDGE + 32 * adj.degree(b);
        }
        if saved < reads {
            return None;
        }
        self.ways.resize((adj.offsets.len() - 1).div_ceil(WAYS), 0);
        for (i, &x) in adj.neighbors(a).iter().enumerate() {
            ahead(adj, adj.neighbors(a), i);
            for &w in adj.neighbors(x) {
                let (word, at) = (&mut self.ways[w as usize / WAYS], 2 * (w as usize % WAYS));
                *word |= ((*word >> at << 1 | 1) & 3) << at;
            }
        }
        // `a` is no way to itself.
        self.ways[a as usize / WAYS] &= !(3 << (2 * (a as usize % WAYS)));
        Some(reads)
    }

    fn clear(&mut self, adj: &UndirectedCsr, a: u32) {
        for &x in adj.neighbors(a) {
            for &w in adj.neighbors(x) {
                self.ways[w as usize / WAYS] = 0;
            }
        }
    }

    /// How many ways of two steps there are from `a` to `w`, up to 3.
    fn ways(&self, w: u32) -> u64 {
        self.ways[w as usize / WAYS] >> (2 * (w as usize % WAYS)) & 3
    }

    /// Whether `z` has a neighbour in common with `a` other than `b`, whose
    /// neighbours are `near`.
    fn hit(&self, near: &[u32], z: u32) -> bool {
        match self.ways(z) {
            0 => false,
            // Is the one way `b`?
            1 => near.binary_search(&z).is_err(),
            _ => true,
        }
    }

    /// The fewest edges on a path from the marked `a` to its neighbour `b`
    /// that does not use the edge between them, the two having no common
    /// neighbour, where it is 3 or 4.
    ///
    /// From `b`, its neighbours `y`, theirs `z`, and theirs `w`
    /// ([`Ball::long`]), in turn: the first level with a node that has a
    /// neighbour of `a` other than `b` ends a shortest path. None of these is
    /// `a` or uses the edge: a `y` next to `a` would be a common neighbour.
    fn short(&self, adj: &UndirectedCsr, a: u32, b: u32, reads: usize) -> Short {
        let near = adj.neighbors(b);
        let Some(mut left) = (MOST_READS + 4 * reads).checked_sub(near.len()) else {
            return Short::Costly;
        };
        // `b` is one way to each.
        if near.iter().any(|&y| self.ways(y) == 3) {
            return Short::Is(3);
        }
        for (i, &y) in near.iter().enumerate() {
            ahead(adj, near, i);
            if y != a {
                let theirs = adj.neighbors(y);
                if theirs.iter().any(|&z| self.hit(near, z)) {
                    return Short::Is(4);
                }
                match left.checked_sub(theirs.len()) {
                    None => return Short::Costly,
                    Some(rest) => left = rest,
                }
            }
        }
        Short::Longer
    }

    /// Whether the path of [`Ball::short`], being longer than 4, is 5: `None`
    /// when it is over that or takes long to find.
    fn long(&mut self, adj: &UndirectedCsr, a: u32, b: u32, reads: usize) -> Option<u32> {
        // This level is the dear one. Where it is mostly in vain, as between
        // two communities far apart, few are read, to see if it still is: the
        // search from both ends finds the same.
        self.asked += 1;
        if self.read >= 64 && self.hits < self.read / 2 && !self.asked.is_multiple_of(16) {
            return None;
        }
        self.read += 1;
        // Many of them are neighbours of several `y`: each is read once.
        let near = adj.neighbors(b);
        let mut reached = std::mem::take(&mut self.reached);
        self.seen.set(adj.offsets.len() - 1, []);
        for &y in near.iter().filter(|y| **y != a) {
            for &z in adj.neighbors(y) {
                if !self.seen.has(z) {
                    self.seen.add(z);
                    reached.push(z);
                }
            }
        }
        let most = MOST_READS + 4 * reads;
        let (mut result, mut count) = (None, 0);
        for (i, &z) in reached.iter().enumerate() {
            ahead(adj, &reached, i);
            let last = adj.neighbors(z);
            count += last.len();
            if last.iter().any(|&w| self.hit(near, w)) {
                self.hits += 1;
                result = Some(5);
                break;
            }
            if count > most {
                break;
            }
        }
        self.reads += count as u64;
        self.seen.clear(reached.drain(..));
        self.reached = reached;
        result
    }
}

/// What [`Ball::short`] says of the shortest way round an edge.
enum Short {
    Is(u32),
    /// It is over 4.
    Longer,
    /// It takes long to find.
    Costly,
}

/// How many neighbours it takes to find the longer ways round a node's edges
/// one at a time ([`Ball::long`], [`Detour`]) and together ([`Rings`]), as
/// seen so far, to choose by. Either finds the same.
#[derive(Default)]
struct Costs {
    /// Per edge.
    alone: Mean,
    /// Per node.
    together: Mean,
    /// The share of a node's edges whose way round is over 4.
    longer: Mean,
    nodes: u32,
    asked: u32,
}

/// A mean of the latest numbers, older ones counting for less.
#[derive(Default)]
struct Mean {
    of: f32,
    count: u32,
}

impl Mean {
    fn add(&mut self, x: f32) {
        self.count = (self.count + 1).min(64);
        self.of += (x - self.of) / self.count as f32;
    }
}

impl Costs {
    /// Whether to search for all ways round of a node's edges together, short
    /// ones too. Now and then not, to see if it is still so.
    fn rarely_short(&mut self) -> bool {
        self.nodes += 1;
        self.longer.count >= 64
            && self.longer.of > 0.75
            && self.together.of < self.alone.of * 2.0
            && !self.nodes.is_multiple_of(64)
    }

    /// Whether to search for the ways round `edges` of a node's edges together.
    fn together(&mut self, edges: usize) -> bool {
        self.asked += 1;
        let better = self.together.of < self.alone.of * edges as f32;
        // The other is tried a few times at first, then now and then, to see if
        // it is still the worse.
        match (self.together.count < 8, self.alone.count < 8) {
            (true, _) => true,
            (_, true) => false,
            _ => better != self.asked.is_multiple_of(256),
        }
    }

    fn learn(&mut self, together: bool, edges: usize, reads: u64) {
        match together {
            true => self.together.add(reads as f32),
            false => self.alone.add(reads as f32 / edges as f32),
        }
    }
}

/// How many neighbours a [`Ball`] may read per edge it serves, whatever the
/// degrees.
const BALL_PER_EDGE: usize = 1024;

/// How many neighbours [`Ball::short`] or [`Ball::long`] reads before it gives up, besides what
/// goes with the ball's own size.
const MOST_READS: usize = 1 << 14;

/// Brings the neighbours of a node of `list` a few places after `i` into
/// cache.
#[inline]
fn ahead(adj: &UndirectedCsr, list: &[u32], i: usize) {
    if let Some(&v) = list.get(i + 8) {
        prefetch(&adj.offsets, v as usize);
    }
    if let Some(&v) = list.get(i + 3) {
        let at = adj.offsets[v as usize] as usize;
        for at in [at, at + 16] {
            if at < adj.targets.len() {
                prefetch(&adj.targets, at);
            }
        }
    }
}

/// [`ahead`], but farther, for short lists that are read fast.
#[inline]
fn far_ahead(adj: &UndirectedCsr, list: &[u32], i: usize) {
    if let Some(&v) = list.get(i + 20) {
        prefetch(&adj.offsets, v as usize);
    }
    if let Some(&v) = list.get(i + 10) {
        ahead_of(adj, v);
    }
}

/// Brings the first neighbours of `v` into cache.
#[inline]
fn ahead_of(adj: &UndirectedCsr, v: u32) {
    let at = adj.offsets[v as usize] as usize;
    for at in [at, at + 16, at + 32] {
        if at < adj.targets.len() {
            prefetch(&adj.targets, at);
        }
    }
}

/// Searches for the shortest way round one edge after another.
#[derive(Default)]
struct Detour {
    /// Per node, the end it was reached from, 1 or 2, or 0.
    from: Vec<u8>,
    /// The nodes reached from each end, nearest first.
    reached: [Vec<u32>; 2],
    /// How many neighbours were read, in all searches.
    reads: u64,
}

impl Detour {
    /// The fewest edges on a path from `a` to `b` that does not use the edge
    /// between them, the two having no common neighbour. The neighbours of `a`
    /// are in `near`, and have `reads` neighbours in all.
    fn length(
        &mut self,
        adj: &UndirectedCsr,
        near: &Marks,
        reads: usize,
        a: u32,
        b: u32,
    ) -> Option<u32> {
        if self.is_three(adj, near, a, b) {
            return Some(3);
        }
        if self.is_four(adj, a, b) {
            return Some(4);
        }
        self.from.resize(adj.offsets.len() - 1, 0);
        for (side, v) in [a, b].into_iter().enumerate() {
            self.from[v as usize] = side as u8 + 1;
            self.reached[side].push(v);
        }
        let found = self.search(adj, near, reads, a, b);
        for side in &mut self.reached {
            for v in side.drain(..) {
                self.from[v as usize] = 0;
            }
        }
        found
    }

    /// Whether the neighbours of highest degree of `a` and of `b`, other than
    /// each other, have a neighbour in common, which makes a way of 4 edges
    /// where there is none of 3. Only looked for where it is likely, and not
    /// for long: false does not say that there is none.
    fn is_four(&mut self, adj: &UndirectedCsr, a: u32, b: u32) -> bool {
        let top = |of: u32, not: u32| {
            let near = adj.neighbors(of).iter().copied().filter(|x| *x != not);
            near.max_by_key(|&x| adj.degree(x))
        };
        let (Some(x), Some(y)) = (top(a, b), top(b, a)) else {
            return false;
        };
        let (x, y) = (adj.neighbors(x), adj.neighbors(y));
        let n = adj.offsets.len() - 1;
        if x.len() * y.len() < 4 * n {
            return false;
        }
        let (mut i, mut j) = (0, 0);
        for _ in 0..MOST_MERGED {
            let (Some(p), Some(q)) = (x.get(i), y.get(j)) else {
                break;
            };
            if p == q {
                self.reads += (i + j) as u64;
                return true;
            }
            i += usize::from(p < q);
            j += usize::from(q < p);
        }
        self.reads += (i + j) as u64;
        false
    }

    /// Whether a neighbour of `b` has one of `a`'s as its own.
    ///
    /// Each list is read until one is, or where it is far longer than `a`'s,
    /// searched for those.
    fn is_three(&mut self, adj: &UndirectedCsr, near: &Marks, a: u32, b: u32) -> bool {
        let mine = adj.neighbors(a);
        adj.neighbors(b).iter().filter(|y| **y != a).any(|&y| {
            let theirs = adj.neighbors(y);
            if theirs.len() > SEARCH_RATIO * mine.len() {
                self.reads += mine.len() as u64;
                let mut others = mine.iter().filter(|x| **x != b);
                return others.any(|x| theirs.binary_search(x).is_ok());
            }
            let at = theirs.iter().position(|&z| z != b && near.has(z));
            self.reads += at.unwrap_or(theirs.len()) as u64;
            at.is_some()
        })
    }

    fn search(
        &mut self,
        adj: &UndirectedCsr,
        near: &Marks,
        reads: usize,
        a: u32,
        b: u32,
    ) -> Option<u32> {
        // Of each side: where the farthest nodes reached begin, and how many
        // neighbours they have. That of `a` starts from its neighbours, which
        // are looked up in `near` until they are to be read.
        let mut start = [0, 0];
        let mut cost = [reads, adj.degree(b)];
        let mut looked_up = true;
        // Each level adds an edge. All nodes nearer to an end than its
        // farthest ones are read, so the first edge that joins the two sides
        // is halfway round a shortest path.
        for length in 2.. {
            let side = usize::from(cost[1] < cost[0]);
            if side == 0 && looked_up {
                looked_up = false;
                start[0] = 1;
                for x in adj.neighbors(a).iter().copied().filter(|x| *x != b) {
                    self.from[x as usize] = 1;
                    self.reached[0].push(x);
                }
            }
            let (from, reached) = (&mut self.from, &mut self.reached[side]);
            let level = start[side]..reached.len();
            if level.is_empty() {
                return None;
            }
            self.reads += cost[side] as u64;
            (start[side], cost[side]) = (level.end, 0);
            for i in level {
                ahead(adj, reached, i);
                let v = reached[i];
                for &w in adj.neighbors(v) {
                    match from[w as usize] {
                        // Only `b`'s side comes to one: the neighbours of `a`
                        // are on its own as soon as that is read.
                        0 if looked_up && near.has(w) => return Some(length),
                        0 => {
                            from[w as usize] = side as u8 + 1;
                            reached.push(w);
                            cost[side] += adj.degree(w);
                        }
                        f if usize::from(f) == side + 1 => {}
                        // The edge itself.
                        _ if v == b && w == a => {}
                        _ => return Some(length),
                    }
                }
            }
        }
        unreachable!("the levels run out before the lengths do")
    }
}

/// How many steps [`Detour::is_four`] looks for a common neighbour.
const MOST_MERGED: usize = 1 << 12;

/// How many times longer than `a`'s list one is that is searched for its
/// entries, instead of read.
const SEARCH_RATIO: usize = 16;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::algo::edge_support;
    use crate::algo::triangle::common;
    use std::collections::BTreeMap;

    /// A list this many times longer than the marked one is searched for its
    /// entries, instead of read.
    const MARK_RATIO: usize = 16;

    /// Finds the ties between the neighbours of one node after another.
    #[derive(Default)]
    struct Ties {
        near: Marks,
        /// Of the nodes in `near`, their places among the current node's neighbours.
        place: Vec<u32>,
        shared: Vec<u32>,
    }

    impl Ties {
        /// `hit(i, j, slot)` for every ordered pair of neighbours of `u` that are
        /// joined: the `i`-th and the `j`-th, `slot` holding the second in the
        /// list of the first. By `i`, then by `j`.
        fn each(&mut self, adj: &UndirectedCsr, u: u32, mut hit: impl FnMut(usize, usize, usize)) {
            let mine = adj.neighbors(u);
            if mine.len() < 2 {
                return;
            }
            let n = adj.offsets.len() - 1;
            self.near.set(n, mine.iter().copied());
            self.place.resize(n, 0);
            for (j, &v) in mine.iter().enumerate() {
                self.place[v as usize] = j as u32;
            }
            for (i, &v) in mine.iter().enumerate() {
                ahead(adj, mine, i);
                let (start, theirs) = (adj.offsets[v as usize] as usize, adj.neighbors(v));
                if theirs.len() < MARK_RATIO * mine.len() {
                    for &k in self.near.gather(theirs, &mut self.shared) {
                        let j = self.place[theirs[k as usize] as usize];
                        hit(i, j as usize, start + k as usize);
                    }
                } else {
                    common(mine, theirs, |j, k| {
                        hit(i, j, start + k);
                        true
                    });
                }
            }
            self.near.clear(mine.iter().copied());
        }
    }

    /// [`effective_size`] as the sum it is defined to be, one row after the other.
    fn effective_size_in_order((adj, m): (UndirectedCsr, Vec<f64>)) -> EffectiveSize {
        let strongest = per_node(&adj, &m, |m| m.iter().copied().fold(0.0, f64::max));
        let degree = |u: usize| adj.degree(u as u32);
        let size = each_with(adj.offsets.len() - 1, degree, |u, ties: &mut Ties| {
            let mine = &m[adj.offsets[u] as usize..adj.offsets[u + 1] as usize];
            if mine.is_empty() {
                return None;
            }
            let near = adj.neighbors(u as u32);
            let mut redundant = 0.0;
            ties.each(&adj, u as u32, |v, q, slot| {
                redundant += mine[q] * (m[slot] / strongest[near[v] as usize]);
            });
            Some(mine.len() as f64 - redundant / mine.iter().sum::<f64>())
        });
        let efficiency = size
            .iter()
            .enumerate()
            .map(|(u, s)| s.map(|s| s / adj.degree(u as u32) as f64))
            .collect();
        EffectiveSize { size, efficiency }
    }

    /// The mutual weights by the definition: `m[u][v]`.
    fn mutual(t: &Topology, w: Option<&[f64]>, mask: Option<&EdgeMask>) -> Vec<BTreeMap<u32, f64>> {
        let mut one_way: BTreeMap<(u32, u32), f64> = BTreeMap::new();
        for u in 0..t.n_nodes() as u32 {
            t.out().for_each_neighbor_row(u, |v, e| {
                if u != v && mask.is_none_or(|m| m.keep(e)) {
                    let a = one_way.entry((u, v)).or_default();
                    *a = w.map_or(1.0, |w| *a + w[e as usize]);
                }
            });
        }
        let mut m = vec![BTreeMap::new(); t.n_nodes()];
        for ((u, v), a) in one_way {
            if a > 0.0 {
                *m[u as usize].entry(v).or_insert(0.0) += a;
                *m[v as usize].entry(u).or_insert(0.0) += a;
            }
        }
        m
    }

    fn assert_close(got: &[Option<f64>], want: &[Option<f64>]) {
        assert_eq!(got.len(), want.len());
        for (u, (g, w)) in got.iter().zip(want).enumerate() {
            match (g, w) {
                (Some(g), Some(w)) => assert!((g - w).abs() < 1e-9, "{u}: {g} is not {w}"),
                _ => assert_eq!(g, w, "{u}"),
            }
        }
    }

    /// Weights in 0.0, 0.5, ..., 3.0.
    fn some_weights(t: &Topology) -> Vec<f64> {
        (0..t.n_edges())
            .map(|e| (e * 7919 % 7) as f64 * 0.5)
            .collect()
    }

    #[test]
    fn burts_measures_are_their_definitions() {
        for (t, mask) in crate::topology::tests::undirected_cases() {
            let w = some_weights(&t);
            for (w, mask) in [
                (None, None),
                (None, Some(&mask)),
                (Some(&w[..]), Some(&mask)),
            ] {
                // The largest is slow by the definition: once is enough.
                if t.n_nodes() >= 1000 && w.is_none() {
                    continue;
                }
                let m = mutual(&t, w, mask);
                let total: Vec<f64> = m.iter().map(|m| m.values().sum()).collect();
                let most: Vec<f64> = m
                    .iter()
                    .map(|m| m.values().copied().fold(0.0, f64::max))
                    .collect();
                let at = |u: u32, v: u32| m[u as usize].get(&v).copied().unwrap_or(0.0);
                let (mut c, mut e) = (Vec::new(), Vec::new());
                for u in 0..t.n_nodes() as u32 {
                    let near = &m[u as usize];
                    if near.is_empty() {
                        c.push(None);
                        e.push(None);
                        continue;
                    }
                    let p = |q: u32| at(u, q) / total[u as usize];
                    let (mut cu, mut eu) = (0.0, 0.0);
                    for &v in near.keys() {
                        let through = |q: &u32| p(*q) * at(*q, v) / total[*q as usize];
                        cu += (p(v) + near.keys().map(through).sum::<f64>()).powi(2);
                        let shared = |q: &u32| p(*q) * at(v, *q) / most[v as usize];
                        eu += 1.0 - near.keys().map(shared).sum::<f64>();
                    }
                    c.push(Some(cu));
                    e.push(Some(eu));
                }
                assert_close(&constraint(&t, w, mask), &c);
                let got = effective_size(&t, w, mask);
                assert_close(&got.size, &e);
                let share: Vec<_> = (e.iter().zip(&m))
                    .map(|(e, m)| e.map(|e| e / m.len() as f64))
                    .collect();
                assert_close(&got.efficiency, &share);
            }
        }
    }

    /// Without weights the triangles are added up in another order, but to the
    /// same bits as the ties read as weights of 1 and 2.
    #[test]
    fn unweighted_effective_size_is_the_sum_in_order() {
        for (t, mask) in crate::topology::tests::undirected_cases() {
            for mask in [None, Some(&mask)] {
                let got = effective_size(&t, None, mask);
                let want = effective_size_in_order(mutual_weights(&t, None, mask));
                assert_eq!(got, want, "{} nodes", t.n_nodes());
            }
        }
    }

    /// With weights the terms are found in another order, but added in that of
    /// the definition: to the same bits, whether rows wait or not.
    #[test]
    fn weighted_effective_size_is_the_sum_in_order() {
        let mut cases = crate::topology::tests::undirected_cases();
        // Forty hubs, joined to each other and to many of the other nodes.
        let (hubs, n) = (40, 3000);
        let (mut src, mut dst) = (Vec::new(), Vec::new());
        for v in 0..n {
            for hub in (0..hubs).filter(|h| v % (h + 2) == 0 || v / hubs == *h) {
                src.push(v);
                dst.push(n - 1 - hub * 7);
            }
            src.push(v);
            dst.push(v * 31 % n);
        }
        let mask = EdgeMask::from_bools(&vec![true; src.len()]);
        cases.push((Topology::build(n as usize, src, dst), mask));
        let mut waited = 0;
        for (t, mask) in cases {
            // Thirds, so that every sum is rounded.
            let w: Vec<f64> = some_weights(&t).iter().map(|w| w / 3.0).collect();
            for mask in [None, Some(&mask)] {
                let (adj, m) = mutual_weights(&t, Some(&w), mask);
                let strongest = per_node(&adj, &m, |m| m.iter().copied().fold(0.0, f64::max));
                let above = Above::of(&adj, &m);
                let mut rows = Rows::default();
                for u in 0..t.n_nodes() as u32 {
                    if adj.degree(u) > 1 {
                        rows.redundant(&adj, &m, &strongest, &above, u);
                        waited += rows.row.iter().filter(|r| **r > 0).count();
                        assert!(rows.near.0.iter().all(|w| *w == 0));
                    }
                }
                let got = effective_size(&t, Some(&w), mask);
                let want = effective_size_in_order((adj, m));
                let bits = |s: &EffectiveSize| -> Vec<Option<u64>> {
                    let all = s.size.iter().chain(&s.efficiency);
                    all.map(|x| x.map(f64::to_bits)).collect()
                };
                assert_eq!(bits(&got), bits(&want), "{} nodes", t.n_nodes());
            }
        }
        assert!(waited > 1000, "{waited} rows waited");
    }

    /// Distances from `s` in the graph `near`, over the nodes `keep` allows
    /// and not over the edge `cut`.
    fn distances(
        near: &[BTreeMap<u32, f64>],
        s: u32,
        keep: impl Fn(u32) -> bool,
        cut: Option<(u32, u32)>,
    ) -> BTreeMap<u32, u32> {
        let mut dist = BTreeMap::from([(s, 0)]);
        let mut queue = std::collections::VecDeque::from([s]);
        while let Some(v) = queue.pop_front() {
            for &w in near[v as usize].keys() {
                let is_cut = cut == Some((v, w)) || cut == Some((w, v));
                if keep(w) && !is_cut && !dist.contains_key(&w) {
                    dist.insert(w, dist[&v] + 1);
                    queue.push_back(w);
                }
            }
        }
        dist
    }

    fn assert_local_structure(t: &Topology, mask: Option<&EdgeMask>) {
        let near = mutual(t, None, mask);
        let want: Vec<Option<f64>> = near
            .iter()
            .map(|mine| {
                let k = mine.len() as f64;
                let sum: f64 = mine
                    .keys()
                    .flat_map(|&s| distances(&near, s, |v| mine.contains_key(&v), None))
                    .filter(|&(_, d)| d > 0)
                    .map(|(_, d)| 1.0 / f64::from(d))
                    .sum();
                Some(if k < 2.0 { 0.0 } else { sum / (k * (k - 1.0)) })
            })
            .collect();
        let got: Vec<_> = local_efficiency(t, mask).into_iter().map(Some).collect();
        assert_close(&got, &want);

        let mut want = LocalBridges::default();
        let edges = edge_support(t, mask);
        for (i, &e) in edges.edge.iter().enumerate() {
            let (a, b) = (edges.src[i], edges.dst[i]);
            let mine = &near[a as usize];
            if near[b as usize].keys().any(|v| mine.contains_key(v)) {
                continue;
            }
            want.src.push(a);
            want.dst.push(b);
            want.edge.push(e);
            let round = distances(&near, a, |_| true, Some((a, b)));
            want.span.push(round.get(&b).copied());
        }
        assert_eq!(local_bridges(t, mask), want);
        let search = crate::algo::lowpoint(t, mask);
        assert_eq!(local_bridges_from(t, mask, Some(&search)), want);
    }

    #[test]
    fn local_structure_is_its_definition() {
        for (t, mask) in crate::topology::tests::undirected_cases() {
            // The largest is slow by the definition.
            if t.n_nodes() < 1000 {
                assert_local_structure(&t, None);
                assert_local_structure(&t, Some(&mask));
            }
        }
    }

    /// A hub whose neighbours make a long path with chords, more of them than
    /// the searches of several batches, beside a cycle, a path and a pair of
    /// repeated rows.
    #[test]
    fn a_large_ego_net_and_long_ways_round() {
        let n = 2500u32;
        let (mut src, mut dst) = (Vec::new(), Vec::new());
        for v in 1..n {
            src.push(0);
            dst.push(v);
            if v % 50 != 0 {
                src.push(v + 1);
                dst.push(v);
            }
            if v % 97 == 0 {
                src.push(v);
                dst.push(v / 2);
            }
        }
        // A cycle of 31 nodes, a path out of it, and a repeated edge at its
        // end, which is still the only way. (The first graph has a bridge too: the
        // path's last node is not the hub's.)
        for i in 0..31 {
            src.push(n + 1 + i);
            dst.push(n + 1 + (i + 1) % 31);
        }
        src.extend([n + 1, n + 32, n + 32]);
        dst.extend([n + 32, n + 33, n + 33]);
        let t = Topology::build(n as usize + 34, src, dst);
        assert_local_structure(&t, None);
        let spans = local_bridges(&t, None).span;
        assert_eq!(spans.iter().filter(|s| **s == Some(30)).count(), 31);
        assert_eq!(spans.iter().filter(|s| s.is_none()).count(), 3);
    }

    /// [`Detour`]'s answer by a search from `a` alone, over all lengths.
    fn one_way_round(adj: &UndirectedCsr, a: u32, b: u32) -> Option<u32> {
        let mut far = vec![u32::MAX; adj.offsets.len() - 1];
        far[a as usize] = 0;
        let mut queue = std::collections::VecDeque::from([a]);
        while let Some(v) = queue.pop_front() {
            if v == b {
                return Some(far[b as usize]);
            }
            for &w in adj.neighbors(v) {
                if (v, w) != (a, b) && far[w as usize] == u32::MAX {
                    far[w as usize] = far[v as usize] + 1;
                    queue.push_back(w);
                }
            }
        }
        None
    }

    /// The search for all of a node's edges at once finds what the search for
    /// one does, whatever [`Costs`] would choose, and leaves few to that.
    #[test]
    fn ways_round_found_together_are_those_found_alone() {
        let mut graphs: Vec<Topology> = crate::topology::tests::undirected_cases()
            .into_iter()
            .map(|(t, _)| t)
            .collect();
        // Random ones: with ways round of 4 to 6 edges, and with long ones.
        let mut state = 1u64;
        for (n, m) in [(4000, 20_000), (4000, 6000), (60, 90)] {
            let mut end = |_| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1);
                (state >> 33) as u32 % n
            };
            let src: Vec<u32> = (0..m).map(&mut end).collect();
            let dst = (0..m).map(end).collect();
            graphs.push(Topology::build(n as usize, src, dst));
        }
        let mut most = 0;
        for t in graphs {
            let view = undirected_view(&t, None);
            let adj = view.get();
            let (mut rings, mut detour) = (Rings::default(), Detour::default());
            let (mut asked, mut left) = (0, 0);
            for a in 0..t.n_nodes() as u32 {
                let mine = adj.neighbors(a);
                if mine.len() >= usize::from(SEVERAL) {
                    continue;
                }
                let apart = |b: &u32| !adj.neighbors(*b).iter().any(|w| mine.contains(w));
                // Every other one, so some are not asked for.
                let apart = mine
                    .iter()
                    .copied()
                    .filter(apart)
                    .step_by(1 + a as usize % 2);
                let want: Vec<(u32, u32)> = apart
                    .filter_map(|b| Some((b, one_way_round(adj, a, b)?)))
                    .collect();
                let mut near = Marks::default();
                near.set(t.n_nodes(), mine.iter().copied());
                let reads = mine.iter().map(|&x| adj.degree(x)).sum();
                for &(b, span) in &want {
                    let got = detour.length(adj, &near, reads, a, b);
                    assert_eq!(got, Some(span), "{a} - {b}");
                    assert!(detour.from.iter().all(|f| *f == 0));
                }
                let mut around: Vec<u32> = want.iter().map(|r| r.0).collect();
                let mut got = Vec::new();
                rings.search(adj, a, &mut around, |b, span| got.push((b, span)));
                asked += want.len();
                left += around.len();
                assert_eq!(got.len() + around.len(), want.len());
                for row in got {
                    assert!(want.contains(&row), "{a}: {row:?} is not in {want:?}");
                    most = most.max(row.1);
                }
                assert!(rings.label.iter().all(|l| *l == 0));
                assert!(rings.within.0.iter().all(|w| *w == 0));
            }
            assert!(left <= asked / 2, "{left} of {asked} left");
        }
        assert!(most > 8, "no long way round");

        // A bridge has none, and the search ends.
        let t = Topology::build(3, vec![0, 1], vec![1, 2]);
        let mut around = vec![0, 2];
        let view = undirected_view(&t, None);
        Rings::default().search(view.get(), 1, &mut around, |_, _| unreachable!());
        assert_eq!(around, [0, 2]);
    }

    /// An ego net put together by all threads is the one that one makes.
    #[test]
    fn a_shared_ego_net_is_the_same() {
        let mut large = 0;
        for (t, _) in crate::topology::tests::undirected_cases() {
            let view = undirected_view(&t, None);
            let (adj, (ties, rank1)) = (view.get(), Forward::ranked(view.get()));
            let (mut one, mut all) = (Ego::default(), Ego::default());
            for u in 0..t.n_nodes() as u32 {
                let near = adj.neighbors(u);
                let any = one.gather(&ties, &rank1, near, false);
                assert_eq!(all.gather(&ties, &rank1, near, true), any);
                if any {
                    assert_eq!(one.offsets, all.offsets);
                    assert_eq!(one.targets, all.targets);
                    assert_eq!(one.parts, all.parts);
                    large += usize::from(near.len() >= SHARED_OUT);
                }
            }
        }
        assert!(large > 0, "no large ego net");
    }

    #[test]
    fn no_edges() {
        for t in [
            Topology::build(0, vec![], vec![]),
            Topology::build(3, vec![1, 1], vec![1, 1]),
        ] {
            let n = t.n_nodes();
            assert_eq!(constraint(&t, None, None), vec![None; n]);
            assert_eq!(effective_size(&t, None, None).size, vec![None; n]);
            assert_eq!(local_efficiency(&t, None), vec![0.0; n]);
            assert_eq!(local_bridges(&t, None), LocalBridges::default());
        }
    }

    #[cfg(feature = "rayon")]
    #[test]
    fn the_same_on_any_thread_count() {
        for (t, mask) in crate::topology::tests::undirected_cases() {
            let w = some_weights(&t);
            let run = |threads| {
                rayon::ThreadPoolBuilder::new()
                    .num_threads(threads)
                    .build()
                    .unwrap()
                    .install(|| {
                        (
                            constraint(&t, Some(&w), None),
                            effective_size(&t, Some(&w), Some(&mask)),
                            local_efficiency(&t, None),
                            local_bridges(&t, Some(&mask)),
                        )
                    })
            };
            assert_eq!(run(1), run(4));
        }
    }
}
