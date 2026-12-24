//! Small patterns of directed edges (URSA-189): reciprocity, the dyad and
//! triad censuses, and the directed triangles at each node.
//!
//! All of them read the **simple directed graph**: parallel rows are one
//! edge, and self-loops are left out. Each pair of nodes `{u, v}` is then one
//! of three things: *null* (no edge), *asymmetric* (an edge one way) or
//! *mutual* (an edge each way).
//!
//! A pair is held as a two-bit code read from one of its ends: [`OUT`] if
//! that end has an edge to the other, [`IN`] if it has one from it, both for
//! a mutual pair.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;

use crate::blocks::Blocks;
use crate::topology::{Direction, EdgeMask, Topology};

/// The pair has an edge from the end it is read from.
const OUT: u8 = 1;
/// The pair has an edge to the end it is read from.
const IN: u8 = 2;
/// An edge each way.
const MUTUAL: u8 = OUT | IN;

/// The neighbours of `u` over the rows `mask` keeps, itself left out, into
/// `near`: ascending, each once, as `neighbour << 2 | code`.
fn pairs_of(topo: &Topology, mask: Option<&EdgeMask>, u: u32, near: &mut Vec<u64>) {
    near.clear();
    for (dir, code) in [(Direction::Out, OUT), (Direction::In, IN)] {
        topo.for_each_neighbor(u, dir, mask, |v| {
            if v != u {
                near.push(u64::from(v) << 2 | u64::from(code));
            }
        });
    }
    near.sort_unstable();
    near.dedup_by(|next, kept| {
        let same = *next >> 2 == *kept >> 2;
        if same {
            *kept |= *next;
        }
        same
    });
}

/// The pairs at each node, as [`pairs_of`] reads them, one slice per node.
struct Pairs {
    offsets: Vec<u64>,
    near: Vec<u32>,
    code: Vec<u8>,
}

impl Pairs {
    fn build(topo: &Topology, mask: Option<&EdgeMask>) -> Pairs {
        let blocks = blocks(topo);
        let mut lens = vec![0u32; topo.n_nodes()];
        let parts = blocks.map_mut(&mut lens, |nodes, lens| {
            let (mut near, mut code, mut of_node) = (Vec::new(), Vec::new(), Vec::new());
            for (u, len) in nodes.zip(lens) {
                pairs_of(topo, mask, u as u32, &mut of_node);
                *len = of_node.len() as u32;
                near.extend(of_node.iter().map(|&p| (p >> 2) as u32));
                code.extend(of_node.iter().map(|&p| p as u8 & MUTUAL));
            }
            (near, code)
        });
        let total = parts.iter().map(|(near, _)| near.len()).sum();
        let (mut near, mut code) = (Vec::with_capacity(total), Vec::with_capacity(total));
        for (n, c) in parts {
            near.extend(n);
            code.extend(c);
        }
        Pairs {
            offsets: offsets_of(&lens),
            near,
            code,
        }
    }

    fn n_nodes(&self) -> usize {
        self.offsets.len() - 1
    }

    fn degree(&self, u: usize) -> usize {
        (self.offsets[u + 1] - self.offsets[u]) as usize
    }

    /// The neighbours of `u`, ascending, and the code of each pair from `u`.
    fn of(&self, u: usize) -> (&[u32], &[u8]) {
        let at = self.offsets[u] as usize..self.offsets[u + 1] as usize;
        (&self.near[at.clone()], &self.code[at])
    }
}

fn offsets_of(lens: &[u32]) -> Vec<u64> {
    let mut offsets = Vec::with_capacity(lens.len() + 1);
    let mut end = 0u64;
    offsets.push(end);
    for &len in lens {
        end += u64::from(len);
        offsets.push(end);
    }
    offsets
}

/// Blocks of the nodes of about equal in- plus out-degree.
fn blocks(topo: &Topology) -> Blocks {
    // The transpose, built before the loops that read it.
    let (out, inc) = (topo.out(), topo.incoming());
    Blocks::of_costs(topo.n_nodes(), |u| {
        (out.degree(u as u32) + inc.degree(u as u32)) as u64
    })
}

