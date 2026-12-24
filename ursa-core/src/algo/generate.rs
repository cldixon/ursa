//! Random graphs (URSA-194): edges from a model and a seed, with no graph to
//! read.
//!
//! An [`EdgeModel`] is what to draw. [`EdgeModel::generate`] does whatever
//! must be done in order and in memory, and returns [`EdgeBlocks`], whose
//! blocks can be written out in any order and on any thread: every random
//! draw is made from the seed and a position (a block's number, an edge's),
//! never from a stream that threads share, so one seed gives the same edges in
//! the same order on any number of threads.
//!
//! - **G(n, p)** and the **stochastic block model** skip geometrically from
//!   one edge to the next over the numbered pairs of nodes (Batagelj and
//!   Brandes, "Efficient generation of large random networks", 2005), so the
//!   work is linear in the edges, not in the pairs. The pairs are cut into
//!   ranges, each with a stream of its own; nothing is kept in memory.
//! - **G(n, m)** draws pairs until `m` differ, or, for more than half of all
//!   pairs, the ones to leave out.
//! - **Barabási-Albert** and **Watts-Strogatz** depend on the edges drawn
//!   before, so they are drawn on one thread, into one `u32` per edge.
//! - **R-MAT** (Chakrabarti, Zhan and Faloutsos, 2004) draws each edge alone.

use std::ops::Range;

use super::rng::{splitmix64_at, SplitMix64};
use crate::parallel::*;

/// About how many edges a block holds.
const BLOCK: u64 = 1 << 16;

/// A random graph model. Nodes are `0..n`.
#[derive(Debug, Clone, PartialEq)]
pub enum EdgeModel {
    /// G(n, p): each pair of nodes is an edge with probability `p`.
    ErdosRenyi { n: u32, p: f64, directed: bool },
    /// G(n, m): `m` of the pairs of nodes, every such set as likely. `m` is
    /// at most [`pairs`].
    ErdosRenyiEdges { n: u32, m: u64, directed: bool },
    /// A star of `m + 1` nodes, then nodes that each attach to `m` others, in
    /// proportion to their degree. `1 <= m < n`.
    BarabasiAlbert { n: u32, m: u32 },
    /// A ring where each node is joined to its `k` nearest (`k - 1` if `k` is
    /// odd), each edge moved with probability `p`. `k <= n`; `k == n` is the
    /// complete graph.
    WattsStrogatz { n: u32, k: u32, p: f64 },
    /// See [`Rmat`].
    Rmat { model: Rmat, edges: u64 },
    /// Blocks of nodes of the given sizes, numbered one after another: a pair
    /// is an edge with probability `p_in` inside a block and `p_out` across.
    /// The sizes add up to a `u32`.
    StochasticBlock {
        sizes: Vec<u32>,
        p_in: f64,
        p_out: f64,
    },
}

/// How many edges a graph of `n` nodes without self-loops or parallel edges
/// can have.
pub fn pairs(n: u32, directed: bool) -> u64 {
    let n = u64::from(n);
    let ordered = n * n.saturating_sub(1);
    if directed {
        ordered
    } else {
        ordered / 2
    }
}

/// The memory a model needs could not be had: this many bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutOfMemory(pub u64);

/// The R-MAT (Kronecker) model of Graph500 over `2^scale` nodes: an edge picks
/// one quadrant of the adjacency matrix with probability `a` (both ends in the
/// lower half), `b` (the target in the upper), `c` (the source in the upper)
/// or the rest (both), then a quadrant of that, `scale` times. Self-loops and
/// repeated edges come out as drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rmat {
    /// At most 32.
    pub scale: u32,
    pub a: f64,
    pub b: f64,
    pub c: f64,
}

impl Rmat {
    /// Graph500's probabilities, 0.57, 0.19, 0.19 (and 0.05).
    pub fn graph500(scale: u32) -> Self {
        Rmat {
            scale,
            a: 0.57,
            b: 0.19,
            c: 0.19,
        }
    }

