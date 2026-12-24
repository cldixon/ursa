//! The matches of a triangle pattern, counted or listed (URSA-80).
//!
//! `triangle_count` counts the triangles of a simple undirected graph, each
//! once. A SQL/PGQ pattern of three edges between three nodes, such as
//! `(a)-[]->(b)-[]->(c)-[]->(a)`, asks for something else: its *matches*, one
//! per choice of three edge rows that fit. Each of the three nodes may be
//! `a`, so a directed 3-cycle is three matches; parallel edges are different
//! edge rows, so they multiply; and nothing says the nodes differ, so a
//! self-loop `x -> x` is a match with `a = b = c = x`, and a self-loop with an
//! edge there and back is three more.
//!
//! [`TriangleMatches`] finds them as `triangle_count` finds its triangles
//! ([`super::triangle`]): nodes are ranked by degree, each unordered pair of
//! neighbours is kept once, in the list of its lower-ranked end, and a
//! triangle of three different nodes is a common entry of two such lists,
//! found once, at its lowest corner. Beside each entry is how many edges go
//! each way. A triangle's matches are then the ways to place the pattern on
//! its corners (six), each counting the product of its three edges'
//! multiplicities. The matches with a node twice need a self-loop, and are
//! read off the entries beside one. The lists are `O(√m)` long, so the work is
//! `O(m^1.5)` whatever the order the pattern is written in, where a plan of
//! joins lists every path of two edges first: on a graph with hubs, the sum of
//! the squares of their degrees.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;

use crate::blocks::Blocks;
use crate::parallel::*;
use crate::topology::Topology;

/// Which edges a step of a pattern, or of a walk, follows from its first
/// node to its second.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Step {
    /// An edge from the first to the second.
    Out,
    /// An edge from the second to the first.
    In,
    /// Either; a self-loop is one edge, taken once.
    Both,
}

/// Nodes, consecutive in rank, that one task (or one [`Cursor`] block) reads.
const BLOCK: usize = 256;

/// A list at least this long is marked in a position table while its node is
/// the lowest corner, and the lists it meets are looked up in the table.
const MARK_MIN: usize = 32;

/// A list this many times longer than what is left of the marked one is
/// searched for its entries instead of read.
const MARK_RATIO: usize = 8;

/// Where an edge between two corners is counted: the edges from the lower
/// ranked to the higher, the other way, or both.
const UP: usize = 0;
const DOWN: usize = 1;
const EITHER: usize = 2;

/// The multiplicities a placement of the pattern multiplies on a triangle of
/// ranks `u < v < w`: which counts of the entries `uv`, `uw` and `vw`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Factors {
    uv: usize,
    uw: usize,
    vw: usize,
}

/// The six ways to place three variables on three corners: `place[i]` is
/// variable `i`'s corner.
const PLACES: [[usize; 3]; 6] = [
    [0, 1, 2],
    [0, 2, 1],
    [1, 0, 2],
    [1, 2, 0],
    [2, 0, 1],
    [2, 1, 0],
];

/// One combination of nodes for the pattern's three variables, and how many
/// matches bind them so.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Match {
    pub nodes: [u32; 3],
    /// Saturated at `u64::MAX`, which no reader lists to the end.
    pub times: u64,
}

/// A graph's adjacency, prepared to match one triangle pattern (see the
/// module docs).
pub struct TriangleMatches {
    steps: [Step; 3],
    /// The node of each rank: every node with an edge, by degree.
    order: Vec<u32>,
    /// Rank `r`'s neighbours of higher rank, ascending, are
    /// `lists[offsets[r]..offsets[r + 1]]`.
    offsets: Vec<u64>,
    lists: Vec<u32>,
    /// Per entry, the edges [`UP`], [`DOWN`] and [`EITHER`] way; only the
    /// ones the pattern reads are filled.
    counts: [Vec<u32>; 3],
    /// Per rank, its self-loops; empty when the graph has none.
    loops: Vec<u32>,
    /// The factors of each of [`PLACES`].
    places: [Factors; 6],
}