/// The share of each node's edges, in and out, that are reciprocated:
/// `2 |in ∩ out| / (|in| + |out|)`, `nx.reciprocity(G, nodes)`. `None` for a
/// node with no edge.
pub fn node_reciprocity(topo: &Topology, mask: Option<&EdgeMask>) -> Vec<Option<f64>> {
    let mut share = vec![None; topo.n_nodes()];
    blocks(topo).for_each_mut(&mut share, |nodes, share| {
        let mut near = Vec::new();
        for (u, share) in nodes.zip(share) {
            pairs_of(topo, mask, u as u32, &mut near);
            let mutual = near.iter().filter(|&&p| p as u8 & MUTUAL == MUTUAL).count();
            // A mutual pair is two edges, any other one.
            let edges = near.len() + mutual;
            *share = (edges > 0).then(|| 2.0 * mutual as f64 / edges as f64);
        }
    });
    share
}

/// How many pairs of nodes are joined both ways, one way and not at all.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Dyads {
    pub mutual: u64,
    pub asymmetric: u64,
    pub null: u64,
}

impl Dyads {
    /// The share of the edges whose reverse is an edge too,
    /// `nx.overall_reciprocity`; `None` with no edge.
    pub fn reciprocity(&self) -> Option<f64> {
        let both_ways = 2 * self.mutual;
        let edges = both_ways + self.asymmetric;
        (edges > 0).then(|| both_ways as f64 / edges as f64)
    }
}

/// The dyad census of a graph of `n_nodes` nodes, `topo`'s own or, when some
/// of them are left out with their edges, fewer.
pub fn dyad_census(topo: &Topology, mask: Option<&EdgeMask>, n_nodes: usize) -> Dyads {
    let counts = blocks(topo).map(|nodes| {
        let (mut mutual, mut asymmetric) = (0u64, 0u64);
        let mut near = Vec::new();
        for u in nodes {
            pairs_of(topo, mask, u as u32, &mut near);
            // Each pair at the lower of its ends.
            for &p in near.iter().filter(|&&p| p >> 2 > u as u64) {
                match p as u8 & MUTUAL {
                    MUTUAL => mutual += 1,
                    _ => asymmetric += 1,
                }
            }
        }
        (mutual, asymmetric)
    });
    let mutual = counts.iter().map(|c| c.0).sum();
    let asymmetric = counts.iter().map(|c| c.1).sum();
    // Node ids are `u32`, so there are under 2^63 pairs.
    let n = n_nodes as u64;
    Dyads {
        mutual,
        asymmetric,
        null: n * n.saturating_sub(1) / 2 - mutual - asymmetric,
    }
}

/// The 16 triad types in the standard order, by their MAN names: how many of
/// the three pairs are mutual, asymmetric and null, then a letter where that
/// leaves a choice (down, up, transitive, cyclic).
pub const TRIADS: [&str; 16] = [
    "003", "012", "102", "021D", "021U", "021C", "111D", "111U", "030T", "030C", "201", "120D",
    "120U", "120C", "210", "300",
];

/// The place in [`TRIADS`] of the triad `{a, b, c}` whose pairs have the
/// codes `ab` and `ac`, read from `a`, and `bc`, read from `b`.
fn triad_type(ab: u8, ac: u8, bc: u8) -> usize {
    let pairs = [(0usize, 1usize, ab), (0, 2, ac), (1, 2, bc)];
    let mutual = pairs.iter().filter(|p| p.2 == MUTUAL).count();
    // The asymmetric edges out of each node, and into it.
    let (mut from, mut to, mut asymmetric) = ([0; 3], [0; 3], 0);
    for (x, y, code) in pairs {
        let (x, y) = match code {
            OUT => (x, y),
            IN => (y, x),
            _ => continue,
        };
        from[x] += 1;
        to[y] += 1;
        asymmetric += 1;
    }
    let name = match (mutual, asymmetric) {
        (0, 0) => "003",
        (0, 1) => "012",
        (1, 0) => "102",
        (0, 2) if from.contains(&2) => "021D",
        (0, 2) if to.contains(&2) => "021U",
        (0, 2) => "021C",
        // The edge runs into the mutual pair (D) or out of it (U).
        (1, 1) => {
            let apart = pairs.iter().position(|p| p.2 == 0).expect("a null pair");
            // The node in both the mutual pair and the edge is the one the
            // null pair leaves out: 2, 1 and 0 for the pairs in order.
            match to[2 - apart] {
                1 => "111D",
                _ => "111U",
            }
        }
        (0, 3) if from == [1; 3] => "030C",
        (0, 3) => "030T",
        (2, 0) => "201",
        (1, 2) if from.contains(&2) => "120D",
        (1, 2) if to.contains(&2) => "120U",
        (1, 2) => "120C",
        (2, 1) => "210",
        _ => "300",
    };
    TRIADS.iter().position(|t| *t == name).expect("a triad")
}

