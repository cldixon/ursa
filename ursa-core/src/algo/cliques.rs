//! The maximal cliques of a graph (URSA-187): the sets of nodes that are all
//! joined to each other and that no other node is joined to all of.
//!
//! This is Eppstein, Löffler and Strash's form of Bron and Kerbosch's search
//! ("Listing All Maximal Cliques in Sparse Graphs in Near-Optimal Time",
//! 2010). The nodes are taken in a degeneracy ordering, the order
//! [`super::core_number`] peels them in, so a node has at most `d` neighbours
//! after it, `d` the largest core number. Each node is the first of the
//! cliques found from it: the search below it extends the clique with the
//! neighbours after it (`P`) and rejects one that a neighbour before it (`X`)
//! could extend. Each step branches only on the nodes of `P` not joined to a
//! pivot, the node of `P` or `X` with the most neighbours in `P` (Tomita et
//! al. 2006). `O(d n 3^(d/3))` time; the number of maximal cliques is itself
//! that large at worst, so the search takes a cap on them.
//!
//! The search below a node sees at most `d` candidates, numbered for the
//! search, so a set of them is a bitmap, and so is each node's adjacency
//! to them.
//!
//! The graph is read as simple and undirected, as `triangle_count` reads it.
//! The cliques are sorted at the end, so their order is a property of the
//! graph alone, whatever the ordering and the thread count.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use super::kcore::peel;
use super::triangle::{undirected_view, Forward};
use crate::blocks::{for_each_task, Blocks};
use crate::parallel::*;
use crate::topology::{EdgeMask, Topology, UndirectedCsr};

/// Maximal cliques, each its members in the graph's node order
/// ([`Topology::original_id`]), the cliques in the lexicographic order of
/// those lists: by first member, then by second, and so on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cliques {
    /// Clique `i` is `members[offsets[i]..offsets[i + 1]]`.
    pub offsets: Vec<usize>,
    /// Dense node ids.
    pub members: Vec<u32>,
}

impl Cliques {
    /// How many cliques.
    pub fn len(&self) -> usize {
        self.offsets.len() - 1
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The members of clique `i`.
    pub fn clique(&self, i: usize) -> &[u32] {
        &self.members[self.offsets[i]..self.offsets[i + 1]]
    }
}

/// There are more maximal cliques than the search was allowed to find.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooManyCliques;

/// The maximal cliques of `topo` of at least `min_size` nodes, over the edges
/// `mask` keeps. `keeps` says whether a node is in the graph: a node with no
/// edge is a clique of one, but one left out is not.
///
/// An error if there are more than `max_cliques`, as soon as that is known.
pub fn maximal_cliques(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    keeps: impl Fn(u32) -> bool + Sync,
    min_size: usize,
    max_cliques: u64,
) -> Result<Cliques, TooManyCliques> {
    let view = undirected_view(topo, mask);
    let adj = view.get();
    let (_, order) = peel(adj);
    let mut rank1 = vec![0u32; order.len()];
    for (r, &v) in order.iter().enumerate() {
        rank1[v as usize] = r as u32 + 1;
    }
    let search = Search {
        topo,
        adj,
        later: Forward::oriented(adj, order, &rank1),
        rank1,
        min_size,
        max_cliques,
        found: AtomicU64::new(0),
    };
    let n = search.rank1.len();
    // One scratch per block being searched, so at most one per thread.
    let pool = std::sync::Mutex::new(Vec::<Scratch>::new());
    let parts: Vec<Found> = (0..n.div_ceil(BLOCK))
        .into_par_iter()
        .map(|b| {
            let mut scratch = pool.lock().unwrap().pop().unwrap_or_default();
            let mut found = Found::default();
            for r in b * BLOCK..((b + 1) * BLOCK).min(n) {
                if search.over() {
                    break;
                }
                if min_size > 1 || keeps(search.later.order[r]) {
                    search.from(r as u32, &mut scratch, &mut found);
                }
            }
            search.count(&mut found);
            found.members.shrink_to_fit();
            found.ends.shrink_to_fit();
            pool.lock().unwrap().push(scratch);
            found
        })
        .collect();
    if search.over() {
        return Err(TooManyCliques);
    }
    drop(search);
    drop(view);
    Ok(in_order(topo, parts))
}

/// How many first nodes, consecutive in the degeneracy ordering, one task
/// searches from.
const BLOCK: usize = 64;

/// How many cliques a task finds before it adds them to the shared count.
const COUNT_EVERY: u64 = 256;

/// The cliques one task found.
#[derive(Default)]
struct Found {
    /// Original node ids, ascending within a clique.
    members: Vec<u32>,
    /// Where each clique ends in `members`.
    ends: Vec<usize>,
    /// Those not in the shared count yet.
    uncounted: u64,
}

/// The working memory of one task.
#[derive(Default)]
struct Scratch {
    /// Per rank, its number among the candidates, from 1, or 0. All 0 between
    /// searches.
    pos: Vec<u32>,
    /// The candidates as `original id << 32 | rank`, ascending: number `i` is
    /// `names[i - 1]`.
    names: Vec<u64>,
    /// A bitmap over the candidates per local node: its neighbours among
    /// them. The candidates come first, by number, then the nodes of the
    /// first `X`. No candidate is number 0, whose bit and row stay empty.
    rows: Vec<u64>,
    /// Three bitmaps per level: `P`, the part of it still to branch on, and
    /// the clique so far but for its first node.
    sets: Vec<u64>,
    /// The `X` of every level, as local nodes, one after another.
    x: Vec<u32>,
    /// Where each level's `X` begins.
    x_start: Vec<usize>,
}

struct Search<'a> {
    topo: &'a Topology,
    adj: &'a UndirectedCsr,
    /// Each node's neighbours after it in the ordering, by rank.
    later: Forward,
    rank1: Vec<u32>,
    min_size: usize,
    max_cliques: u64,
    /// The cliques found by all tasks.
    found: AtomicU64,
}