    /// Edge number `i` of the stream `seed`: `scale` consecutive draws of the
    /// one splitmix64 sequence that starts at the seed.
    pub fn edge(&self, seed: u64, i: u64) -> (u32, u32) {
        let (a, ab, abc) = (self.a, self.a + self.b, self.a + self.b + self.c);
        let mut rng = splitmix64_at(seed, i.wrapping_mul(u64::from(self.scale)));
        let (mut s, mut d) = (0u32, 0u32);
        for _ in 0..self.scale {
            let r = rng.unit();
            s = s << 1 | u32::from(r >= ab);
            d = d << 1 | u32::from((r >= a && r < ab) || r >= abc);
        }
        (s, d)
    }
}

/// A set of pairs of nodes, numbered from 0.
#[derive(Debug, Clone)]
enum Pairs {
    /// The ordered pairs of `n` nodes.
    Ordered { n: u64 },
    /// The unordered pairs inside each block of nodes. `start` is each block's
    /// first node, then `n`; `before` the pairs of the blocks before each,
    /// then all.
    Inside { start: Vec<u64>, before: Vec<u64> },
    /// The unordered pairs of nodes in different blocks: each node of a block
    /// with every node of the blocks before it.
    Across { start: Vec<u64>, before: Vec<u64> },
}

impl Pairs {
    fn blocks(sizes: &[u32], inside: bool) -> Pairs {
        let (mut start, mut before) = (vec![0u64], vec![0u64]);
        let (mut node, mut count) = (0u64, 0u64);
        // An empty block has no pairs, and `block_of` never lands on it.
        for &size in sizes {
            count += match inside {
                true => pairs(size, false),
                false => u64::from(size) * node,
            };
            node += u64::from(size);
            start.push(node);
            before.push(count);
        }
        match inside {
            true => Pairs::Inside { start, before },
            false => Pairs::Across { start, before },
        }
    }

    fn of(n: u32, directed: bool) -> Pairs {
        match directed {
            true => Pairs::Ordered { n: u64::from(n) },
            false => Pairs::blocks(&[n], true),
        }
    }

    fn len(&self) -> u64 {
        match self {
            Pairs::Ordered { n } => n * n.saturating_sub(1),
            Pairs::Inside { before, .. } | Pairs::Across { before, .. } => {
                *before.last().expect("starts with 0")
            }
        }
    }

    /// Pair number `i`; of an unordered one, the lower node first.
    #[inline]
    fn get(&self, i: u64) -> (u32, u32) {
        match self {
            Pairs::Ordered { n } => {
                let (s, d) = (i / (n - 1), i % (n - 1));
                (s as u32, (d + u64::from(d >= s)) as u32)
            }
            Pairs::Inside { start, before } => {
                let b = block_of(before, i);
                let (low, high) = triangle(i - before[b]);
                ((start[b] + low) as u32, (start[b] + high) as u32)
            }
            Pairs::Across { start, before } => {
                let b = block_of(before, i);
                let i = i - before[b];
                ((i % start[b]) as u32, (start[b] + i / start[b]) as u32)
            }
        }
    }
}

/// The block whose pairs hold number `i`.
fn block_of(before: &[u64], i: u64) -> usize {
    match before.len() {
        2 => 0,
        _ => before.partition_point(|&b| b <= i) - 1,
    }
}

/// Pair `i` of the pairs `low < high`, in order of `high` then `low`:
/// `high * (high - 1) / 2 + low`.
#[inline]
fn triangle(i: u64) -> (u64, u64) {
    let first = |high: u64| high * (high - 1) / 2;
    // Rounding can leave the root a step off for a large `i`.
    let mut high = ((1.0 + (1.0 + 8.0 * i as f64).sqrt()) / 2.0) as u64;
    while first(high) > i {
        high -= 1;
    }
    while first(high + 1) <= i {
        high += 1;
    }
    (i - first(high), high)
}