/// A reader's place in the matches, and its working memory.
#[derive(Default)]
pub struct Cursor {
    /// The ranks left of the block, the first the current lowest corner.
    u: usize,
    end: usize,
    /// The next entry of `u`'s list; `None` before `u` is begun.
    k: Option<usize>,
    marks: Marks,
}

/// A position table: per rank `base + i`, its position in the marked list
/// plus one, or 0.
#[derive(Default)]
struct Marks(Vec<u32>);

impl TriangleMatches {
    /// Prepare `topo` for the pattern whose steps join variables 0 to 1, 1 to
    /// 2 and 2 to 0.
    pub fn build(topo: &Topology, steps: [Step; 3]) -> Self {
        let places = PLACES.map(|place| factors(steps, place));
        let n = topo.n_nodes();
        let out = topo.out();
        let nodes = Blocks::of_offsets(&out.offsets);
        let counters = |n: usize| -> Vec<AtomicU32> { (0..n).map(|_| AtomicU32::new(0)).collect() };
        // Each node's edge ends. A sum past `u32` cannot be: the edges are
        // numbered by `u32`, and a self-loop counts once.
        let ends = counters(n);
        let has_loops = AtomicBool::new(false);
        nodes.for_each(|block| {
            for u in block {
                let mut own = 0;
                out.for_each_neighbor(u as u32, |w| {
                    own += 1;
                    if w as usize != u {
                        ends[w as usize].fetch_add(1, Relaxed);
                    } else if !has_loops.load(Relaxed) {
                        has_loops.store(true, Relaxed);
                    }
                });
                if own > 0 {
                    ends[u].fetch_add(own, Relaxed);
                }
            }
        });
        let ends: Vec<u32> = ends.into_iter().map(AtomicU32::into_inner).collect();
        let (order, rank1) = super::triangle::ranks(n, 1, |v| ends[v as usize] as usize);
        drop(ends);
        let n_ranked = order.len();
        let rank = |v: u32| rank1[v as usize] - 1;

        // Every edge between two nodes, in the list of its lower-ranked end:
        // the higher rank, and which way it goes in the last bit. Counted,
        // then placed (in any order: each list is sorted next).
        let lens = counters(n_ranked);
        let loops = counters(if has_loops.into_inner() { n_ranked } else { 0 });
        nodes.for_each(|block| {
            for u in block {
                out.for_each_neighbor(u as u32, |w| {
                    let (ru, rw) = (rank(u as u32), rank(w));
                    if ru == rw {
                        loops[ru as usize].fetch_add(1, Relaxed);
                    } else {
                        lens[ru.min(rw) as usize].fetch_add(1, Relaxed);
                    }
                });
            }
        });
        let mut bounds = vec![0u64; n_ranked + 1];
        for r in 0..n_ranked {
            bounds[r + 1] = bounds[r] + u64::from(lens[r].load(Relaxed));
        }
        let ways: Vec<AtomicU64> = (0..bounds[n_ranked]).map(|_| AtomicU64::new(0)).collect();
        nodes.for_each(|block| {
            for u in block {
                out.for_each_neighbor(u as u32, |w| {
                    let (ru, rw) = (rank(u as u32), rank(w));
                    if ru != rw {
                        let low = ru.min(rw) as usize;
                        // The counts go back down to 0 as they are placed.
                        let left = lens[low].fetch_sub(1, Relaxed);
                        let way = if ru < rw { UP } else { DOWN };
                        ways[bounds[low] as usize + left as usize - 1]
                            .store(u64::from(ru.max(rw)) << 1 | way as u64, Relaxed);
                    }
                });
            }
        });
        drop((lens, rank1));
        let mut ways: Vec<u64> = ways.into_iter().map(AtomicU64::into_inner).collect();

        // Each list sorted, and its equal ranks made one entry with counts.
        let needs = |c: usize| places.iter().any(|f| [f.uv, f.uw, f.vw].contains(&c));
        let needs = [needs(UP), needs(DOWN), needs(EITHER)];
        let blocks = Blocks::of_offsets(&bounds);
        let mut pieces = Vec::new();
        let mut rest = ways.as_mut_slice();
        for block in blocks.ranges() {
            let len = (bounds[block.end] - bounds[block.start]) as usize;
            let (piece, tail) = rest.split_at_mut(len);
            pieces.push((block, piece));
            rest = tail;
        }
        type Part = (Vec<u32>, Vec<u32>, [Vec<u32>; 3]);
        let parts: Vec<Part> = pieces
            .into_par_iter()
            .map(|(block, piece)| {
                let from = bounds[block.start];
                let mut part: Part = Default::default();
                let (lens, list, counts) = &mut part;
                for r in block {
                    let own =
                        &mut piece[(bounds[r] - from) as usize..(bounds[r + 1] - from) as usize];
                    own.sort_unstable();
                    let before = list.len();
                    for same in own.chunk_by(|a, b| a >> 1 == b >> 1) {
                        list.push((same[0] >> 1) as u32);
                        let down = same.iter().filter(|&&way| way & 1 == DOWN as u64).count();
                        let each = [same.len() - down, down, same.len()];
                        for (c, n) in each.into_iter().enumerate() {
                            if needs[c] {
                                counts[c].push(n as u32);
                            }
                        }
                    }
                    lens.push((list.len() - before) as u32);
                }
                part
            })
            .collect();
        drop((ways, bounds));
        let mut offsets = Vec::with_capacity(n_ranked + 1);
        offsets.push(0u64);
        let entries = parts.iter().map(|(_, list, _)| list.len()).sum();
        let mut lists = Vec::with_capacity(entries);
        let mut counts = needs.map(|needed| Vec::with_capacity(if needed { entries } else { 0 }));
        for (lens, list, part) in parts {
            for len in lens {
                offsets.push(offsets[offsets.len() - 1] + u64::from(len));
            }
            lists.extend(list);
            for (all, part) in counts.iter_mut().zip(part) {
                all.extend(part);
            }
        }
        Self {
            steps,
            order,
            offsets,
            lists,
            counts,
            loops: loops.into_iter().map(AtomicU32::into_inner).collect(),
            places,
        }
    }

