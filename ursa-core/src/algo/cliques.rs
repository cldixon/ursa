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
//! The search below a node sees at most `d` candidates, numbered from 0 for
//! the search, so a set of them is a bitmap, and so is each node's adjacency
//! to them.
//!
//! The graph is read as simple and undirected, as `triangle_count` reads it.
//! The cliques are sorted at the end, so their order is a property of the
//! graph alone, whatever the ordering and the thread count.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use super::kcore::peel;
use super::triangle::{undirected_view, Forward};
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
    /// Per rank, its number among the candidates plus one, or 0. All 0
    /// between searches.
    pos: Vec<u32>,
    /// A bitmap over the candidates per local node: its neighbours among
    /// them. The candidates come first, then the nodes of the first `X`.
    rows: Vec<u64>,
    /// Two bitmaps per level: `P`, and the part of it still to branch on.
    sets: Vec<u64>,
    /// The `X` of every level, as local nodes, one after another.
    x: Vec<u32>,
    /// Where each level's `X` begins.
    x_start: Vec<usize>,
    /// The clique so far, as candidates: a level has one more than the last.
    clique: Vec<u32>,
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

impl Search<'_> {
    /// Whether more cliques than the cap were found.
    fn over(&self) -> bool {
        self.found.load(Relaxed) > self.max_cliques
    }

    fn count(&self, found: &mut Found) {
        self.found
            .fetch_add(std::mem::take(&mut found.uncounted), Relaxed);
    }

    /// Records the clique of the node of rank `first` and the `candidates`
    /// numbered in `clique`.
    fn emit(&self, first: u32, candidates: &[u32], clique: &[u32], found: &mut Found) {
        let start = found.members.len();
        let original = |r: u32| self.topo.original_id(self.later.order[r as usize]);
        found.members.push(original(first));
        found
            .members
            .extend(clique.iter().map(|&i| original(candidates[i as usize])));
        found.members[start..].sort_unstable();
        found.ends.push(found.members.len());
        found.uncounted += 1;
        if found.uncounted == COUNT_EVERY {
            self.count(found);
        }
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
                self.emit(first, candidates, &[], found);
            }
            return;
        }
        let words = p.div_ceil(64);
        let Scratch {
            pos,
            rows,
            sets,
            x,
            x_start,
            clique,
        } = scratch;
        pos.resize(self.rank1.len(), 0);
        for (i, &c) in candidates.iter().enumerate() {
            pos[c as usize] = i as u32 + 1;
        }
        rows.clear();
        rows.resize(p * words, 0);
        for (i, &c) in candidates.iter().enumerate() {
            for &w in self.later.list(c) {
                if pos[w as usize] != 0 {
                    let j = pos[w as usize] as usize - 1;
                    rows[i * words + j / 64] |= 1 << (j % 64);
                    rows[j * words + i / 64] |= 1 << (i % 64);
                }
            }
        }
        // The nodes before `first`: a candidate one is joined to comes after
        // it, so is in its list. One joined to no candidate can extend no
        // clique here, and one joined to all of them extends every one.
        let mut extends_all = false;
        for &v in neighbors {
            let r = self.rank1[v as usize] - 1;
            if r > first {
                continue;
            }
            let start = rows.len();
            rows.resize(start + words, 0);
            let mut joined = 0;
            for &w in self.later.list(r) {
                if pos[w as usize] != 0 {
                    let j = pos[w as usize] as usize - 1;
                    rows[start + j / 64] |= 1 << (j % 64);
                    joined += 1;
                }
            }
            if joined == 0 {
                rows.truncate(start);
            }
            if joined == p {
                extends_all = true;
                break;
            }
        }
        for &c in candidates {
            pos[c as usize] = 0;
        }
        if extends_all {
            return;
        }
        let row = |i: usize| &rows[i * words..(i + 1) * words];

        x.clear();
        x.extend(p as u32..(rows.len() / words) as u32);
        x_start.clear();
        x_start.push(0);
        clique.clear();
        sets.clear();
        sets.resize(2 * words, 0);
        for i in 0..p {
            sets[i / 64] |= 1 << (i % 64);
        }
        branches(sets, x, &row, words);
        // An explicit stack: a level per member of the clique.
        while let Some(&from) = x_start.last() {
            let level = (x_start.len() - 1) * 2 * words;
            let Some(v) = ones(&sets[level + words..]).next() else {
                // Every branch taken: up a level.
                sets.truncate(level);
                x.truncate(from);
                x_start.pop();
                clique.pop();
                continue;
            };
            // The cliques with `v`, and then none: `v` goes from P to X.
            let bit = 1u64 << (v % 64);
            sets[level + words + v / 64] &= !bit;
            sets[level + v / 64] &= !bit;
            clique.push(v as u32);
            let next = sets.len();
            for w in 0..words {
                sets.push(sets[level + w] & row(v)[w]);
            }
            let left = size(&sets[next..]);
            let end = x.len();
            x.push(v as u32);
            let next_x = end + 1;
            for i in from..end {
                if has(row(x[i] as usize), v) {
                    x.push(x[i]);
                }
            }
            // The first of the clique is not in `clique`.
            if left > 0 && clique.len() + 1 + left >= self.min_size {
                sets.resize(next + 2 * words, 0);
                x_start.push(next_x);
                branches(&mut sets[next..], &x[next_x..], &row, words);
                continue;
            }
            if left == 0 && x.len() == next_x && clique.len() + 1 >= self.min_size {
                self.emit(first, candidates, clique, found);
                if self.over() {
                    return;
                }
            }
            sets.truncate(next);
            x.truncate(next_x);
            clique.pop();
        }
    }
}