/// Pairs that are each an edge with one probability, cut into ranges.
#[derive(Debug)]
struct Sampled {
    pairs: Pairs,
    p: f64,
    /// Pairs in a range, but the last.
    range: u64,
    ranges: u64,
}

impl Sampled {
    fn new(pairs: Pairs, p: f64) -> Self {
        let len = if p > 0.0 { pairs.len() } else { 0 };
        // About BLOCK edges to a range (a float too large for a u64 is its
        // largest).
        let range = ((BLOCK as f64 / p) as u64).max(1);
        Sampled {
            pairs,
            p,
            range,
            ranges: len.div_ceil(range),
        }
    }

    fn for_each(&self, range: u64, rng: &mut SplitMix64, mut edge: impl FnMut(u32, u32)) {
        let mut i = range * self.range;
        let end = i.saturating_add(self.range).min(self.pairs.len());
        if self.p >= 1.0 {
            (i..end).for_each(|i| {
                let (s, d) = self.pairs.get(i);
                edge(s, d);
            });
            return;
        }
        // The pairs skipped before the next edge are geometric.
        let per_skip = 1.0 / (-self.p).ln_1p();
        loop {
            let skip = ((1.0 - rng.unit()).ln() * per_skip) as u64;
            i = i.saturating_add(skip);
            if i >= end {
                return;
            }
            let (s, d) = self.pairs.get(i);
            edge(s, d);
            i += 1;
        }
    }
}

#[derive(Debug)]
enum Source {
    /// One set of pairs after another.
    Sampled(Vec<Sampled>),
    /// The pairs whose numbers are `chosen`, sorted.
    Chosen {
        pairs: Pairs,
        chosen: Vec<u64>,
    },
    /// Every pair but those `left_out`, sorted.
    AllBut {
        pairs: Pairs,
        left_out: Vec<u64>,
    },
    /// Edge `e` of a Barabási-Albert graph, by its older end.
    Attached {
        m: u64,
        older: Vec<u32>,
    },
    /// Edge `e` of a ring, `per_node` of them to a node, by its other end.
    Ring {
        per_node: u64,
        other: Vec<u32>,
    },
    Rmat {
        model: Rmat,
        edges: u64,
    },
}

/// A generated graph's edges, in blocks that can be read in any order.
#[derive(Debug)]
pub struct EdgeBlocks {
    seed: u64,
    source: Source,
}

impl EdgeBlocks {
    pub fn n_blocks(&self) -> u64 {
        match &self.source {
            Source::Sampled(sets) => sets.iter().map(|s| s.ranges).sum(),
            Source::AllBut { pairs, .. } => pairs.len().div_ceil(BLOCK),
            Source::Chosen { chosen, .. } => (chosen.len() as u64).div_ceil(BLOCK),
            Source::Attached { older: ends, .. } | Source::Ring { other: ends, .. } => {
                (ends.len() as u64).div_ceil(BLOCK)
            }
            Source::Rmat { edges, .. } => edges.div_ceil(BLOCK),
        }
    }

