//! Degree-preserving randomization by double edge swaps (URSA-194), the null
//! model behind "is this more than the degrees alone would give?".

use super::generate::{room, OutOfMemory};
use super::rng::SplitMix64;
use super::triangle::undirected_view;
use crate::parallel::*;
use crate::prefetch::prefetch;
use crate::topology::{EdgeMask, Topology};

/// Attempted swaps per edge when a call does not say: python-igraph's
/// `Graph.rewire`, 10 times the number of edges.
const SWAPS_PER_EDGE: u64 = 10;

/// The simple graph of `topo`'s edges with its ends swapped at random: edges
/// as sources and destinations.
///
/// `directed`, the edges are the distinct `u -> v`, and every node keeps its
/// out-degree and its in-degree; otherwise the distinct pairs, and every node
/// keeps its number of neighbours. Self-loops are left out either way.
///
/// `swaps` attempts are made. Each picks two edges `a - b` and `c - d` and
/// makes them `a - d` and `c - b` (undirected, the second edge is first turned
/// round with chance 1/2), unless that would make a self-loop or an edge there
/// is already. A refused swap still counts: leaving the graph as it is that
/// often is what makes every graph the swaps reach equally likely in the end.
pub fn rewire(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    directed: bool,
    swaps: Option<u64>,
    seed: u64,
) -> Result<(Vec<u32>, Vec<u32>), OutOfMemory> {
    let edges_as = match directed {
        true => RewireEdges::Directed,
        false => RewireEdges::Undirected,
    };
    rewire_copies(topo, mask, edges_as, swaps, 1, seed)
}

/// What [`rewire_copies`] takes an edge for, and what a swap keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RewireEdges {
    /// `a -> b`: every node keeps its out-degree and its in-degree.
    Directed,
    /// `a - b`: every node keeps its number of neighbours.
    Undirected,
    /// `a -> b`, and two nodes with an edge each way keep both: such pairs
    /// stay where they are, only the other edges are swapped, and a swap that
    /// would join two nodes already joined either way is refused, so none is
    /// made. Every node keeps its number of such pairs too.
    KeepReciprocal,
}

/// `copies` graphs as [`rewire`] makes them, one after another, each with as
/// many edges as the first: copy `i`, from 0, is the one `seed + i` gives.
///
/// The copies are made in parallel, each on one thread. The default number of
/// attempts is 10 for each edge that can be swapped.
pub fn rewire_copies(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    edges_as: RewireEdges,
    swaps: Option<u64>,
    copies: u32,
    seed: u64,
) -> Result<(Vec<u32>, Vec<u32>), OutOfMemory> {
    let mut ends = match edges_as {
        RewireEdges::Undirected => undirected_edges(topo, mask),
        _ => directed_edges(topo, mask),
    };
    let movable = match edges_as {
        RewireEdges::KeepReciprocal => reciprocal_last(&mut ends, topo.n_nodes()),
        _ => ends.len(),
    };
    let edges = match movable {
        // Nothing to swap, so nothing to look up.
        0 | 1 => KeySet::with_room(0)?,
        _ => key_set(&ends, movable, edges_as)?,
    };
    if copies == 1 {
        swap_ends(&mut ends, movable, edges, edges_as, swaps, seed);
        return Ok(ends.into_iter().unzip());
    }
    let len = ends.len();
    let total = (len as u64).saturating_mul(u64::from(copies));
    let (mut src, mut dst) = (room(total)?, room(total)?);
    if len == 0 {
        return Ok((src, dst));
    }
    src.resize(total as usize, 0);
    dst.resize(total as usize, 0);
    src.par_chunks_mut(len)
        .zip(dst.par_chunks_mut(len))
        .enumerate()
        .map(|(i, (src, dst))| {
            let mut own = room(len as u64)?;
            own.extend_from_slice(&ends);
            let seed = seed.wrapping_add(i as u64);
            swap_ends(&mut own, movable, edges.copy()?, edges_as, swaps, seed);
            for ((s, d), (a, b)) in src.iter_mut().zip(dst).zip(own) {
                (*s, *d) = (a, b);
            }
            Ok(())
        })
        .collect::<Result<Vec<()>, OutOfMemory>>()?;
    Ok((src, dst))
}