    /// The number of matches, or `None` if `stop` was set before the end. It
    /// can pass `u64`: with parallel edges it is a sum of products of three
    /// `u32` counts, whose sum over a graph of under 2^32 edges a `u128`
    /// holds.
    pub fn count(&self, stop: &AtomicBool) -> Option<u128> {
        // The six places, equal ones together.
        let mut terms: Vec<(Factors, u32)> = Vec::new();
        for f in self.places {
            match terms.iter_mut().find(|(g, _)| *g == f) {
                Some((_, times)) => *times += 1,
                None => terms.push((f, 1)),
            }
        }
        let pool = Mutex::new(Vec::<Marks>::new());
        let total = (0..self.n_blocks())
            .into_par_iter()
            .map(|b| {
                if stop.load(Relaxed) {
                    return 0;
                }
                let mut marks = pool.lock().unwrap().pop().unwrap_or_default();
                let mut found = 0u128;
                for u in b * BLOCK..((b + 1) * BLOCK).min(self.order.len()) {
                    found += self.count_at(u, &terms, &mut marks);
                }
                pool.lock().unwrap().push(marks);
                found
            })
            .sum();
        (!stop.load(Relaxed)).then_some(total)
    }

    /// The matches whose lowest corner is `u`.
    fn count_at(&self, u: usize, terms: &[(Factors, u32)], marks: &mut Marks) -> u128 {
        let mut found = 0u128;
        self.for_each_with_loops(u, None, |m| found += u128::from(m.times));
        let own = self.range(u);
        for k in own.clone() {
            self.for_each_with_loops(u, Some(k), |m| found += u128::from(m.times));
        }
        if own.len() < 2 {
            return found;
        }
        self.mark(u, marks);
        for k in own.clone() {
            // One term at a time is one loop with two lists of factors: what
            // most patterns come to. A sum over `w` of a product of two
            // counts is under 2^64: the first counts' sum is at most the
            // graph's edges, under 2^32, and so is each second.
            let mut sums = [0u64; 6];
            self.common(own.clone(), k, marks, |uw, vw| {
                for ((f, _), sum) in terms.iter().zip(&mut sums) {
                    *sum += u64::from(self.counts[f.uw][uw]) * u64::from(self.counts[f.vw][vw]);
                }
            });
            for ((f, times), sum) in terms.iter().zip(sums) {
                let uv = u128::from(self.counts[f.uv][k]);
                found += u128::from(*times) * uv * u128::from(sum);
            }
        }
        self.unmark(u, marks);
        found
    }