    /// Give `edge` each edge of block `block`, as source and destination.
    pub fn for_each(&self, block: u64, mut edge: impl FnMut(u32, u32)) {
        let within = |len: u64| block * BLOCK..((block + 1) * BLOCK).min(len);
        let slice = |len: usize| {
            let r = within(len as u64);
            r.start as usize..r.end as usize
        };
        match &self.source {
            Source::Sampled(sets) => {
                let mut range = block;
                for set in sets {
                    if range < set.ranges {
                        set.for_each(range, &mut SplitMix64::stream(self.seed, block), edge);
                        return;
                    }
                    range -= set.ranges;
                }
            }
            Source::Chosen { pairs, chosen } => {
                for &i in &chosen[slice(chosen.len())] {
                    let (s, d) = pairs.get(i);
                    edge(s, d);
                }
            }
            Source::AllBut { pairs, left_out } => {
                let range = within(pairs.len());
                let mut next = left_out.partition_point(|&i| i < range.start);
                for i in range {
                    if left_out.get(next) == Some(&i) {
                        next += 1;
                        continue;
                    }
                    let (s, d) = pairs.get(i);
                    edge(s, d);
                }
            }
            Source::Attached { m, older } => {
                for e in slice(older.len()) {
                    // The star's edges run from its centre, node 0.
                    let (s, d) = (newer_end(e as u64, *m), older[e]);
                    edge(s, d);
                }
            }
            Source::Ring { per_node, other } => {
                for e in slice(other.len()) {
                    edge((e as u64 / per_node) as u32, other[e]);
                }
            }
            Source::Rmat { model, edges } => {
                for i in within(*edges) {
                    let (s, d) = model.edge(self.seed, i);
                    edge(s, d);
                }
            }
        }
    }

    /// The next blocks to read together from block `from` on: a few for each
    /// thread. Empty past the last.
    pub fn next_blocks(&self, from: u64) -> Range<u64> {
        let end = from + 2 * current_num_threads() as u64;
        from..end.min(self.n_blocks()).max(from)
    }

    /// The edges of each of `blocks`, as `Int64` columns.
    pub fn columns(&self, blocks: Range<u64>) -> Vec<(Vec<i64>, Vec<i64>)> {
        blocks
            .into_par_iter()
            .map(|b| {
                // A sampled block's edges vary around BLOCK by a few hundred.
                let room = (BLOCK + BLOCK / 32) as usize;
                let (mut src, mut dst) = (Vec::with_capacity(room), Vec::with_capacity(room));
                self.for_each(b, |s, d| {
                    src.push(i64::from(s));
                    dst.push(i64::from(d));
                });
                (src, dst)
            })
            .collect()
    }

    /// Every edge, as sources and destinations.
    pub fn collect(&self) -> (Vec<u32>, Vec<u32>) {
        let blocks: Vec<Vec<(u32, u32)>> = (0..self.n_blocks())
            .into_par_iter()
            .map(|b| {
                let mut edges = Vec::new();
                self.for_each(b, |s, d| edges.push((s, d)));
                edges
            })
            .collect();
        blocks.into_iter().flatten().unzip()
    }
}

impl EdgeModel {
    /// About the most bytes [`Self::generate`] keeps in memory at once.
    pub fn memory(&self) -> u64 {
        match *self {
            EdgeModel::ErdosRenyiEdges { n, m, directed } => {
                m.min(pairs(n, directed) - m).saturating_mul(8)
            }
            EdgeModel::BarabasiAlbert { n, m } => {
                u64::from(m).saturating_mul(4 * u64::from(n - m)) + 4 * u64::from(n)
            }
            EdgeModel::WattsStrogatz { n, k, .. } if k < n => {
                u64::from(k / 2).saturating_mul(4 * u64::from(n)) + 4 * u64::from(n)
            }
            _ => 0,
        }
    }