/// The key two ends have in the set of the edges there are: one for each
/// order where they are directed, and one for the pair where they are not, or
/// where no pair may be joined both ways by a swap.
fn key(edges_as: RewireEdges, a: u32, b: u32) -> u64 {
    let (a, b) = match edges_as {
        RewireEdges::Directed => (a, b),
        _ => (a.min(b), a.max(b)),
    };
    u64::from(a) << 32 | u64::from(b)
}

/// The set of the edges `ends`, of which those from `movable` on are the
/// reciprocated ones: two for a pair.
fn key_set(
    ends: &[(u32, u32)],
    movable: usize,
    edges_as: RewireEdges,
) -> Result<KeySet, OutOfMemory> {
    let mut edges = KeySet::with_room(ends.len() as u64)?;
    for (i, &(a, b)) in ends.iter().enumerate() {
        if let Some(&(a, b)) = ends.get(i + SOON) {
            edges.prefetch(key(edges_as, a, b));
        }
        if i < movable || a < b {
            edges.insert(key(edges_as, a, b));
        }
    }
    Ok(edges)
}

/// Puts the edges `u -> v` of `ends`, sorted, for which there is a `v -> u`
/// after the others, both in the order they had, and says how many the others
/// are.
fn reciprocal_last(ends: &mut Vec<(u32, u32)>, n: usize) -> usize {
    let mut start = vec![0usize; n + 1];
    for &(u, _) in ends.iter() {
        start[u as usize + 1] += 1;
    }
    for u in 0..n {
        start[u + 1] += start[u];
    }
    let both = |&(u, v): &(u32, u32)| {
        let from_v = &ends[start[v as usize]..start[v as usize + 1]];
        from_v.binary_search(&(v, u)).is_ok()
    };
    let marks: Vec<bool> = ends.par_iter().map(both).collect();
    let part = |mutual: bool| {
        let marked = ends.iter().zip(&marks);
        marked.filter(move |(_, m)| **m == mutual).map(|(e, _)| *e)
    };
    let mut parted: Vec<_> = part(false).collect();
    let movable = parted.len();
    parted.extend(part(true));
    *ends = parted;
    movable
}

/// Makes the attempts [`rewire`] describes on the first `movable` of `ends`,
/// `edges` being the set of them all.
fn swap_ends(
    ends: &mut [(u32, u32)],
    movable: usize,
    mut edges: KeySet,
    edges_as: RewireEdges,
    swaps: Option<u64>,
    seed: u64,
) {
    let n = movable as u64;
    if n < 2 {
        return;
    }
    let key = |a: u32, b: u32| key(edges_as, a, b);
    let turns = edges_as == RewireEdges::Undirected;
    let mut rng = SplitMix64::stream(seed, 0);
    // Which edges an attempt picks does not depend on the ones before it, so
    // the next ones are drawn ahead of time, and what they will read, all of it
    // at random places, is on its way when they come to be made. Only the
    // results of the attempts in between can change which places those are,
    // and then a read is slower, no more.
    let mut draw = || {
        let (i, j) = (rng.below_u64(n) as usize, rng.below_u64(n) as usize);
        let turn = turns && rng.next_u64() >> 63 == 1;
        (i, j, turn)
    };
    let picked = |ends: &[(u32, u32)], (i, j, turn): (usize, usize, bool)| {
        let (c, d) = ends[j];
        (ends[i], if turn { (d, c) } else { (c, d) })
    };
    let swaps = swaps.unwrap_or(n * SWAPS_PER_EDGE);
    let mut drawn = [(0, 0, false); LATER];
    for swap in 0..swaps.saturating_add(LATER as u64) {
        // The attempt whose turn it is was drawn `LATER` steps ago.
        let at = (swap % LATER as u64) as usize;
        let now = drawn[at];
        if swap < swaps {
            let next = draw();
            prefetch(ends, next.0);
            prefetch(ends, next.1);
            drawn[at] = next;
        }
        let soon = drawn[(at + SOON) % LATER];
        let ((a, b), (c, d)) = picked(ends, soon);
        if a != d && c != b {
            for key in [key(a, d), key(c, b), key(a, b), key(c, d)] {
                edges.prefetch(key);
            }
        }
        if swap < LATER as u64 {
            continue;
        }
        let (i, j, _) = now;
        let ((a, b), (c, d)) = picked(ends, now);
        // Swapping an edge with itself, or two that share an end, would make
        // an edge there is already or a self-loop, so it is refused here too.
        if a == d || c == b || edges.contains(key(a, d)) || edges.contains(key(c, b)) {
            continue;
        }
        edges.remove(key(a, b));
        edges.remove(key(c, d));
        edges.insert(key(a, d));
        edges.insert(key(c, b));
        ends[i] = (a, d);
        ends[j] = (c, b);
    }
}