    /// How many blocks [`Self::start`] takes: read each once, in any order
    /// and from any thread, for every match.
    pub fn n_blocks(&self) -> usize {
        self.order.len().div_ceil(BLOCK)
    }

    /// Put `cursor`, which has read its block to the end, at the start of
    /// block `block`.
    pub fn start(&self, cursor: &mut Cursor, block: usize) {
        cursor.u = block * BLOCK;
        cursor.end = ((block + 1) * BLOCK).min(self.order.len());
        cursor.k = None;
    }

    /// Push the next matches of `cursor`'s block to `into`: the ones of one
    /// pair of nodes, six per common neighbour at most, so perhaps none.
    /// `false` once the block is read. Returns the entries read too, as a
    /// measure of the work.
    pub fn read(&self, cursor: &mut Cursor, into: &mut Vec<Match>) -> Option<usize> {
        if cursor.u >= cursor.end {
            return None;
        }
        let u = cursor.u;
        let own = self.range(u);
        let k = match cursor.k {
            None => {
                self.for_each_with_loops(u, None, |m| into.push(m));
                self.mark(u, &mut cursor.marks);
                own.start
            }
            Some(k) => k,
        };
        if k >= own.end {
            self.unmark(u, &mut cursor.marks);
            cursor.u += 1;
            cursor.k = None;
            return Some(1);
        }
        cursor.k = Some(k + 1);
        self.for_each_with_loops(u, Some(k), |m| into.push(m));
        let v = self.lists[k] as usize;
        let read = self.common(own, k, &cursor.marks, |uw, vw| {
            let corners = [u, v, self.lists[uw] as usize].map(|r| self.order[r]);
            for (place, f) in PLACES.iter().zip(&self.places) {
                let times = product([
                    self.counts[f.uv][k],
                    self.counts[f.uw][uw],
                    self.counts[f.vw][vw],
                ]);
                if times > 0 {
                    into.push(Match {
                        nodes: place.map(|corner| corners[corner]),
                        times,
                    });
                }
            }
        });
        Some(1 + read)
    }

    /// Where rank `r`'s list is in [`Self::lists`].
    #[inline]
    fn range(&self, r: usize) -> std::ops::Range<usize> {
        self.offsets[r] as usize..self.offsets[r + 1] as usize
    }

    /// Whether rank `r`'s list is looked up in a position table.
    fn marked(&self, r: usize) -> bool {
        self.range(r).len() >= MARK_MIN
    }

    fn mark(&self, u: usize, marks: &mut Marks) {
        if !self.marked(u) {
            return;
        }
        marks.0.resize(self.order.len(), 0);
        for k in self.range(u) {
            marks.0[self.lists[k] as usize] = (k - self.offsets[u] as usize) as u32 + 1;
        }
    }

    fn unmark(&self, u: usize, marks: &mut Marks) {
        if self.marked(u) {
            for k in self.range(u) {
                marks.0[self.lists[k] as usize] = 0;
            }
        }
    }