/// Fills in the branches of a level, `sets[words..]`, from its `P`,
/// `sets[..words]`: `P` without the neighbours of the pivot.
fn branches<'r>(sets: &mut [u64], x: &[u32], row: &impl Fn(usize) -> &'r [u64], words: usize) {
    let (p, branch) = sets.split_at_mut(words);
    let all = size(p);
    let (mut pivot, mut most) = (None, 0);
    for u in x.iter().map(|&u| u as usize).chain(ones(p)) {
        let joined = p
            .iter()
            .zip(row(u))
            .map(|(a, b)| (a & b).count_ones() as usize)
            .sum();
        if pivot.is_none() || joined > most {
            (pivot, most) = (Some(u), joined);
            if most == all {
                break;
            }
        }
    }
    let pivot = row(pivot.expect("P is not empty"));
    for ((b, p), n) in branch.iter_mut().zip(p.iter()).zip(pivot) {
        *b = p & !n;
    }
}

/// The cliques of all tasks in the order of [`Cliques`].
fn in_order(topo: &Topology, parts: Vec<Found>) -> Cliques {
    let total = parts.iter().map(|f| f.members.len()).sum();
    let mut members: Vec<u32> = Vec::with_capacity(total);
    // Each clique under its first two members, which settle most comparisons.
    let mut order: Vec<(u64, usize, usize)> = Vec::new();
    for part in parts {
        let base = members.len();
        members.extend_from_slice(&part.members);
        let mut start = base;
        for end in part.ends {
            let end = base + end;
            let second = if end - start > 1 {
                members[start + 1]
            } else {
                0
            };
            let key = u64::from(members[start]) << 32 | u64::from(second);
            order.push((key, start, end));
            start = end;
        }
    }
    // No two cliques are equal, so an unstable sort gives one order.
    let by = |a: &(u64, usize, usize), b: &(u64, usize, usize)| {
        a.0.cmp(&b.0)
            .then_with(|| members[a.1..a.2].cmp(&members[b.1..b.2]))
    };
    #[cfg(feature = "rayon")]
    order.par_sort_unstable_by(by);
    #[cfg(not(feature = "rayon"))]
    order.sort_unstable_by(by);

    let mut out = Cliques {
        offsets: Vec::with_capacity(order.len() + 1),
        members: Vec::with_capacity(total),
    };
    out.offsets.push(0);
    for (_, start, end) in order {
        let dense = members[start..end].iter();
        out.members.extend(dense.map(|&o| topo.node_of_original(o)));
        out.offsets.push(out.members.len());
    }
    out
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