/// How many attempts ahead one is drawn and its edges asked for, and how many
/// ahead those are read to ask for the places they have in the set.
const LATER: usize = 32;
const SOON: usize = 6;

/// The distinct edges `u -> v`, `u != v`, by source then target.
fn directed_edges(topo: &Topology, mask: Option<&EdgeMask>) -> Vec<(u32, u32)> {
    let mut edges = Vec::new();
    let mut targets = Vec::new();
    for u in 0..topo.n_nodes() as u32 {
        targets.clear();
        topo.out().for_each_neighbor_row(u, |v, e| {
            if v != u && mask.is_none_or(|m| m.keep(e)) {
                targets.push(v);
            }
        });
        targets.sort_unstable();
        targets.dedup();
        edges.extend(targets.iter().map(|&v| (u, v)));
    }
    edges
}

/// The pairs `u < v` joined either way, by `u` then `v`.
fn undirected_edges(topo: &Topology, mask: Option<&EdgeMask>) -> Vec<(u32, u32)> {
    let view = undirected_view(topo, mask);
    let adj = view.get();
    let mut edges = Vec::with_capacity(adj.targets.len() / 2);
    for u in 0..topo.n_nodes() as u32 {
        let above = adj.neighbors(u).iter().filter(|v| **v > u);
        edges.extend(above.map(|&v| (u, v)));
    }
    edges
}

/// A set of edges that takes and gives up members: a hash table of buckets of a
/// cache line each, at most four sevenths full on average. No edge is
/// `u64::MAX`, which joins one node to itself.
///
/// Where in a bucket a key is, or whether it is there at all, is found with no
/// branch on it: it is as good as random, and would be foretold wrongly about
/// every time.
struct KeySet {
    buckets: Vec<Bucket>,
    shift: u32,
}

/// Up to [`KEYS`] keys, the other places `EMPTY`; and last, how many keys found
/// this bucket full on the way to the one that holds them: while there are any,
/// a search goes on to the next.
#[derive(Clone, Copy)]
#[repr(align(64))]
struct Bucket([u64; KEYS + 1]);

const KEYS: usize = 7;
const EMPTY: u64 = u64::MAX;

impl Bucket {
    /// The places that hold `key`, a bit each.
    fn holding(&self, key: u64) -> u32 {
        let places = self.0[..KEYS].iter().enumerate();
        places.fold(0, |found, (i, &k)| found | u32::from(k == key) << i)
    }
}

impl KeySet {
    fn with_room(n: u64) -> Result<Self, OutOfMemory> {
        let len = (n.div_ceil(4)).next_power_of_two().max(2);
        let mut buckets = room(len)?;
        let mut empty = [EMPTY; KEYS + 1];
        empty[KEYS] = 0;
        buckets.resize(len as usize, Bucket(empty));
        Ok(KeySet {
            buckets,
            shift: 64 - len.trailing_zeros(),
        })
    }

    fn copy(&self) -> Result<Self, OutOfMemory> {
        let mut buckets = room(self.buckets.len() as u64)?;
        buckets.extend_from_slice(&self.buckets);
        Ok(KeySet {
            buckets,
            shift: self.shift,
        })
    }

    fn home(&self, key: u64) -> usize {
        (key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> self.shift) as usize
    }

    fn next(&self, bucket: usize) -> usize {
        (bucket + 1) & (self.buckets.len() - 1)
    }

    /// Asks for the bucket where the search for `key` begins.
    fn prefetch(&self, key: u64) {
        prefetch(&self.buckets, self.home(key));
    }

    fn contains(&self, key: u64) -> bool {
        let mut at = self.home(key);
        loop {
            let bucket = &self.buckets[at];
            let here = bucket.holding(key) != 0;
            if here || bucket.0[KEYS] == 0 {
                return here;
            }
            at = self.next(at);
        }
    }

