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
    /// `a -> b`, and two nodes with an edge each way are one pair: pairs are
    /// swapped with pairs and the other edges with each other, and nothing
    /// that would join two nodes already joined either way is done. Every node
    /// keeps its number of pairs, its other out-edges and its other in-edges
    /// ([`shuffle_ends`]).
    ShuffleReciprocal,
}

/// `copies` graphs as [`rewire`] makes them, one after another, each with as
/// many edges as the first: copy `i`, from 0, is the one `seed + i` gives.
///
/// The copies are made in parallel, each on one thread. The default number of
/// attempts is 10 for each edge that can be swapped, a pair that is swapped
/// as one counting once.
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
    let n = topo.n_nodes();
    // How many are swapped; and to shuffle pairs too, the place of each node's
    // first edge among those with none the other way.
    let (movable, first) = match edges_as {
        RewireEdges::KeepReciprocal => (reciprocal_last(&mut ends, n), Vec::new()),
        RewireEdges::ShuffleReciprocal => {
            let one_way = reciprocal_last(&mut ends, n);
            let first = first_edges(&ends[..one_way], n);
            (pairs_once(&mut ends, one_way), first)
        }
        _ => (ends.len(), Vec::new()),
    };
    let edges = match (movable, edges_as) {
        // Nothing to swap, so nothing to look up.
        (0 | 1, _) => KeySet::with_room(0)?,
        // The rest are the same pairs again.
        (_, RewireEdges::ShuffleReciprocal) => key_set(&ends[..movable], movable, edges_as)?,
        _ => key_set(&ends, movable, edges_as)?,
    };
    let make = |ends: &mut [(u32, u32)], edges: KeySet, seed: u64| match edges_as {
        RewireEdges::ShuffleReciprocal => shuffle_ends(ends, movable, &first, edges, swaps, seed),
        _ => swap_ends(ends, movable, edges, edges_as, swaps, seed),
    };
    if copies == 1 {
        make(&mut ends, edges, seed);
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
            make(&mut own, edges.copy()?, seed);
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

/// Where the edges of each of `n` nodes begin in `ends`, sorted by source, and
/// where the last ones end.
fn first_edges(ends: &[(u32, u32)], n: usize) -> Vec<usize> {
    let mut start = vec![0usize; n + 1];
    for &(u, _) in ends {
        start[u as usize + 1] += 1;
    }
    for u in 0..n {
        start[u + 1] += start[u];
    }
    start
}

/// Puts one edge `a -> b`, `a < b`, of each pair with an edge each way, all of
/// them from `one_way` on, before all the `b -> a`, both in one order. Says
/// where the latter begin.
fn pairs_once(ends: &mut [(u32, u32)], one_way: usize) -> usize {
    let both = &mut ends[one_way..];
    let pairs: Vec<_> = both.iter().copied().filter(|(a, b)| a < b).collect();
    let (there, back) = both.split_at_mut(pairs.len());
    there.copy_from_slice(&pairs);
    turned(there, back);
    one_way + pairs.len()
}

/// Writes the edges of `there` turned round to `back`.
fn turned(there: &[(u32, u32)], back: &mut [(u32, u32)]) {
    for (back, &(a, b)) in back.iter_mut().zip(there) {
        *back = (b, a);
    }
}

/// Puts the edges `u -> v` of `ends`, sorted, for which there is a `v -> u`
/// after the others, both in the order they had, and says how many the others
/// are.
fn reciprocal_last(ends: &mut Vec<(u32, u32)>, n: usize) -> usize {
    let start = first_edges(ends, n);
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
        try_swap(ends, &mut edges, edges_as, now);
    }
}

/// Makes the edges `a - b` and `c - d` at the places `i` and `j` of `ends`, the
/// second turned round first if `turn`, `a - d` and `c - b`, if those can be.
fn try_swap(
    ends: &mut [(u32, u32)],
    edges: &mut KeySet,
    edges_as: RewireEdges,
    (i, j, turn): (usize, usize, bool),
) {
    let key = |a: u32, b: u32| key(edges_as, a, b);
    let ((a, b), (c, d)) = (ends[i], ends[j]);
    let (c, d) = if turn { (d, c) } else { (c, d) };
    // Swapping an edge with itself, or two that share an end, would make
    // an edge there is already or a self-loop, so it is refused here too.
    if a == d || c == b || edges.contains(key(a, d)) || edges.contains(key(c, b)) {
        return;
    }
    edges.remove(key(a, b));
    edges.remove(key(c, d));
    edges.insert(key(a, d));
    edges.insert(key(c, b));
    ends[i] = (a, d);
    ends[j] = (c, b);
}