/// The words of a bitmap over `p` candidates, numbered from 1.
fn words(p: usize) -> usize {
    p / 64 + 1
}

fn ones(set: &[u64]) -> impl Iterator<Item = usize> + '_ {
    set.iter().enumerate().flat_map(|(w, &bits)| {
        std::iter::successors((bits != 0).then_some(bits), |b| {
            let rest = b & (b - 1);
            (rest != 0).then_some(rest)
        })
        .map(move |b| w * 64 + b.trailing_zeros() as usize)
    })
}

fn size(set: &[u64]) -> usize {
    set.iter().map(|w| w.count_ones() as usize).sum()
}

fn has(set: &[u64], i: usize) -> bool {
    set[i / 64] >> (i % 64) & 1 == 1
}

fn shared(a: &[u64], b: &[u64]) -> usize {
    a.iter()
        .zip(b)
        .map(|(a, b)| (a & b).count_ones() as usize)
        .sum()
}

impl Search<'_> {
    /// Whether more cliques than the cap were found.
    fn over(&self) -> bool {
        self.found.load(Relaxed) > self.max_cliques
    }

    fn count(&self, found: &mut Found) {
        self.found
            .fetch_add(std::mem::take(&mut found.uncounted), Relaxed);
    }

    /// Records the clique of the node of rank `first` and the candidates in
    /// `clique`: whether that makes more than the cap.
    fn emit(&self, first: u32, names: &[u64], clique: &[u64], found: &mut Found) -> bool {
        let first = self.original(first);
        let mut before = true;
        for i in ones(clique) {
            let name = (names[i - 1] >> 32) as u32;
            if before && name > first {
                found.members.push(first);
                before = false;
            }
            found.members.push(name);
        }
        if before {
            found.members.push(first);
        }
        found.ends.push(found.members.len());
        found.uncounted += 1;
        if found.uncounted == COUNT_EVERY {
            self.count(found);
            return self.over();
        }
        false
    }

    fn original(&self, rank: u32) -> u32 {
        self.topo.original_id(self.later.order[rank as usize])
    }

    /// Finds the maximal cliques whose first node in the ordering is the one
    /// of rank `first`.
    fn from(&self, first: u32, scratch: &mut Scratch, found: &mut Found) {
        let candidates = self.later.list(first);
        let p = candidates.len();
        if p + 1 < self.min_size {
            return;
        }
        let neighbors = self.adj.neighbors(self.later.order[first as usize]);
        if p == 0 {
            // A neighbour before it extends the clique of the node alone.
            if neighbors.is_empty() {
                self.emit(first, &[], &[], found);
            }
            return;
        }
        scratch.pos.resize(self.rank1.len(), 0);
        if self.prepare(first, candidates, neighbors, scratch) {
            // The bitmaps of most searches are a word or two long.
            match words(p) {
                1 => self.search::<1>(first, p, scratch, found),
                2 => self.search::<2>(first, p, scratch, found),
                _ => self.search::<0>(first, p, scratch, found),
            }
        }
        for &c in candidates {
            scratch.pos[c as usize] = 0;
        }
    }

    /// Numbers the `candidates` and fills in the names, the rows and the first
    /// `X` of the search from `first`: false if it would find nothing.
    fn prepare(
        &self,
        first: u32,
        candidates: &[u32],
        neighbors: &[u32],
        scratch: &mut Scratch,
    ) -> bool {
        let Scratch {
            pos,
            names,
            rows,
            x,
            ..
        } = scratch;
        let p = candidates.len();
        let words = words(p);
        names.clear();
        names
            .extend((candidates.iter()).map(|&c| u64::from(self.original(c)) << 32 | u64::from(c)));
        names.sort_unstable();
        for (i, &name) in names.iter().enumerate() {
            pos[name as u32 as usize] = i as u32 + 1;
        }
        // The candidates after rank `r` that it is joined to, into `row`: how
        // many. Every other node sets bit 0, so there is no branch on which
        // are candidates, which could not be foreseen.
        let last = candidates[p - 1];
        let joined = |r: u32, row: &mut [u64]| {
            let mut list = self.later.list(r);
            if list.len() > 64 {
                list = &list[list.partition_point(|&w| w <= first)..];
                list = &list[..list.partition_point(|&w| w <= last)];
            }
            if let [row] = row {
                *row = list.iter().fold(0, |row, &w| row | 1 << pos[w as usize]) & !1;
            } else {
                for &w in list {
                    let j = pos[w as usize] as usize;
                    row[j / 64] |= 1 << (j % 64);
                }
                row[0] &= !1;
            }
            size(row)
        };
        rows.clear();
        rows.resize((p + 1) * words, 0);
        let mut pairs = 0;
        for (row, &name) in rows[words..].chunks_exact_mut(words).zip(names.iter()) {
            pairs += joined(name as u32, row);
        }
        // A clique of three has a joined pair of candidates.
        if pairs == 0 && self.min_size > 2 {
            return false;
        }
        for i in 1..=p {
            for w in 0..words {
                let mut bits = rows[i * words + w];
                while bits != 0 {
                    let j = w * 64 + bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    rows[j * words + i / 64] |= 1 << (i % 64);
                }
            }
        }
        // The nodes before `first`: a candidate one is joined to comes after
        // it, so is in its list. One joined to fewer candidates than the least
        // clique has can extend no clique here, and one joined to all of them
        // extends every one.
        let least = self.min_size.saturating_sub(1).max(1);
        for &v in neighbors {
            let r = self.rank1[v as usize] - 1;
            // Its list has `first` too.
            if r > first || self.later.list(r).len() <= least {
                continue;
            }
            let start = rows.len();
            rows.resize(start + words, 0);
            let joined = joined(r, &mut rows[start..]);
            if joined == p {
                return false;
            }
            if joined < least {
                rows.truncate(start);
            }
        }
        x.clear();
        x.extend(p as u32 + 1..(rows.len() / words) as u32);
        true
    }

    /// The search from `first` over its `p` candidates, as [`Search::prepare`]
    /// left them. `W` is the words of a bitmap, or 0 for any number.
    fn search<const W: usize>(
        &self,
        first: u32,
        p: usize,
        scratch: &mut Scratch,
        found: &mut Found,
    ) {
        let words = if W > 0 { W } else { words(p) };
        let Scratch {
            names,
            rows,
            sets,
            x,
            x_start,
            ..
        } = scratch;
        let row = |i: usize| &rows[i * words..][..words];
        x_start.clear();
        x_start.push(0);
        sets.clear();
        sets.resize(3 * words, 0);
        for i in 1..=p {
            sets[i / 64] |= 1 << (i % 64);
        }
        if !branches(sets, x, 0, &row, words) {
            // Every candidate is joined to every other.
            if x.is_empty() && p + 1 >= self.min_size {
                self.emit(first, names, &sets[2 * words..], found);
            }
            return;
        }
        // An explicit stack, a level per branch taken.
        while let Some(&from) = x_start.last() {
            let level = (x_start.len() - 1) * 3 * words;
            let next = level + 3 * words;
            let Some(v) = ones(&sets[level + words..][..words]).next() else {
                // Every branch taken: up a level.
                sets.truncate(level);
                x.truncate(from);
                x_start.pop();
                continue;
            };
            // The cliques with `v`, and then none: `v` goes from P to X.
            let bit = 1u64 << (v % 64);
            sets[level + words + v / 64] &= !bit;
            sets[level + v / 64] &= !bit;
            let end = x.len();
            x.push(v as u32);
            sets.resize(next + 3 * words, 0);
            let (mut left, mut members) = (0, 1);
            for w in 0..words {
                let p = sets[level + w] & row(v)[w];
                let mut clique = sets[level + 2 * words + w];
                if w == v / 64 {
                    clique |= bit;
                }
                sets[next + w] = p;
                sets[next + 2 * words + w] = clique;
                left += p.count_ones() as usize;
                members += clique.count_ones() as usize;
            }
            let mut maximal = members + left >= self.min_size;
            let mut open = false;
            if maximal && left == 0 {
                maximal = !x[from..end].iter().any(|&u| has(row(u as usize), v));
            } else if maximal {
                // The nodes of X that could still extend a clique found here:
                // those joined to `v` and to as many of P as it must take. One
                // joined to all of P extends every one.
                let least = self.min_size.saturating_sub(members).max(1);
                for i in from..end {
                    let of_u = row(x[i] as usize);
                    if !has(of_u, v) {
                        continue;
                    }
                    let joined = shared(of_u, &sets[next..][..words]);
                    if joined == left {
                        maximal = false;
                        break;
                    }
                    if joined >= least {
                        x.push(x[i]);
                    }
                }
                if maximal {
                    open = branches(&mut sets[next..], x, end + 1, &row, words);
                    maximal = x.len() == end + 1;
                }
            }
            if open {
                x_start.push(end + 1);
                continue;
            }
            if maximal && self.emit(first, names, &sets[next + 2 * words..], found) {
                return;
            }
            sets.truncate(next);
            x.truncate(end + 1);
        }
    }
}