/// The triad census: how many of the triples of a graph's `n_nodes` nodes
/// (as [`dyad_census`]'s) are of each type, in the order of [`TRIADS`].
///
/// Batagelj and Mrvar's algorithm ("A subquadratic triad census algorithm
/// for large sparse networks", 2001), as NetworkX's `triadic_census`: each
/// joined pair `v < u` is merged with the neighbours of both, which finds
/// every triple with an edge, a triple with several joined pairs being
/// counted at one of them; the empty triples are what is left of `C(n, 3)`.
/// O(m · largest degree). The counts are sums of integers, so they do not
/// depend on the threads.
///
/// `C(n, 3)` passes a `u64` from about 4.8 million nodes, so the counts are
/// `u128`. Those of the pass itself fit a `u64`: each joined pair adds under
/// `n < 2^32`, and there are under 2^32 of them.
pub fn triad_census(topo: &Topology, mask: Option<&EdgeMask>, n_nodes: usize) -> [u128; 16] {
    let pairs = Pairs::build(topo, mask);
    let n = n_nodes as u64;
    // A node's cost: the lists merged at it.
    let blocks = Blocks::of_costs(pairs.n_nodes(), |v| {
        let near = pairs.of(v).0;
        let above = near.iter().rev().take_while(|&&u| u as usize > v);
        above
            .map(|&u| (near.len() + pairs.degree(u as usize)) as u64)
            .sum()
    });
    let parts = blocks.map(|nodes| {
        // By the three codes: `vu << 4 | vw << 2 | uw`.
        let mut seen = [0u64; 64];
        for v in nodes {
            let (near, codes) = pairs.of(v);
            for (&u, &vu) in near.iter().zip(codes) {
                if u as usize > v {
                    let joined = count_pair(&pairs, v as u32, u, vu, &mut seen);
                    // The nodes joined to neither.
                    seen[usize::from(vu) << 4] += n - 2 - joined;
                }
            }
        }
        seen
    });
    let mut census = [0u128; 16];
    for (codes, count) in parts.iter().flat_map(|seen| seen.iter().enumerate()) {
        if *count > 0 {
            let code = |shift: usize| (codes >> shift) as u8 & MUTUAL;
            census[triad_type(code(4), code(2), code(0))] += u128::from(*count);
        }
    }
    let n = u128::from(n);
    let triples = n * n.saturating_sub(1) * n.saturating_sub(2) / 6;
    census[0] = triples - census.iter().sum::<u128>();
    census
}

/// Merges the neighbours of `v` and `u`, `v < u`, joined by a pair of code
/// `vu`: how many other nodes are joined to either, those whose triple is
/// counted at this pair added to `seen`.
#[inline]
fn count_pair(pairs: &Pairs, v: u32, u: u32, vu: u8, seen: &mut [u64; 64]) -> u64 {
    let ((of_v, codes_v), (of_u, codes_u)) = (pairs.of(v as usize), pairs.of(u as usize));
    let (mut i, mut j, mut joined) = (0, 0, 0u64);
    while i < of_v.len() || j < of_u.len() {
        // No node is `u64::MAX`.
        let a = of_v.get(i).map_or(u64::MAX, |&w| u64::from(w));
        let b = of_u.get(j).map_or(u64::MAX, |&w| u64::from(w));
        let w = a.min(b);
        let (mut vw, mut uw) = (0, 0);
        if a == w {
            vw = codes_v[i];
            i += 1;
        }
        if b == w {
            uw = codes_u[j];
            j += 1;
        }
        // `u` in `v`'s list and `v` in `u`'s.
        if w == u64::from(u) || w == u64::from(v) {
            continue;
        }
        joined += 1;
        // A triple is counted at its first joined pair, in the order of the
        // lower end, then the upper. That is this one unless `w` makes an
        // earlier: with either, if it is below `v`, or with `v`, if it is
        // below `u`.
        if w > u64::from(u) || (w > u64::from(v) && vw == 0) {
            seen[usize::from(vu << 4 | vw << 2 | uw)] += 1;
        }
    }
    joined
}