    /// The model's edges for `seed`. The bounds each model's docs give must
    /// hold. This part of the work takes [`Self::memory`].
    pub fn generate(&self, seed: u64) -> Result<EdgeBlocks, OutOfMemory> {
        let source = match *self {
            EdgeModel::ErdosRenyi { n, p, directed } => {
                Source::Sampled(vec![Sampled::new(Pairs::of(n, directed), p)])
            }
            EdgeModel::StochasticBlock {
                ref sizes,
                p_in,
                p_out,
            } => Source::Sampled(vec![
                Sampled::new(Pairs::blocks(sizes, true), p_in),
                Sampled::new(Pairs::blocks(sizes, false), p_out),
            ]),
            EdgeModel::ErdosRenyiEdges { n, m, directed } => {
                let pairs = Pairs::of(n, directed);
                let len = pairs.len();
                match m <= len / 2 {
                    true => Source::Chosen {
                        chosen: distinct(len, m, seed)?,
                        pairs,
                    },
                    false => Source::AllBut {
                        left_out: distinct(len, len - m, seed)?,
                        pairs,
                    },
                }
            }
            EdgeModel::BarabasiAlbert { n, m } => Source::Attached {
                m: u64::from(m),
                older: attach(n, m, seed)?,
            },
            EdgeModel::WattsStrogatz { n, k, .. } if k == n => {
                Source::Sampled(vec![Sampled::new(Pairs::of(n, false), 1.0)])
            }
            EdgeModel::WattsStrogatz { n, k, p } => Source::Ring {
                per_node: u64::from(k / 2).max(1),
                other: ring(n, k / 2, p, seed)?,
            },
            EdgeModel::Rmat { model, edges } => Source::Rmat { model, edges },
        };
        Ok(EdgeBlocks { seed, source })
    }
}

/// An empty vector with room for `len` values.
pub(crate) fn room<T>(len: u64) -> Result<Vec<T>, OutOfMemory> {
    let bytes = OutOfMemory(len.saturating_mul(size_of::<T>() as u64));
    let mut v = Vec::new();
    v.try_reserve_exact(usize::try_from(len).map_err(|_| bytes)?)
        .map_err(|_| bytes)?;
    Ok(v)
}

/// `count` different numbers below `below`, sorted, every such set as likely:
/// draw as many as are missing, sort, drop the repeats, and again. `count` is
/// at most half of `below`, so few rounds do.
fn distinct(below: u64, count: u64, seed: u64) -> Result<Vec<u64>, OutOfMemory> {
    let mut chosen: Vec<u64> = room(count)?;
    let mut stream = 0u64;
    while (chosen.len() as u64) < count {
        let had = chosen.len();
        chosen.resize(count as usize, 0);
        chosen[had..]
            .par_chunks_mut(BLOCK as usize)
            .enumerate()
            .for_each(|(i, draws)| {
                let mut rng = SplitMix64::stream(seed, stream + i as u64);
                draws.fill_with(|| rng.below_u64(below));
            });
        stream += (count - had as u64).div_ceil(BLOCK);
        sort(&mut chosen);
        chosen.dedup();
    }
    Ok(chosen)
}

fn sort(xs: &mut [u64]) {
    #[cfg(feature = "rayon")]
    xs.par_sort_unstable();
    #[cfg(not(feature = "rayon"))]
    xs.sort_unstable();
}

/// The newer end of edge `e` of a Barabási-Albert graph: the first `m` edges
/// are the star's, from its centre 0 to nodes 1 to `m`, and each later node
/// has the next `m`.
fn newer_end(e: u64, m: u64) -> u32 {
    if e < m {
        0
    } else {
        (e / m + m) as u32
    }
}

/// The older end of each edge of a Barabási-Albert graph (for the star's
/// edges, the leaf). A node is drawn in proportion to its degree by drawing an
/// end of an earlier edge; one drawn twice for a node is drawn again.
fn attach(n: u32, m: u32, seed: u64) -> Result<Vec<u32>, OutOfMemory> {
    let per_node = u64::from(m);
    let mut older: Vec<u32> = room(per_node.saturating_mul(u64::from(n - m)))?;
    older.extend(1..=m);
    // The last node each node was drawn for. The nodes drawn for start past
    // the star, so 0 is none.
    let mut drawn_for: Vec<u32> = room(u64::from(n))?;
    drawn_for.resize(n as usize, 0);
    let mut rng = SplitMix64::stream(seed, 0);
    for node in m + 1..n {
        let ends = 2 * older.len() as u64;
        for _ in 0..m {
            let v = loop {
                let end = rng.below_u64(ends);
                let v = match end % 2 {
                    0 => newer_end(end / 2, per_node),
                    _ => older[(end / 2) as usize],
                };
                if drawn_for[v as usize] != node {
                    break v;
                }
            };
            drawn_for[v as usize] = node;
            older.push(v);
        }
    }
    Ok(older)
}