/// Prepares a level: from its `P`, not empty, its clique so far, the first and
/// the last of the bitmaps `sets`, and its `X`, `x[from..]`, fills in the
/// branches, `P` without the neighbours of the pivot.
///
/// The nodes of `P` joined to all the others are in every clique found here,
/// so they go from `P` to the clique first, and the nodes of `X` not joined to
/// them go. If that leaves `P` empty there are no branches: false, and the
/// clique is maximal if `X` is left empty too.
#[inline]
fn branches<'r>(
    sets: &mut [u64],
    x: &mut Vec<u32>,
    from: usize,
    row: &impl Fn(usize) -> &'r [u64],
    words: usize,
) -> bool {
    let (p, rest) = sets.split_at_mut(words);
    let (branch, clique) = rest.split_at_mut(words);
    let left = size(p);
    let (mut pivot, mut most) = (None, 0);
    let mut in_all = 0;
    branch.fill(0);
    for u in ones(p) {
        let joined = shared(p, row(u));
        if joined + 1 == left {
            branch[u / 64] |= 1 << (u % 64);
            in_all += 1;
        } else if pivot.is_none() || joined > most {
            (pivot, most) = (Some(u), joined);
        }
    }
    if in_all > 0 {
        for ((p, clique), all) in p.iter_mut().zip(clique).zip(branch.iter()) {
            *p &= !all;
            *clique |= all;
        }
        let mut kept = from;
        for i in from..x.len() {
            if shared(row(x[i] as usize), branch) == in_all {
                x[kept] = x[i];
                kept += 1;
            }
        }
        x.truncate(kept);
        most -= in_all.min(most);
    }
    let Some(mut pivot) = pivot else {
        return false;
    };
    for &u in &x[from..] {
        let joined = shared(p, row(u as usize));
        if joined > most {
            (pivot, most) = (u as usize, joined);
        }
    }
    for ((b, p), n) in branch.iter_mut().zip(p.iter()).zip(row(pivot)) {
        *b = p & !n;
    }
    true
}