/// The directed triangles each node is in, by [`directed_triangles`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DirectedTriangles {
    /// The 3-cycles, `a → b → c → a`.
    pub cycles: Vec<u64>,
    /// The feed-forward (transitive) triangles, `a → b → c` with `a → c`.
    pub feed_forward: Vec<u64>,
}

/// How many of the triangles on three nodes, one edge taken from each pair,
/// are cycles and how many feed-forward, by the codes `ab`, `ac` (from `a`)
/// and `bc` (from `b`). A mutual pair gives a choice of two edges, so there
/// are up to eight triangles: two cycles, one each way round, and six
/// feed-forward.
#[inline]
fn triangles_on(ab: u8, ac: u8, bc: u8) -> (u64, u64) {
    let one_way = ab & OUT != 0 && bc & OUT != 0 && ac & IN != 0;
    let other_way = ac & OUT != 0 && bc & IN != 0 && ab & IN != 0;
    let cycles = u64::from(one_way) + u64::from(other_way);
    let all: u32 = [ab, ac, bc].iter().map(|c| c.count_ones()).product();
    (cycles, u64::from(all) - cycles)
}

/// The 3-cycles and the feed-forward triangles each node is in. A triangle
/// is a set of three edges, one on each pair of three nodes, so a mutual
/// pair makes two of every triangle it closes ([`triangles_on`]).
///
/// The forward algorithm of `triangle_count`: the nodes ranked by degree,
/// each has the list of its neighbours of higher rank, and the three nodes
/// are found once, at the lowest, as a common entry of two lists, which are
/// O(√m) long.
pub fn directed_triangles(topo: &Topology, mask: Option<&EdgeMask>) -> DirectedTriangles {
    let n = topo.n_nodes();
    let upper = Upper::build(&Pairs::build(topo, mask));
    let zeros = || -> Vec<AtomicU64> { (0..n).map(|_| AtomicU64::new(0)).collect() };
    let (cycles, feed_forward) = (zeros(), zeros());
    // For each rank, its place in the list being read, plus one: 4 bytes a
    // node for each thread.
    let pool = Mutex::new(Vec::<Vec<u32>>::new());
    let blocks = Blocks::of_costs(n, |a| {
        let near = upper.of(a).0;
        near.iter().map(|&b| upper.degree(b as usize)).sum::<u64>()
    });
    blocks.for_each(|ranks| {
        let table = pool.lock().unwrap().pop();
        let mut place = table.unwrap_or_else(|| vec![0u32; n]);
        // What the node being read found, by entry of its list.
        let mut found: Vec<(u64, u64)> = Vec::new();
        for a in ranks {
            let (near, codes) = upper.of(a);
            if near.len() < 2 {
                continue;
            }
            for (i, &b) in near.iter().enumerate() {
                place[b as usize] = i as u32 + 1;
            }
            found.clear();
            found.resize(near.len(), (0, 0));
            let mut at_a = (0, 0);
            for (i, (&b, &ab)) in near.iter().zip(codes).enumerate() {
                let mut at_b = (0, 0);
                let (of_b, codes_b) = upper.of(b as usize);
                for (&c, &bc) in of_b.iter().zip(codes_b) {
                    let p = place[c as usize] as usize;
                    if p != 0 {
                        let (cyclic, forward) = triangles_on(ab, codes[p - 1], bc);
                        for sum in [&mut at_b, &mut found[p - 1]] {
                            sum.0 += cyclic;
                            sum.1 += forward;
                        }
                    }
                }
                found[i].0 += at_b.0;
                found[i].1 += at_b.1;
                at_a.0 += at_b.0;
                at_a.1 += at_b.1;
            }
            for &b in near {
                place[b as usize] = 0;
            }
            let ends = std::iter::once((a as u32, at_a))
                .chain(near.iter().copied().zip(found.iter().copied()));
            for (rank, sum) in ends {
                let v = upper.order[rank as usize] as usize;
                if sum.0 > 0 {
                    cycles[v].fetch_add(sum.0, Relaxed);
                }
                if sum.1 > 0 {
                    feed_forward[v].fetch_add(sum.1, Relaxed);
                }
            }
        }
        pool.lock().unwrap().push(place);
    });
    let plain = |x: Vec<AtomicU64>| x.into_iter().map(AtomicU64::into_inner).collect();
    DirectedTriangles {
        cycles: plain(cycles),
        feed_forward: plain(feed_forward),
    }
}