/// The other end of each edge of a Watts-Strogatz graph: node `u` has the
/// edges `u * half..(u + 1) * half`, at first to the next `half` nodes round
/// the ring. As NetworkX does, the edges to the next node are moved first,
/// round the ring, then those to the one after; the far end moves to any node
/// that is not `u` or already joined to it, and an edge of a node joined to
/// every other stays.
fn ring(n: u32, half: u32, p: f64, seed: u64) -> Result<Vec<u32>, OutOfMemory> {
    let h = half as usize;
    let mut other: Vec<u32> = room(u64::from(n) * u64::from(half))?;
    let wrap = |x: u64| (x % u64::from(n)) as u32;
    for u in 0..n {
        other.extend((1..=half).map(|j| wrap(u64::from(u) + u64::from(j))));
    }
    if p <= 0.0 || half == 0 {
        return Ok(other);
    }
    let mut degree: Vec<u32> = room(u64::from(n))?;
    degree.resize(n as usize, 2 * half);
    let mut rng = SplitMix64::stream(seed, 0);
    let own = |u: u32| -> Range<usize> { u as usize * h..(u as usize + 1) * h };
    for j in 0..h {
        for u in 0..n {
            if rng.unit() >= p || degree[u as usize] >= n - 1 {
                continue;
            }
            // Each edge is among the edges of one of its ends.
            let w = loop {
                let w = rng.below_u64(u64::from(n)) as u32;
                if w != u && !other[own(u)].contains(&w) && !other[own(w)].contains(&u) {
                    break w;
                }
            };
            let end = &mut other[u as usize * h + j];
            degree[*end as usize] -= 1;
            degree[w as usize] += 1;
            *end = w;
        }
    }
    Ok(other)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn pairs_are_numbered_once_each() {
        let sizes = [3u32, 0, 4, 1, 5];
        let block = |v: u32| {
            let mut at = 0;
            sizes.iter().position(|s| {
                at += s;
                v < at
            })
        };
        let (inside, across) = (Pairs::blocks(&sizes, true), Pairs::blocks(&sizes, false));
        assert_eq!(inside.len() + across.len(), pairs(13, false));
        let mut seen = HashSet::new();
        for (set, same) in [(&inside, true), (&across, false)] {
            for i in 0..set.len() {
                let (s, d) = set.get(i);
                assert!(s < d && d < 13);
                assert_eq!(block(s) == block(d), same, "{s} {d}");
                assert!(seen.insert((s, d)));
            }
        }
        let ordered = Pairs::of(7, true);
        let all: HashSet<_> = (0..ordered.len()).map(|i| ordered.get(i)).collect();
        assert_eq!((ordered.len(), all.len()), (42, 42));
        assert!(all.iter().all(|&(s, d)| s != d && s < 7 && d < 7));
    }

    /// The square root is off by a step at sizes a `f64` cannot hold.
    #[test]
    fn large_pairs_are_exact() {
        for n in [u32::MAX, u32::MAX - 1, 94_906_267, 94_906_268] {
            let set = Pairs::of(n, false);
            let last = set.len() - 1;
            assert_eq!(set.get(last), (n - 2, n - 1));
            assert_eq!(set.get(last - u64::from(n - 1) + 1), (0, n - 1));
            assert_eq!(set.get(last - u64::from(n - 1)), (n - 3, n - 2));
            let set = Pairs::of(n, true);
            assert_eq!(set.get(set.len() - 1), (n - 1, n - 2));
        }
    }

    /// Every pair is as likely, whichever way the sample is taken.
    #[test]
    fn pairs_are_uniform() {
        for m in [4u64, 15, 17] {
            let mut hits = vec![0u32; 6 * 6];
            for seed in 0..9000 {
                let model = EdgeModel::ErdosRenyiEdges {
                    n: 7,
                    m,
                    directed: false,
                };
                let (s, d) = model.generate(seed).unwrap().collect();
                assert_eq!(s.len() as u64, m);
                for (s, d) in s.into_iter().zip(d) {
                    hits[(s * 6 + d - 1) as usize] += 1;
                }
            }
            let share = m as f64 / 21.0;
            let sigma = (9000.0 * share * (1.0 - share)).sqrt();
            let hits: Vec<u32> = hits.into_iter().filter(|h| *h > 0).collect();
            assert_eq!(hits.len(), 21);
            for h in hits {
                assert!((f64::from(h) - 9000.0 * share).abs() < 5.0 * sigma);
            }
        }
    }

    /// On four nodes with one edge each, the path of a Barabási-Albert tree
    /// has a known law: node 3 joins a node of degree 2 with chance 2/4.
    #[test]
    fn attachment_is_by_degree() {
        let mut hub = 0;
        for seed in 0..10_000 {
            let older = attach(4, 1, seed).unwrap();
            assert_eq!(older[0], 1);
            // Node 2 joined node 0 or 1, which then has degree 2.
            hub += u32::from(older[2] == older[1]);
        }
        assert!((f64::from(hub) - 5000.0).abs() < 5.0 * 50.0, "{hub}");
    }

    #[test]
    fn rmat_is_one_stream() {
        let model = Rmat::graph500(9);
        let mut rng = splitmix64_at(42, 0);
        for i in 0..100 {
            let draws: Vec<f64> = (0..9).map(|_| rng.unit()).collect();
            let s = draws.iter().fold(0, |s, r| s << 1 | u32::from(*r >= 0.76));
            assert_eq!(model.edge(42, i).0, s);
        }
    }

    /// The same edges in the same order on any number of threads, read at once
    /// or a few blocks at a time.
    #[cfg(feature = "rayon")]
    #[test]
    fn threads_do_not_matter() {
        let models = [
            EdgeModel::ErdosRenyi {
                n: 2000,
                p: 0.1,
                directed: true,
            },
            EdgeModel::ErdosRenyiEdges {
                n: 2000,
                m: 300_000,
                directed: false,
            },
            EdgeModel::BarabasiAlbert { n: 50_000, m: 4 },
            EdgeModel::WattsStrogatz {
                n: 50_000,
                k: 8,
                p: 0.3,
            },
            EdgeModel::Rmat {
                model: Rmat::graph500(14),
                edges: 200_001,
            },
            EdgeModel::StochasticBlock {
                sizes: vec![1000, 2000],
                p_in: 0.08,
                p_out: 0.02,
            },
        ];
        for model in models {
            let read = |threads: usize| {
                let pool = rayon::ThreadPoolBuilder::new().num_threads(threads);
                pool.build().unwrap().install(|| {
                    let blocks = model.generate(9).unwrap();
                    let mut edges = Vec::new();
                    let mut at = blocks.next_blocks(0);
                    while !at.is_empty() {
                        for (s, d) in blocks.columns(at.clone()) {
                            edges.extend(s.into_iter().zip(d));
                        }
                        at = blocks.next_blocks(at.end);
                    }
                    let (s, d) = blocks.collect();
                    let whole = s.into_iter().zip(d);
                    let whole = whole.map(|(s, d)| (i64::from(s), i64::from(d)));
                    assert!(whole.eq(edges.iter().copied()));
                    edges
                })
            };
            let one = read(1);
            assert!(one.len() > 2 * BLOCK as usize, "several blocks");
            assert!(one == read(3) && one == read(4), "{model:?}");
        }
    }

    #[test]
    fn what_does_not_fit_is_an_error() {
        assert_eq!(room::<u64>(u64::MAX).err(), Some(OutOfMemory(u64::MAX)));
    }
}