/// The cliques of all tasks in the order of [`Cliques`].
fn in_order(topo: &Topology, parts: Vec<Found>) -> Cliques {
    /// Where a clique is, under its first two members, which settle most
    /// comparisons.
    #[derive(Clone, Copy)]
    struct Place {
        key: u64,
        part: u32,
        len: u32,
        start: usize,
    }
    let mut order: Vec<Place> = Vec::with_capacity(parts.iter().map(|f| f.ends.len()).sum());
    for (i, part) in parts.iter().enumerate() {
        let mut start = 0;
        for &end in &part.ends {
            let second = if end - start > 1 {
                part.members[start + 1]
            } else {
                0
            };
            order.push(Place {
                key: u64::from(part.members[start]) << 32 | u64::from(second),
                part: i as u32,
                len: (end - start) as u32,
                start,
            });
            start = end;
        }
    }
    let of = |c: &Place| &parts[c.part as usize].members[c.start..][..c.len as usize];
    // No two cliques are equal, so an unstable sort gives one order.
    let by = |a: &Place, b: &Place| a.key.cmp(&b.key).then_with(|| of(a).cmp(of(b)));
    #[cfg(feature = "rayon")]
    order.par_sort_unstable_by(by);
    #[cfg(not(feature = "rayon"))]
    order.sort_unstable_by(by);

    let mut offsets = Vec::with_capacity(order.len() + 1);
    let mut end = 0usize;
    offsets.push(end);
    for c in &order {
        end += c.len as usize;
        offsets.push(end);
    }
    let mut members = vec![0u32; end];
    let mut pieces = Vec::new();
    let mut rest = &mut members[..];
    for block in Blocks::new(order.len(), |i| offsets[i] as u64).ranges() {
        let (piece, tail) = rest.split_at_mut(offsets[block.end] - offsets[block.start]);
        pieces.push((block, piece));
        rest = tail;
    }
    for_each_task(pieces, |(block, piece)| {
        let from = order[block].iter().flat_map(of);
        for (to, &o) in piece.iter_mut().zip(from) {
            *to = topo.node_of_original(o);
        }
    });
    Cliques { offsets, members }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: u64 = u64::MAX;

    fn lists(c: &Cliques) -> Vec<Vec<u32>> {
        (0..c.len()).map(|i| c.clique(i).to_vec()).collect()
    }

    /// Bron and Kerbosch's search as they first gave it, with no pivot and no
    /// ordering.
    fn plain(
        adj: &UndirectedCsr,
        r: &mut Vec<u32>,
        mut p: Vec<u32>,
        mut x: Vec<u32>,
        out: &mut Vec<Vec<u32>>,
    ) {
        if p.is_empty() && x.is_empty() {
            let mut c = r.clone();
            c.sort_unstable();
            out.push(c);
        }
        while let Some(v) = p.pop() {
            let near = |s: &[u32]| -> Vec<u32> {
                s.iter()
                    .copied()
                    .filter(|w| adj.neighbors(v).binary_search(w).is_ok())
                    .collect()
            };
            r.push(v);
            plain(adj, r, near(&p), near(&x), out);
            r.pop();
            x.push(v);
        }
    }

    fn reference(t: &Topology, mask: Option<&EdgeMask>, min: usize) -> Vec<Vec<u32>> {
        let view = undirected_view(t, mask);
        let mut out = Vec::new();
        let every = (0..t.n_nodes() as u32).collect();
        plain(view.get(), &mut vec![], every, vec![], &mut out);
        out.retain(|c| !c.is_empty() && c.len() >= min);
        out.sort_unstable();
        out
    }

    #[test]
    fn are_the_plain_searchs_on_random_multigraphs() {
        for (t, mask) in crate::topology::tests::undirected_cases() {
            if t.n_nodes() > 1000 {
                continue;
            }
            for mask in [None, Some(&mask)] {
                for min in [1, 2, 3, 4] {
                    let got = maximal_cliques(&t, mask, |_| true, min, ALL).unwrap();
                    let want = reference(&t, mask, min);
                    assert_eq!(lists(&got), want, "{} nodes, min {min}", t.n_nodes());
                }
            }
        }
    }

    #[test]
    fn are_the_plain_searchs_on_dense_graphs() {
        for (n, skip) in [(14u32, 2), (20, 3), (24, 5)] {
            let (mut src, mut dst) = (Vec::new(), Vec::new());
            for a in 0..n {
                for b in a + 1..n {
                    if (a * a * 7 + b * 11 + a * b) % skip != 0 {
                        src.push(a);
                        dst.push(b);
                    }
                }
            }
            let t = Topology::build(n as usize, src, dst);
            let got = maximal_cliques(&t, None, |_| true, 1, ALL).unwrap();
            assert_eq!(lists(&got), reference(&t, None, 1), "{n} nodes");
        }
    }

    /// 90 nodes all joined but for ten separate pairs: a clique takes one of
    /// each pair and every other node. More than 64 candidates, so the bitmaps
    /// are more than one word, and the searches are deep.
    #[test]
    fn large_cliques() {
        let (mut src, mut dst) = (Vec::new(), Vec::new());
        for a in 0..90u32 {
            for b in a + 1..90 {
                if a % 9 != 0 || b != a + 1 {
                    src.push(a);
                    dst.push(b);
                }
            }
        }
        let t = Topology::build(90, src, dst);
        let got = lists(&maximal_cliques(&t, None, |_| true, 3, ALL).unwrap());
        let mut want: Vec<Vec<u32>> = (0..1024u32)
            .map(|pick| {
                let left_out = |v: u32| v % 9 < 2 && (pick >> (v / 9) & 1) == v % 9;
                (0..90).filter(|&v| !left_out(v)).collect()
            })
            .collect();
        want.sort_unstable();
        assert_eq!(got, want);
    }

    /// The cliques of a graph whose nodes were renumbered are the same, in the
    /// same order, by their original ids.
    #[test]
    fn a_relabelled_graph_gives_the_original_order() {
        let (mut src, mut dst) = (Vec::new(), Vec::new());
        for a in 0..80u32 {
            for b in a + 1..80 {
                if (a * 7 + b * 5) % 4 != 1 || b == a + 1 {
                    src.push(a);
                    dst.push(b);
                }
            }
        }
        let plain = Topology::build(80, src.clone(), dst.clone());
        let original = (0..80).map(|v| (v * 37 + 11) % 80).collect();
        let moved = Topology::build_relabelled(80, src, dst, original);
        let want = maximal_cliques(&plain, None, |_| true, 3, ALL).unwrap();
        let got = maximal_cliques(&moved, None, |_| true, 3, ALL).unwrap();
        assert!(want.len() > 1);
        assert_eq!(got.offsets, want.offsets);
        let got: Vec<u32> = got.members.iter().map(|&v| moved.original_id(v)).collect();
        assert_eq!(got, want.members);
    }

    #[test]
    fn the_cap_is_exact() {
        // Moon and Moser's graph: 3^5 maximal cliques of 5 nodes.
        let (mut src, mut dst) = (Vec::new(), Vec::new());
        for a in 0..15u32 {
            for b in a + 1..15 {
                if a / 3 != b / 3 {
                    src.push(a);
                    dst.push(b);
                }
            }
        }
        let t = Topology::build(15, src, dst);
        let run = |min, max| maximal_cliques(&t, None, |_| true, min, max).map(|c| c.len());
        assert_eq!(run(3, 243), Ok(243));
        assert_eq!(run(3, 242), Err(TooManyCliques));
        assert_eq!(run(6, 1), Ok(0));
    }

    #[test]
    fn nodes_alone() {
        // 0-1, a self-loop on 2, 3 alone, 4 left out.
        let t = Topology::build(5, vec![0, 2], vec![1, 2]);
        let run = |min| lists(&maximal_cliques(&t, None, |v| v != 4, min, ALL).unwrap());
        assert_eq!(run(1), [vec![0, 1], vec![2], vec![3]]);
        assert_eq!(run(2), [vec![0, 1]]);
        let none = Topology::build(0, vec![], vec![]);
        let none = maximal_cliques(&none, None, |_| true, 1, ALL).unwrap();
        assert!(none.is_empty());
    }

    #[cfg(feature = "rayon")]
    #[test]
    fn the_same_on_any_thread_count() {
        for (t, _) in crate::topology::tests::undirected_cases() {
            let run = |threads| {
                rayon::ThreadPoolBuilder::new()
                    .num_threads(threads)
                    .build()
                    .unwrap()
                    .install(|| maximal_cliques(&t, None, |_| true, 2, ALL).unwrap())
            };
            assert_eq!(run(1), run(4));
        }
    }
}