/// The pairs of the nodes ranked by `(degree, id)`, each at its lower rank.
struct Upper {
    /// The node of each rank.
    order: Vec<u32>,
    offsets: Vec<u64>,
    /// The higher rank of each pair, ascending in each list.
    near: Vec<u32>,
    code: Vec<u8>,
}

impl Upper {
    fn build(pairs: &Pairs) -> Upper {
        let n = pairs.n_nodes();
        let mut order: Vec<u32> = (0..n as u32).collect();
        order.sort_by_key(|&v| pairs.degree(v as usize));
        let mut rank = vec![0u32; n];
        for (r, &v) in order.iter().enumerate() {
            rank[v as usize] = r as u32;
        }
        let blocks = Blocks::of_costs(n, |r| pairs.degree(order[r] as usize) as u64);
        let mut lens = vec![0u32; n];
        let parts = blocks.map_mut(&mut lens, |ranks, lens| {
            let (mut near, mut code) = (Vec::new(), Vec::new());
            let mut list: Vec<(u32, u8)> = Vec::new();
            for (r, len) in ranks.zip(lens) {
                let (of_node, codes) = pairs.of(order[r] as usize);
                let above = of_node.iter().zip(codes);
                list.clear();
                list.extend(
                    above
                        .map(|(&v, &c)| (rank[v as usize], c))
                        .filter(|&(v, _)| v as usize > r),
                );
                list.sort_unstable();
                *len = list.len() as u32;
                near.extend(list.iter().map(|p| p.0));
                code.extend(list.iter().map(|p| p.1));
            }
            (near, code)
        });
        let total = parts.iter().map(|(near, _)| near.len()).sum();
        let (mut near, mut code) = (Vec::with_capacity(total), Vec::with_capacity(total));
        for (v, c) in parts {
            near.extend(v);
            code.extend(c);
        }
        Upper {
            order,
            offsets: offsets_of(&lens),
            near,
            code,
        }
    }

    fn degree(&self, r: usize) -> u64 {
        self.offsets[r + 1] - self.offsets[r]
    }