/// One attempt of [`shuffle_ends`], before it is known what it finds.
#[derive(Clone, Copy)]
enum Attempt {
    /// To swap the edges at two places, as [`try_swap`]: both one-way, or both
    /// pairs.
    Swap(usize, usize, bool),
    /// To turn the middle of a path round, as [`try_turn`]: the place of its
    /// first edge, and what picks the second and the third.
    Turn(usize, u64, u64),
}

/// Makes attempts at changing `ends`: first the one-way edges, each node's
/// from its place in `first` on, then up to `movable` the pairs joined both
/// ways, one edge of each, then the other edge of each. `edges` is the set of
/// the pairs of nodes joined in any way.
///
/// An attempt picks one of the first `movable`. If it is a pair, another pair
/// is picked to swap with it, one of the two turned round first with chance
/// 1/2. If it is a one-way edge, then with chance 3/4 another is picked to
/// swap with it, and otherwise a path of three edges that it begins, to turn
/// the middle one round ([`try_turn`]). Any of these is refused if it would
/// join two nodes that are joined already, either way, or a node to itself.
///
/// Whatever an attempt does, another undoes with the same chance, and one that
/// is refused counts as made. So every graph the attempts can lead to is
/// equally likely in the end. For that the chances of the kinds must not depend
/// on the graph as it is, only on what never changes: how many edges and pairs
/// there are.
///
/// Swaps alone do not lead everywhere: neither can they turn a lone cycle of
/// three round, nor make `a -> b -> c -> d` into `a -> c -> b -> d`, since the
/// one swap towards it joins `b` and `c` both ways. [`try_turn`] does both.
/// Then every graph with the same three degrees at each node is within reach
/// if it has up to four edges and pairs, by trying them all. From five on, some
/// are not: about 3 in 100 of the degrees that five edges and pairs give five
/// nodes, and 3 in 10 where every two of the five are joined (see the test
/// `shuffles_reach_what_they_can` for four nodes).
fn shuffle_ends(
    ends: &mut [(u32, u32)],
    movable: usize,
    first: &[usize],
    mut edges: KeySet,
    swaps: Option<u64>,
    seed: u64,
) {
    if movable < 2 {
        return;
    }
    let edges_as = RewireEdges::ShuffleReciprocal;
    let key = |a: u32, b: u32| key(edges_as, a, b);
    let one_way = first[first.len() - 1];
    let mut rng = SplitMix64::stream(seed, 0);
    let mut draw = || {
        let i = rng.below_u64(movable as u64) as usize;
        if i >= one_way {
            let j = one_way + rng.below_u64((movable - one_way) as u64) as usize;
            Attempt::Swap(i, j, rng.next_u64() >> 63 == 1)
        } else if rng.next_u64() >> 62 == 0 {
            Attempt::Turn(i, rng.next_u64(), rng.next_u64())
        } else {
            Attempt::Swap(i, rng.below_u64(one_way as u64) as usize, false)
        }
    };
    let swaps = swaps.unwrap_or(movable as u64 * SWAPS_PER_EDGE);
    // As in [`swap_ends`], attempts are drawn ahead, and what they will read is
    // asked for, step by step where one read says where the next is.
    let mut drawn = [Attempt::Swap(0, 0, false); LATER];
    for swap in 0..swaps.saturating_add(LATER as u64) {
        let at = (swap % LATER as u64) as usize;
        let now = drawn[at];
        if swap < swaps {
            drawn[at] = draw();
            match drawn[at] {
                Attempt::Swap(i, j, _) => {
                    prefetch(ends, i);
                    prefetch(ends, j);
                }
                Attempt::Turn(i, ..) => prefetch(ends, i),
            }
        }
        if let Attempt::Turn(i, ..) = drawn[(at + 4 * SOON) % LATER] {
            prefetch(first, ends[i].1 as usize);
        }
        if let Attempt::Turn(i, second, _) = drawn[(at + 3 * SOON) % LATER] {
            if let Some(j) = one_of(first, ends[i].1, second) {
                prefetch(ends, j);
            }
        }
        if let Attempt::Turn(i, second, _) = drawn[(at + 2 * SOON) % LATER] {
            let (a, b) = ends[i];
            if let Some(j) = one_of(first, b, second) {
                let c = ends[j].1;
                prefetch(first, c as usize);
                edges.prefetch(key(a, c));
            }
        }
        match drawn[(at + SOON) % LATER] {
            Attempt::Swap(i, j, turn) => {
                let ((a, b), (c, d)) = (ends[i], ends[j]);
                let (c, d) = if turn { (d, c) } else { (c, d) };
                for key in [key(a, d), key(c, b), key(a, b), key(c, d)] {
                    edges.prefetch(key);
                }
            }
            Attempt::Turn(i, second, third) => {
                if let Some(j) = one_of(first, ends[i].1, second) {
                    if let Some(k) = one_of(first, ends[j].1, third) {
                        prefetch(ends, k);
                    }
                }
            }
        }
        if swap < LATER as u64 {
            continue;
        }
        match now {
            Attempt::Swap(i, j, turn) => try_swap(ends, &mut edges, edges_as, (i, j, turn)),
            Attempt::Turn(i, second, third) => {
                try_turn(ends, first, &mut edges, i, second, third);
            }
        }
    }
    let (there, back) = ends[one_way..].split_at_mut(movable - one_way);
    turned(there, back);
}