    /// Adds `key`, not a member.
    fn insert(&mut self, key: u64) {
        let mut at = self.home(key);
        loop {
            let bucket = &mut self.buckets[at];
            let free = bucket.holding(EMPTY);
            if free != 0 {
                bucket.0[free.trailing_zeros() as usize] = key;
                return;
            }
            bucket.0[KEYS] += 1;
            at = self.next(at);
        }
    }

    /// Removes `key`, a member.
    fn remove(&mut self, key: u64) {
        let mut at = self.home(key);
        loop {
            let bucket = &mut self.buckets[at];
            let here = bucket.holding(key);
            if here != 0 {
                bucket.0[here.trailing_zeros() as usize] = EMPTY;
                return;
            }
            bucket.0[KEYS] -= 1;
            at = self.next(at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    #[test]
    fn the_set_is_a_hash_set() {
        let mut rng = SplitMix64::stream(3, 0);
        let mut set = KeySet::with_room(64).unwrap();
        let mut want = HashSet::new();
        for _ in 0..200_000 {
            let key = rng.below_u64(200);
            assert_eq!(set.contains(key), want.contains(&key));
            if want.remove(&key) {
                set.remove(key);
            } else if want.len() < 64 {
                want.insert(key);
                set.insert(key);
            }
        }
        assert!((0..200).all(|k| set.contains(k) == want.contains(&k)));
    }

    /// The attempts as [`rewire`] describes them, one after another.
    fn by_definition(
        topo: &Topology,
        mask: Option<&EdgeMask>,
        directed: bool,
        swaps: Option<u64>,
        seed: u64,
    ) -> (Vec<u32>, Vec<u32>) {
        let mut ends = match directed {
            true => directed_edges(topo, mask),
            false => undirected_edges(topo, mask),
        };
        let same = |(a, b): (u32, u32)| match directed {
            true => (a, b),
            false => (a.min(b), a.max(b)),
        };
        let mut edges: HashSet<_> = ends.iter().map(|&e| same(e)).collect();
        let n = ends.len() as u64;
        let mut rng = SplitMix64::stream(seed, 0);
        let attempts = if n < 2 { 0 } else { swaps.unwrap_or(10 * n) };
        for _ in 0..attempts {
            let (i, j) = (rng.below_u64(n) as usize, rng.below_u64(n) as usize);
            let turn = !directed && rng.next_u64() >> 63 == 1;
            let ((a, b), (c, d)) = (ends[i], ends[j]);
            let (c, d) = if turn { (d, c) } else { (c, d) };
            let new = [(a, d), (c, b)];
            if new.iter().all(|&e| e.0 != e.1 && !edges.contains(&same(e))) {
                edges.remove(&same((a, b)));
                edges.remove(&same((c, d)));
                edges.extend(new.map(same));
                (ends[i], ends[j]) = (new[0], new[1]);
            }
        }
        ends.into_iter().unzip()
    }

    /// Drawing the attempts ahead of time changes nothing: neither with few of
    /// them, nor on graphs so small that they are mostly at the same edges.
    #[test]
    fn is_one_attempt_after_another() {
        for (t, mask) in crate::topology::tests::undirected_cases() {
            for (seed, swaps) in [None, Some(0), Some(1), Some(5), Some(33), Some(1000)]
                .into_iter()
                .enumerate()
            {
                for (mask, directed) in [(None, true), (Some(&mask), true), (None, false)] {
                    assert_eq!(
                        rewire(&t, mask, directed, swaps, seed as u64).unwrap(),
                        by_definition(&t, mask, directed, swaps, seed as u64),
                        "{} nodes, {swaps:?} swaps, directed {directed}",
                        t.n_nodes()
                    );
                }
            }
        }
    }

    /// Copy `i` is the graph of the seed `i` further on, whatever the edges are
    /// taken for, on one thread and on several.
    #[test]
    fn copies_are_the_graphs_of_the_next_seeds() {
        for (t, mask) in crate::topology::tests::undirected_cases() {
            for edges_as in [
                RewireEdges::Directed,
                RewireEdges::Undirected,
                RewireEdges::KeepReciprocal,
            ] {
                let run = |copies, seed| {
                    rewire_copies(&t, Some(&mask), edges_as, Some(3_000), copies, seed).unwrap()
                };
                let (src, dst) = run(7, u64::MAX - 2);
                let one = |i| run(1, (u64::MAX - 2).wrapping_add(i));
                let (s, d): (Vec<_>, Vec<_>) = (0..7).map(one).unzip();
                assert_eq!((src, dst), (s.concat(), d.concat()));
            }
        }
    }

    /// On many random graphs, kept pairs are the ones there were and no other
    /// is made, and every node keeps its degrees.
    #[test]
    fn reciprocal_pairs_are_kept_and_none_is_made() {
        let mut rng = SplitMix64::stream(232, 0);
        let mut moved = 0;
        for case in 0..400 {
            let n = 2 + rng.below_u64(12) as u32;
            let m = rng.below_u64(u64::from(n) * 3);
            let mut end = || rng.below_u64(u64::from(n)) as u32;
            let (src, dst): (Vec<u32>, Vec<u32>) = (0..m).map(|_| (end(), end())).unzip();
            let rows = src.iter().copied().zip(dst.iter().copied());
            let before: HashSet<(u32, u32)> = rows.filter(|(a, b)| a != b).collect();
            let topo = Topology::build(n as usize, src, dst);
            let (s, d) =
                rewire_copies(&topo, None, RewireEdges::KeepReciprocal, None, 1, case).unwrap();
            assert_eq!(s.len(), before.len());
            let after: HashSet<(u32, u32)> = s.into_iter().zip(d).collect();
            assert_eq!(after.len(), before.len());
            assert!(after.iter().all(|(a, b)| a != b));
            let mutual = |edges: &HashSet<(u32, u32)>| -> HashSet<(u32, u32)> {
                let both = edges.iter().filter(|(a, b)| edges.contains(&(*b, *a)));
                both.copied().collect()
            };
            assert_eq!(mutual(&after), mutual(&before));
            let degrees = |edges: &HashSet<(u32, u32)>| {
                let mut degrees = vec![(0, 0); n as usize];
                for &(a, b) in edges {
                    degrees[a as usize].0 += 1;
                    degrees[b as usize].1 += 1;
                }
                degrees
            };
            assert_eq!(degrees(&after), degrees(&before));
            moved += usize::from(after != before);
        }
        assert!(moved > 100, "{moved} graphs changed");
    }

    /// Every simple graph with the degrees comes out as often; which those are
    /// is found by trying every graph of five nodes.
    #[test]
    fn swaps_reach_every_graph_equally() {
        let pairs: Vec<(u32, u32)> = (0..5).flat_map(|v| (0..v).map(move |u| (u, v))).collect();
        let degrees = |edges: &[(u32, u32)]| {
            let mut d = [0; 5];
            for &(u, v) in edges {
                d[u as usize] += 1;
                d[v as usize] += 1;
            }
            d
        };
        let start = [(0, 1), (1, 2), (0, 3), (2, 4)];
        let graphs = (0u32..1 << pairs.len())
            .map(|bits| {
                let chosen = pairs.iter().enumerate();
                let chosen = chosen.filter(|(i, _)| bits >> i & 1 == 1);
                chosen.map(|(_, p)| *p).collect::<Vec<_>>()
            })
            .filter(|edges| degrees(edges) == degrees(&start))
            .count();
        let (src, dst) = start.iter().copied().unzip();
        let topo = Topology::build(5, src, dst);
        let mut found: HashMap<Vec<(u32, u32)>, u32> = HashMap::new();
        let runs = 20_000;
        for seed in 0..runs {
            let (s, d) = rewire(&topo, None, false, None, seed).unwrap();
            let mut edges: Vec<_> = s
                .into_iter()
                .zip(d)
                .map(|(a, b)| (a.min(b), a.max(b)))
                .collect();
            edges.sort_unstable();
            assert_eq!(degrees(&edges), degrees(&start));
            *found.entry(edges).or_default() += 1;
        }
        assert_eq!(found.len(), graphs);
        let mean = runs as f64 / graphs as f64;
        for (edges, n) in found {
            assert!(
                (f64::from(n) - mean).abs() < 5.0 * mean.sqrt(),
                "{edges:?}: {n} of {mean}"
            );
        }
    }
}