    /// Call `f` with the places of each common entry `w` of the list `own`
    /// (which `marks` has, if it is long) and of the list of its entry `k`,
    /// `v`: in the first, then in the second. Returns the entries read.
    #[inline(always)]
    fn common(
        &self,
        own: std::ops::Range<usize>,
        k: usize,
        marks: &Marks,
        mut f: impl FnMut(usize, usize),
    ) -> usize {
        // The list of `v` holds ranks above `v`, which come after it in `own`.
        let above = &self.lists[k + 1..own.end];
        let Some(&last) = above.last() else {
            return 0;
        };
        let theirs = self.range(self.lists[k] as usize);
        let list = &self.lists[theirs.clone()];
        if list.len() / MARK_RATIO > above.len() {
            // Much longer: search it for the few.
            let mut from = 0;
            for (i, &w) in above.iter().enumerate() {
                from += list[from..].partition_point(|&x| x < w);
                if list.get(from) == Some(&w) {
                    f(k + 1 + i, theirs.start + from);
                }
            }
            above.len()
        } else if own.len() >= MARK_MIN {
            for (j, &w) in list.iter().enumerate() {
                if w > last {
                    break;
                }
                let at = marks.0[w as usize];
                if at != 0 {
                    f(own.start + at as usize - 1, theirs.start + j);
                }
            }
            list.len()
        } else {
            let (mut i, mut j) = (0, 0);
            while i < above.len() && j < list.len() {
                match above[i].cmp(&list[j]) {
                    std::cmp::Ordering::Less => i += 1,
                    std::cmp::Ordering::Greater => j += 1,
                    std::cmp::Ordering::Equal => {
                        f(k + 1 + i, theirs.start + j);
                        i += 1;
                        j += 1;
                    }
                }
            }
            above.len() + list.len()
        }
    }

    /// The matches that bind a node twice: with `k` `None`, `u` for all three
    /// variables; else `u` and the node of its entry `k`, one of them twice.
    #[inline]
    fn for_each_with_loops(&self, u: usize, k: Option<usize>, mut f: impl FnMut(Match)) {
        if self.loops.is_empty() {
            return;
        }
        let Some(k) = k else {
            let n = self.loops[u];
            if n > 0 {
                f(Match {
                    nodes: [self.order[u]; 3],
                    times: product([n; 3]),
                });
            }
            return;
        };
        let v = self.lists[k] as usize;
        for (twice, once, up) in [(u, v, true), (v, u, false)] {
            let loops = self.loops[twice];
            if loops == 0 {
                continue;
            }
            // The edges a step from `twice` (or, `back`, to it) can take.
            // Both ways are kept when a step has a direction: of the six
            // places, some take it up and some down.
            let edges = |step: Step, back: bool| match step {
                Step::Both => self.counts[EITHER][k],
                step => {
                    let way = if (step == Step::Out) == (up != back) {
                        UP
                    } else {
                        DOWN
                    };
                    self.counts[way][k]
                }
            };
            // Variables `s` and `s + 1` are `twice`, joined by step `s`; the
            // next step leaves `twice` and the one after comes back.
            for s in 0..3 {
                let times = product([
                    loops,
                    edges(self.steps[(s + 1) % 3], false),
                    edges(self.steps[(s + 2) % 3], true),
                ]);
                if times > 0 {
                    let mut nodes = [self.order[twice]; 3];
                    nodes[(s + 2) % 3] = self.order[once];
                    f(Match { nodes, times });
                }
            }
        }
    }
}

/// The product of three counts, saturated.
#[inline]
fn product([a, b, c]: [u32; 3]) -> u64 {
    (u64::from(a) * u64::from(b)).saturating_mul(u64::from(c))
}