/// The most one-way edges of a node that [`try_turn`] looks through; so few in
/// the unit tests that their small graphs take both ways.
const LOOKED_THROUGH: usize = if cfg!(test) { 1 } else { 1000 };

/// The place of one of the one-way edges of `u`, if it has any: which one, the
/// random number `r` says.
fn one_of(first: &[usize], u: u32, r: u64) -> Option<usize> {
    let (from, to) = (first[u as usize], first[u as usize + 1]);
    let nth = (u128::from(r) * (to - from) as u128) >> 64;
    (from < to).then_some(from + nth as usize)
}

/// Turns the middle of a path of three one-way edges round: the edge
/// `a -> b` at the place `i`, then one from `b` that `second` picks, `b -> c`,
/// then one from `c`.
///
/// If there is an edge `c -> a`, that is the third, and the cycle is turned
/// round: `a -> c -> b -> a`. Otherwise `third` picks one, `c -> d`, and the
/// path becomes `a -> c -> b -> d`, unless `a` and `c`, or `b` and `d`, are
/// joined already.
///
/// An edge `c -> a` is looked for among all of `c`'s, unless one of the three
/// nodes has more than [`LOOKED_THROUGH`]: then it must be the one that `third`
/// picks, or a node with a million would be read through again and again.
///
/// Every node has as many one-way edges out after as before, and an edge stays
/// among those of its source, so a node's are always those from its place in
/// `first` on. And so the way back is as likely as the way there: with `n(u)`
/// edges out of `u`, a path is picked with chance `1 / n(b) n(c)` once its
/// first edge is, and the path back picks from the same two nodes. A cycle can
/// be picked from each of its edges, with chances `1 / n(b)`, `1 / n(c)` and
/// `1 / n(a)`, or those of the three pairs `1 / n(b) n(c)`, `1 / n(c) n(a)` and
/// `1 / n(a) n(b)`; either three are the same for the cycle turned round.
fn try_turn(
    ends: &mut [(u32, u32)],
    first: &[usize],
    edges: &mut KeySet,
    i: usize,
    second: u64,
    third: u64,
) {
    let key = |a: u32, b: u32| key(RewireEdges::ShuffleReciprocal, a, b);
    let (a, b) = ends[i];
    let Some(j) = one_of(first, b, second) else {
        return;
    };
    let c = ends[j].1;
    let (k, d) = if edges.contains(key(a, c)) {
        let from = |u: u32| first[u as usize]..first[u as usize + 1];
        let closing = if [a, b, c]
            .into_iter()
            .all(|u| from(u).len() <= LOOKED_THROUGH)
        {
            let place = ends[from(c)].iter().position(|&(_, d)| d == a);
            place.map(|k| from(c).start + k)
        } else {
            one_of(first, c, third).filter(|&k| ends[k].1 == a)
        };
        match closing {
            Some(k) => (k, a),
            None => return,
        }
    } else {
        let Some(k) = one_of(first, c, third) else {
            return;
        };
        let d = ends[k].1;
        if edges.contains(key(b, d)) {
            return;
        }
        edges.remove(key(a, b));
        edges.remove(key(c, d));
        edges.insert(key(a, c));
        edges.insert(key(b, d));
        (k, d)
    };
    ends[i] = (a, c);
    ends[j] = (b, d);
    ends[k] = (c, b);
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
                RewireEdges::ShuffleReciprocal,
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

    type Edges = HashSet<(u32, u32)>;

    /// Each node's edges out with none back, edges in with none out, and
    /// edges each way.
    fn joint_degrees(edges: &Edges, n: u32) -> Vec<[u32; 3]> {
        let mut degrees = vec![[0; 3]; n as usize];
        for &(a, b) in edges {
            if edges.contains(&(b, a)) {
                degrees[a as usize][2] += 1;
            } else {
                degrees[a as usize][0] += 1;
                degrees[b as usize][1] += 1;
            }
        }
        degrees
    }

    fn shuffled(edges: &Edges, n: u32, swaps: Option<u64>, copies: u32, seed: u64) -> Vec<Edges> {
        let (src, dst) = edges.iter().copied().unzip();
        let topo = Topology::build(n as usize, src, dst);
        let how = RewireEdges::ShuffleReciprocal;
        let (s, d) = rewire_copies(&topo, None, how, swaps, copies, seed).unwrap();
        assert_eq!(s.len(), edges.len() * copies as usize);
        let rows: Vec<_> = s.into_iter().zip(d).collect();
        let copies = rows.chunks(edges.len().max(1));
        let copies: Vec<Edges> = copies.map(|c| c.iter().copied().collect()).collect();
        // No edge twice.
        assert!(copies.iter().all(|c| c.len() == edges.len()));
        copies
    }

    /// On many random graphs, sparse to full, with repeated rows and
    /// self-loops, shuffled pairs move and every node keeps all three degrees.
    #[test]
    fn shuffled_pairs_move_and_every_degree_is_kept() {
        let mut rng = SplitMix64::stream(242, 0);
        let (mut had_pairs, mut moved_pairs, mut moved) = (0, 0, 0);
        for case in 0..2_000 {
            let n = 2 + rng.below_u64(14) as u32;
            let m = rng.below_u64(u64::from(n) * 4);
            let back = rng.below_u64(3);
            let mut edges = Edges::new();
            for _ in 0..m {
                let mut end = || rng.below_u64(u64::from(n)) as u32;
                let (a, b) = (end(), end());
                if a != b {
                    edges.insert((a, b));
                    if rng.below_u64(3) < back {
                        edges.insert((b, a));
                    }
                }
            }
            let after = shuffled(&edges, n, None, 1, case).pop().unwrap_or_default();
            assert!(after.iter().all(|(a, b)| a != b));
            assert_eq!(joint_degrees(&after, n), joint_degrees(&edges, n));
            let pairs = |edges: &Edges| -> Edges {
                let both = edges.iter().filter(|(a, b)| edges.contains(&(*b, *a)));
                both.copied().collect()
            };
            had_pairs += usize::from(pairs(&edges).len() > 2);
            moved_pairs += usize::from(pairs(&after) != pairs(&edges));
            moved += usize::from(after != edges);
        }
        assert!(moved > 1_000, "{moved} graphs changed");
        assert!(moved_pairs * 2 > had_pairs, "{moved_pairs} of {had_pairs}");
    }

    /// Of all 4,096 graphs of four nodes, those with the same degrees come out
    /// as often as each other, whichever the start is, unless five or six of
    /// the six pairs of nodes are joined: then some lead only to a part of
    /// them, and to those as often. (With swaps and turned cycles alone, 134
    /// kinds would be cut up, from three pairs joined on.)
    #[test]
    fn shuffles_reach_what_they_can() {
        let pairs: Vec<(u32, u32)> = (0..4).flat_map(|v| (0..v).map(move |u| (u, v))).collect();
        let mut kinds: HashMap<Vec<[u32; 3]>, Vec<Edges>> = HashMap::new();
        for code in 0..1u32 << 12 {
            let mut edges = Edges::new();
            for (i, &(u, v)) in pairs.iter().enumerate() {
                let state = code >> (2 * i) & 3;
                edges.extend((state & 1 > 0).then_some((u, v)));
                edges.extend((state & 2 > 0).then_some((v, u)));
            }
            kinds
                .entry(joint_degrees(&edges, 4))
                .or_default()
                .push(edges);
        }
        assert_eq!(kinds.len(), 3_550);
        let mut cut_up = 0;
        for (degrees, graphs) in kinds {
            if graphs.len() == 1 {
                continue;
            }
            let joined = degrees.iter().flatten().sum::<u32>() / 2;
            let copies = 400 * graphs.len() as u32;
            let found = shuffled(&graphs[0], 4, Some(300), copies, 0);
            let times = graphs
                .iter()
                .map(|g| found.iter().filter(|f| *f == g).count());
            let times: Vec<_> = times.filter(|t| *t > 0).collect();
            assert_eq!(times.iter().sum::<usize>(), copies as usize);
            if times.len() < graphs.len() {
                assert!(joined >= 5, "{:?}", graphs[0]);
                cut_up += 1;
            }
            let mean = f64::from(copies) / times.len() as f64;
            for &t in &times {
                let off = (t as f64 - mean).abs();
                assert!(off < 5.0 * mean.sqrt(), "{:?}: {times:?}", graphs[0]);
            }
        }
        assert_eq!(cut_up, 109);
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