    fn of(&self, r: usize) -> (&[u32], &[u8]) {
        let at = self.offsets[r] as usize..self.offsets[r + 1] as usize;
        (&self.near[at.clone()], &self.code[at])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Random rows with parallel ones, reversed ones and self-loops, skewed
    /// to the low ids, and a mask that drops a third of them.
    fn random_graph(n: u32, m: usize, seed: u64) -> (Topology, EdgeMask) {
        let mut x = seed;
        let mut next = |bound: u32| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x % u64::from(bound)) as u32
        };
        let (mut src, mut dst) = (Vec::new(), Vec::new());
        for _ in 0..m {
            src.push(next(n).min(next(n)));
            dst.push(next(n));
        }
        let keep: Vec<bool> = (0..m).map(|_| next(3) != 0).collect();
        // The last node is on no edge.
        let topo = Topology::build(n as usize + 1, src, dst);
        (topo, EdgeMask::from_bools(&keep))
    }

    /// Whether there is an edge from each node to each other.
    fn matrix(topo: &Topology, mask: Option<&EdgeMask>) -> Vec<Vec<bool>> {
        let n = topo.n_nodes();
        let mut edge = vec![vec![false; n]; n];
        for (u, row) in edge.iter_mut().enumerate() {
            topo.for_each_neighbor(u as u32, Direction::Out, mask, |v| {
                row[v as usize] = u != v as usize;
            });
        }
        edge
    }

    #[test]
    fn everything_matches_a_scan_of_all_triples() {
        for (n, m, seed) in [
            (3, 5, 7),
            (9, 30, 1),
            (25, 60, 2),
            (30, 300, 3),
            (40, 900, 4),
        ] {
            let (topo, mask) = random_graph(n, m, seed);
            for mask in [None, Some(&mask)] {
                let edge = matrix(&topo, mask);
                let n = topo.n_nodes();
                let code =
                    |a: usize, b: usize| u8::from(edge[a][b]) * OUT + u8::from(edge[b][a]) * IN;
                let mut census = [0u128; 16];
                let (mut cycles, mut forward) = (vec![0u64; n], vec![0u64; n]);
                let mut dyads = Dyads::default();
                for a in 0..n {
                    for b in 0..n {
                        if a < b {
                            match code(a, b) {
                                0 => dyads.null += 1,
                                MUTUAL => dyads.mutual += 1,
                                _ => dyads.asymmetric += 1,
                            }
                        }
                        for c in 0..n {
                            if a < b && b < c {
                                census[triad_type(code(a, b), code(a, c), code(b, c))] += 1;
                            }
                            if a == b || b == c || a == c || !edge[a][b] || !edge[b][c] {
                                continue;
                            }
                            // Each cycle once, from its lowest node.
                            if edge[c][a] && a < b && a < c {
                                [a, b, c].iter().for_each(|&v| cycles[v] += 1);
                            }
                            if edge[a][c] {
                                [a, b, c].iter().for_each(|&v| forward[v] += 1);
                            }
                        }
                    }
                }
                assert_eq!(triad_census(&topo, mask, n), census);
                assert_eq!(dyad_census(&topo, mask, n), dyads);
                let found = directed_triangles(&topo, mask);
                assert_eq!(found.cycles, cycles);
                assert_eq!(found.feed_forward, forward);
                for (u, share) in node_reciprocity(&topo, mask).into_iter().enumerate() {
                    let ends =
                        |f: &dyn Fn(u8) -> bool| (0..n).filter(|&v| f(code(u, v))).count() as f64;
                    let both = ends(&|c| c == MUTUAL);
                    let all = ends(&|c| c & OUT != 0) + ends(&|c| c & IN != 0);
                    assert_eq!(share, (all > 0.0).then(|| 2.0 * both / all));
                }
            }
        }
    }

    /// Every triad type has the name its drawing has in Holland and
    /// Leinhardt's notation.
    #[test]
    fn triad_names() {
        for (name, edges) in [
            ("003", &[][..]),
            ("012", &[(0, 1)]),
            ("102", &[(0, 1), (1, 0)]),
            ("021D", &[(1, 0), (1, 2)]),
            ("021U", &[(0, 1), (2, 1)]),
            ("021C", &[(0, 1), (1, 2)]),
            ("111D", &[(0, 1), (1, 0), (2, 1)]),
            ("111U", &[(0, 1), (1, 0), (1, 2)]),
            ("030T", &[(0, 1), (2, 1), (0, 2)]),
            ("030C", &[(1, 0), (2, 1), (0, 2)]),
            ("201", &[(0, 1), (1, 0), (1, 2), (2, 1)]),
            ("120D", &[(1, 0), (1, 2), (0, 2), (2, 0)]),
            ("120U", &[(0, 1), (2, 1), (0, 2), (2, 0)]),
            ("120C", &[(0, 1), (1, 2), (0, 2), (2, 0)]),
            ("210", &[(0, 1), (1, 2), (2, 1), (0, 2), (2, 0)]),
            ("300", &[(0, 1), (1, 0), (1, 2), (2, 1), (0, 2), (2, 0)]),
        ] {
            // However its nodes are numbered.
            for p in [
                [0, 1, 2],
                [0, 2, 1],
                [1, 0, 2],
                [1, 2, 0],
                [2, 0, 1],
                [2, 1, 0],
            ] {
                let (src, dst) = edges
                    .iter()
                    .map(|&(a, b): &(usize, usize)| (p[a], p[b]))
                    .unzip();
                let census = triad_census(&Topology::build(3, src, dst), None, 3);
                let want: Vec<u128> = TRIADS.iter().map(|t| u128::from(*t == name)).collect();
                assert_eq!(census.to_vec(), want, "{name} as {p:?}");
            }
        }
    }

    #[test]
    fn graphs_too_small_or_too_large_for_the_formula() {
        let empty = Topology::build(0, vec![], vec![]);
        assert_eq!(triad_census(&empty, None, 0), [0; 16]);
        assert_eq!(dyad_census(&empty, None, 0), Dyads::default());
        assert_eq!(dyad_census(&empty, None, 0).reciprocity(), None);
        assert_eq!(directed_triangles(&empty, None), Default::default());
        let pair = Topology::build(2, vec![0, 0, 1], vec![1, 0, 1]);
        assert_eq!(triad_census(&pair, None, 2), [0; 16]);
        assert_eq!(dyad_census(&pair, None, 2).asymmetric, 1);
        // The other nodes of a graph this large are on no edge.
        let census = triad_census(&pair, None, 10_000_000);
        assert_eq!(census[1], 9_999_998);
        assert_eq!(census[0], 166_666_616_666_670_000_000 - 9_999_998);
        let most = dyad_census(&pair, None, u32::MAX as usize);
        assert_eq!(most.null, 9_223_372_030_412_324_864);
    }
}