/// The factors of the pattern `steps` with variable `i` on corner `place[i]`.
fn factors(steps: [Step; 3], place: [usize; 3]) -> Factors {
    let mut ways = [EITHER; 3]; // by the corner a pair leaves out
    for (s, step) in steps.into_iter().enumerate() {
        let (from, to) = (place[s], place[(s + 1) % 3]);
        ways[3 - from - to] = match step {
            Step::Both => EITHER,
            step if (step == Step::Out) == (from < to) => UP,
            _ => DOWN,
        };
    }
    Factors {
        uv: ways[2],
        uw: ways[1],
        vw: ways[0],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEPS: [Step; 3] = [Step::Out, Step::In, Step::Both];

    /// Every match by trying every three nodes, as the pattern reads.
    fn by_definition(n: usize, edges: &[(u32, u32)], steps: [Step; 3]) -> Vec<Match> {
        let mut m = vec![vec![0u64; n]; n];
        for &(s, d) in edges {
            m[s as usize][d as usize] += 1;
        }
        let ways = |step: Step, x: usize, y: usize| match step {
            Step::Out => m[x][y],
            Step::In => m[y][x],
            Step::Both if x == y => m[x][x],
            Step::Both => m[x][y] + m[y][x],
        };
        let mut all = Vec::new();
        for a in 0..n {
            for b in 0..n {
                for c in 0..n {
                    let times = ways(steps[0], a, b) * ways(steps[1], b, c) * ways(steps[2], c, a);
                    if times > 0 {
                        let nodes = [a as u32, b as u32, c as u32];
                        all.push(Match { nodes, times });
                    }
                }
            }
        }
        all
    }

    fn listed(matches: &TriangleMatches) -> Vec<Match> {
        let (mut all, mut cursor) = (Vec::new(), Cursor::default());
        for block in 0..matches.n_blocks() {
            matches.start(&mut cursor, block);
            while matches.read(&mut cursor, &mut all).is_some() {}
        }
        all.sort();
        all
    }

    fn random(n: u32, m: usize, seed: u64) -> Vec<(u32, u32)> {
        let mut x = seed;
        let mut next = move || {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (x >> 33) as u32
        };
        // Half the ends among a few nodes: hubs, parallel edges, self-loops.
        let mut end = move || match next() % 2 {
            0 => next() % n.min(4),
            _ => next() % n,
        };
        (0..m).map(|_| (end(), end())).collect()
    }

    #[test]
    fn matches_are_the_definitions_for_every_pattern() {
        let stop = AtomicBool::new(false);
        for (n, m) in [(1, 0), (1, 3), (4, 12), (12, 40), (40, 90), (70, 3000)] {
            for seed in 1..4 {
                let edges = random(n, m, seed);
                let build = || {
                    let (s, d) = edges.iter().copied().unzip();
                    Topology::build(n as usize, s, d)
                };
                for topo in [build(), build().with_sorted_segments().compressed(None)] {
                    for i in 0..27 {
                        let steps = [STEPS[i % 3], STEPS[i / 3 % 3], STEPS[i / 9]];
                        let matches = TriangleMatches::build(&topo, steps);
                        let expected = by_definition(n as usize, &edges, steps);
                        assert_eq!(listed(&matches), expected, "{n} {m} {seed} {steps:?}");
                        let total = expected.iter().map(|m| u128::from(m.times)).sum::<u128>();
                        assert_eq!(
                            matches.count(&stop),
                            Some(total),
                            "{n} {m} {seed} {steps:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_count_can_pass_u64_and_can_be_stopped() {
        // 100,000 parallel edges each way round: 3 · 10^15 matches, and the
        // sums of larger products are held in 128 bits.
        let edges = |k: usize| {
            let s: Vec<u32> = (0..3 * k).map(|i| i as u32 % 3).collect();
            let d = s.iter().map(|x| (x + 1) % 3).collect();
            Topology::build(3, s, d)
        };
        let matches = TriangleMatches::build(&edges(100_000), [Step::Out; 3]);
        assert_eq!(
            matches.count(&AtomicBool::new(false)),
            Some(3 * 10u128.pow(15))
        );
        assert_eq!(matches.count(&AtomicBool::new(true)), None);
        assert_eq!(product([u32::MAX; 3]), u64::MAX);
    }
}
