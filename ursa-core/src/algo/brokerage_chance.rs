//! What Gould and Fernandez's brokerage roles come to by chance (URSA-244):
//! the mean and the standard deviation of each count of
//! [`super::brokerage_roles`] over the ways to deal the groups out again.
//!
//! The graph stays as it is, and so do each broker's own group and the size
//! of every group; the other nodes that have a group swap theirs at random,
//! every way as likely. A node's chains `a → b → c` are then fixed, and only
//! their roles are drawn. With `n` nodes in groups, `m(h)` of them, the broker
//! `b` aside, in group `h`, and `g` the broker's own, a chain has
//!
//! - coordinator with probability `m(g) (m(g) - 1) / ((n - 1) (n - 2))`;
//! - gatekeeper, and representative, `m(g) (n - 1 - m(g)) / ((n - 1) (n - 2))`;
//! - itinerant, the sum of `m(h) (m(h) - 1)` over the other groups `h`, over
//!   the same; and liaison the rest.
//!
//! The mean is that times the number of chains. These are the shares that the
//! expected counts of R's `sna::brokerage` have of its expected total, for a
//! broker of the group. `sna` draws the graph instead, of the same size and
//! density, so its total is another.
//!
//! The variance is the sum over the ordered pairs of `b`'s chains of the
//! probability that both have the role, less the square of the mean. That
//! probability depends only on which ends the two share: the same chain, the
//! chain turned round, the start, the end, the start of one the end of the
//! other, or none. So it takes how many pairs there are of each kind, which
//! follow from how many of `b`'s chains start and end at each neighbour. Those
//! are its out- and in-degree less the chains an edge closes, found with the
//! triangles as in [`super::triangle_corners`]. The counts are of integers, so
//! they do not depend on the threads.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;

use super::motifs::{turned, Upper, IN, MUTUAL, OUT};
use crate::topology::{EdgeMask, Topology};

/// The mean and the standard deviation of a node's five counts, in the order
/// of [`super::BROKERAGE_ROLES`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RolesByChance {
    pub mean: [f64; 5],
    /// 0 for a role the node has as often however the groups fall.
    pub sd: [f64; 5],
}

/// Per node, what its [`super::brokerage_roles`] come to by chance. `group`
/// gives each node's group, as there; a node without one is not dealt a group,
/// and has zeros.
///
/// # Panics
///
/// If `group` is not one per node.
pub fn brokerage_roles_by_chance(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    group: &[Option<u32>],
) -> Vec<RolesByChance> {
    assert_eq!(group.len(), topo.n_nodes(), "one group or none per node");
    let kinds = pairs_by_kind(&Upper::build(topo, mask), group);
    let k = group.iter().flatten().max().map_or(0, |&g| g as usize + 1);
    let mut size = vec![0u32; k];
    group.iter().flatten().for_each(|&g| size[g as usize] += 1);
    let all = size.iter().fold([0u128; 4], |sums, &m| {
        let powers = powers(m);
        std::array::from_fn(|i| sums[i].wrapping_add(powers[i]))
    });
    let of_group: Vec<[[f64; KINDS]; 5]> = size.iter().map(|&m| both(&all, m)).collect();
    let moments = |(group, kinds): (&Option<u32>, &[u128; KINDS])| match group {
        Some(g) => moments(kinds, &of_group[*g as usize]),
        None => RolesByChance::default(),
    };
    group.iter().zip(&kinds).map(moments).collect()
}

/// The kinds of ordered pairs of one broker's chains, by the ends they share.
const KINDS: usize = 6;
/// A chain with itself.
const SAME: usize = 0;
/// `a → b → c` with `c → b → a`.
const TURNED: usize = 1;
/// One start, two ends.
const START: usize = 2;
/// One end, two starts.
const END: usize = 3;
/// The start of one is the end of the other, and nothing else.
const CROSSED: usize = 4;
const APART: usize = 5;

/// `m`, `m²`, `m³` and `m⁴`.
fn powers(m: u32) -> [u128; 4] {
    let m = u128::from(m);
    [m, m * m, m * m * m, m.pow(4)]
}

/// `n (n - 1) …`, `k` factors.
fn falling(n: u128, k: u32) -> u128 {
    (0..u128::from(k)).fold(1, |product, i| product.wrapping_mul(n.wrapping_sub(i)))
}

/// For each role and each kind of pair, the probability that both chains of
/// such a pair have the role, for a broker in a group of `own` nodes where
/// `all` are the sums over the groups of the powers of their sizes.
///
/// Each is a number of ways to choose the pair's distinct ends over the number
/// there are. The sums are taken modulo 2^128, which the numbers of ways,
/// below `n⁴`, do not reach, so they are exact.
fn both(all: &[u128; 4], own: u32) -> [[f64; KINDS]; 5] {
    let mine = powers(own);
    // Of the other groups.
    let [p1, p2, p3, p4]: [u128; 4] = std::array::from_fn(|i| all[i].wrapping_sub(mine[i]));
    let times = |k: u128, x: u128| k.wrapping_mul(x);
    // Ways to choose two, three and four of one of them.
    let two = p2.wrapping_sub(p1);
    let three = p3.wrapping_sub(times(3, p2)).wrapping_add(times(2, p1));
    let four = p4
        .wrapping_sub(times(6, p3))
        .wrapping_add(times(11, p2))
        .wrapping_sub(times(6, p1));
    // Two of one, then two of one again, the same or another.
    let squares = p4.wrapping_sub(times(2, p3)).wrapping_add(p2);
    let two_twice = four
        .wrapping_add(two.wrapping_mul(two))
        .wrapping_sub(squares);
    // One, then two of the others outside its group, which may be together.
    let apart_from_one = p1
        .wrapping_mul(p1.wrapping_mul(p1).wrapping_sub(p1))
        .wrapping_add(p2)
        .wrapping_sub(times(2, p1.wrapping_mul(p2)))
        .wrapping_add(p3);
    // Two pairs, neither of one group.
    let split_twice = falling(p1, 4)
        .wrapping_sub(times(2, two.wrapping_mul(falling(p1.wrapping_sub(2), 2))))
        .wrapping_add(two_twice);
    let split = falling(p1, 2).wrapping_sub(two);
    // The broker is one of its group.
    let near = u128::from(own.saturating_sub(1));
    let in_and_out = near.wrapping_mul(p1);
    let into = |k| falling(near, k);
    let one_out = p1.wrapping_mul(into(2));
    let one_in = near.wrapping_mul(falling(p1, 2));
    let pairs = falling(p1, 2).wrapping_mul(into(2));
    let ways: [[u128; KINDS]; 5] = [
        [into(2), into(2), into(3), into(3), into(3), into(4)],
        [two, two, three, three, three, two_twice],
        [in_and_out, 0, one_out, one_in, 0, pairs],
        [in_and_out, 0, one_in, one_out, 0, pairs],
        [
            split,
            split,
            apart_from_one,
            apart_from_one,
            apart_from_one,
            split_twice,
        ],
    ];
    let of: [u128; KINDS] = [2, 2, 3, 3, 3, 4].map(|k| falling(near + p1, k));
    ways.map(|ways| {
        std::array::from_fn(|kind| match of[kind] {
            // No such pair can be chosen, so none is asked about.
            0 => 0.0,
            of => ways[kind] as f64 / of as f64,
        })
    })
}

fn moments(kinds: &[u128; KINDS], both: &[[f64; KINDS]; 5]) -> RolesByChance {
    let chains = kinds[SAME] as f64;
    let mut found = RolesByChance::default();
    for (role, both) in both.iter().enumerate() {
        let one = both[SAME];
        found.mean[role] = chains * one;
        // The pairs are as many as the square of the chains: so the square of
        // the mean comes off kind by kind, where little cancels.
        let (mut variance, mut size) = (0.0, 0.0);
        for (&pairs, &p) in kinds.iter().zip(both) {
            variance += pairs as f64 * (p - one * one);
            size += pairs as f64 * (p + one * one);
        }
        // A count that is the same however the groups fall, as at the hub of
        // a star, leaves only rounding.
        if variance > 64.0 * f64::EPSILON * size {
            found.sd[role] = variance.sqrt();
        }
    }
    found
}

/// Per node, how many ordered pairs of the chains it brokers there are of each
/// kind, among the nodes that have a group.
fn pairs_by_kind(upper: &Upper, group: &[Option<u32>]) -> Vec<[u128; KINDS]> {
    let n = upper.n_ranks();
    let grouped = |rank: usize| group[upper.order[rank] as usize].is_some();
    let (closed, joined) = closed_ends(upper, &grouped);

    // The joined pairs whose two ends have a group, as each end reads them:
    // the end, the pair's code and the two counts of `closed` for that end.
    let each = |to: &mut dyn FnMut(usize, u8, [u64; 2])| {
        for a in (0..n).filter(|&a| grouped(a)) {
            let (near, codes) = upper.of(a);
            let at = upper.start(a);
            for (i, (&b, &code)) in near.iter().zip(codes).enumerate() {
                let b = b as usize;
                if grouped(b) {
                    let count = |j: usize| u64::from(closed[4 * (at + i) + j].load(Relaxed));
                    to(a, code, [count(0), count(1)]);
                    to(b, turned(code), [count(2), count(3)]);
                }
            }
        }
    };
    // The neighbours with an edge from the node, to it, and both.
    let mut ends = vec![[0u64; 3]; n];
    each(&mut |b, code, _| {
        let [to, from, mutual] = &mut ends[b];
        *to += u64::from(code & OUT != 0);
        *from += u64::from(code & IN != 0);
        *mutual += u64::from(code == MUTUAL);
    });
    // Over a node's neighbours: the chains that start at each, the squares of
    // those that start and that end there, and the products of the two.
    let mut sums = vec![[0u128; 4]; n];
    each(&mut |b, code, [first, last]| {
        let [to, from, _] = ends[b];
        let mutual = u64::from(code == MUTUAL);
        let starts = if code & IN != 0 {
            to - mutual - first
        } else {
            0
        };
        let stops = if code & OUT != 0 {
            from - mutual - last
        } else {
            0
        };
        let (starts, stops) = (u128::from(starts), u128::from(stops));
        let more = [starts, starts * starts, stops * stops, starts * stops];
        sums[b].iter_mut().zip(more).for_each(|(sum, x)| *sum += x);
    });

    let mut kinds = vec![[0u128; KINDS]; n];
    for (b, [chains, starts, stops, through]) in sums.into_iter().enumerate() {
        let mutual = ends[b][2];
        let turned = u128::from(mutual * mutual.saturating_sub(1) - joined[b].load(Relaxed));
        let of = &mut kinds[upper.order[b] as usize];
        of[SAME] = chains;
        of[TURNED] = turned;
        of[START] = starts - chains;
        of[END] = stops - chains;
        // Either may be the one whose start it is.
        of[CROSSED] = 2 * (through - turned);
        let sharing: u128 = of[..APART].iter().sum();
        of[APART] = chains * chains - sharing;
    }
    kinds
}

/// The chains that an edge from start to end closes, by broker and end: four
/// counts for each joined pair of `upper`. With `x` its lower rank and `y` the
/// other, they are of the chains `y → x → ·` and `· → x → y`, then of
/// `x → y → ·` and `· → y → x`. Beside them, by rank, the ordered pairs of
/// joined nodes among those the node has edges to and from. Only nodes that
/// are `grouped` count.
fn closed_ends(
    upper: &Upper,
    grouped: &(impl Fn(usize) -> bool + Sync),
) -> (Vec<AtomicU32>, Vec<AtomicU64>) {
    let n = upper.n_ranks();
    let closed: Vec<AtomicU32> = (0..4 * upper.start(n)).map(|_| AtomicU32::new(0)).collect();
    let joined: Vec<AtomicU64> = (0..n).map(|_| AtomicU64::new(0)).collect();
    // The chain from the first node to the third by the second, and the
    // closing edge: `through` and `on` are the codes the broker reads its two
    // pairs by, `closing` the start's of the third pair.
    let chain = |through: u8, on: u8, closing: u8| through & IN & (on << 1) & (closing << 1) != 0;
    // As [`super::triangle_corners`] finds them.
    let pool = Mutex::new(Vec::<Vec<u32>>::new());
    upper.blocks().for_each(|ranks| {
        let table = pool.lock().unwrap().pop();
        let mut place = table.unwrap_or_else(|| vec![0u32; n]);
        for a in ranks.filter(|&a| grouped(a)) {
            let (near, codes) = upper.of(a);
            if near.len() < 2 {
                continue;
            }
            for (i, &b) in near.iter().enumerate() {
                if grouped(b as usize) {
                    place[b as usize] = i as u32 + 1;
                }
            }
            for (i, (&b, &ab)) in near.iter().zip(codes).enumerate() {
                let b = b as usize;
                if place[b] == 0 {
                    continue;
                }
                let (of_b, codes_b) = upper.of(b);
                for (j, (&c, &bc)) in of_b.iter().zip(codes_b).enumerate() {
                    let p = place[c as usize] as usize;
                    if p == 0 {
                        continue;
                    }
                    let ac = codes[p - 1];
                    let (ba, ca, cb) = (turned(ab), turned(ac), turned(bc));
                    // Each broker, its two pairs (the slot, the code it reads
                    // and where its counts are) and the pair across.
                    let (ab_at, ac_at) = (upper.start(a) + i, upper.start(a) + p - 1);
                    let bc_at = upper.start(b) + j;
                    for (broker, one, other, across) in [
                        (a, (ab_at, ab, 0), (ac_at, ac, 0), bc),
                        (b, (ab_at, ba, 2), (bc_at, bc, 0), ac),
                        (c as usize, (ac_at, ca, 2), (bc_at, cb, 2), ab),
                    ] {
                        for (first, last, across) in
                            [(one, other, across), (other, one, turned(across))]
                        {
                            if chain(first.1, last.1, across) {
                                closed[4 * first.0 + first.2].fetch_add(1, Relaxed);
                                closed[4 * last.0 + last.2 + 1].fetch_add(1, Relaxed);
                            }
                        }
                        if one.1 & other.1 == MUTUAL {
                            joined[broker].fetch_add(2, Relaxed);
                        }
                    }
                }
            }
            for &b in near {
                place[b as usize] = 0;
            }
        }
        pool.lock().unwrap().push(place);
    });
    (closed, joined)
}

#[cfg(test)]
mod tests {
    use super::super::brokerage_roles::{brokerage_roles, role};
    use super::super::motifs::testing::{matrix, random_graph};
    use super::super::rng::SplitMix64;
    use super::*;

    /// Swaps the groups of the nodes that have one, but for node `keep`.
    fn deal(group: &mut [Option<u32>], keep: usize, rng: &mut SplitMix64) {
        let nodes: Vec<usize> = (0..group.len())
            .filter(|&v| v != keep && group[v].is_some())
            .collect();
        for i in (1..nodes.len()).rev() {
            group.swap(nodes[i], nodes[rng.below_u64(i as u64 + 1) as usize]);
        }
    }

    /// The chains `b` brokers, by a look at every pair of nodes.
    fn chains(edge: &[Vec<bool>], group: &[Option<u32>], b: usize) -> Vec<(usize, usize)> {
        let n = edge.len();
        let ends = (0..n).flat_map(|a| (0..n).map(move |c| (a, c)));
        ends.filter(|&(a, c)| {
            let grouped = [a, b, c].iter().all(|&v| group[v].is_some());
            grouped && a != c && edge[a][b] && edge[b][c] && !edge[a][c]
        })
        .collect()
    }

    /// The roles of `b` in `chains`.
    fn count(chains: &[(usize, usize)], group: &[Option<u32>], b: usize) -> [f64; 5] {
        let mut roles = [0.0; 5];
        for &(a, c) in chains {
            let same = |x: usize, y: usize| group[x] == group[y];
            roles[role(same(a, b), same(b, c), same(a, c))] += 1.0;
        }
        roles
    }

    fn near(got: f64, want: f64, what: &str) {
        let error = (got - want).abs();
        assert!(error <= 1e-9 * (1.0 + want.abs()), "{what}: {got}, {want}");
    }

    /// Every order of `items`, by swaps.
    fn orders(items: &mut Vec<u32>, from: usize, each: &mut dyn FnMut(&[u32])) {
        if from == items.len() {
            return each(items);
        }
        for i in from..items.len() {
            items.swap(from, i);
            orders(items, from + 1, each);
            items.swap(from, i);
        }
    }

    /// Over every way to deal the groups of small graphs out: the mean and
    /// the standard deviation themselves, not an estimate.
    #[test]
    fn the_moments_are_those_of_all_the_ways() {
        for (m, seed, groups) in [
            (14, 1, [0, 0, 0, 1, 1, 2, 2]),
            (25, 2, [0, 0, 0, 0, 1, 1, 1]),
            (40, 3, [0, 0, 1, 1, 2, 2, 3]),
            (60, 4, [0, 0, 0, 0, 0, 0, 1]),
            (30, 5, [0, 1, 2, 3, 4, 5, 6]),
            (30, 6, [0, 0, 0, 0, 0, 0, 0]),
            (35, 7, [0, 0, 1, 1, 1, 9, 9]),
        ] {
            let (topo, mask) = random_graph(6, m, seed);
            for mask in [None, Some(&mask)] {
                // A 9 is no group.
                let group = groups.map(|g| (g != 9).then_some(g));
                let found = brokerage_roles_by_chance(&topo, mask, &group);
                let edge = matrix(&topo, mask);
                for b in 0..7 {
                    let Some(own) = group[b] else {
                        assert_eq!(found[b], RolesByChance::default());
                        continue;
                    };
                    let others: Vec<usize> =
                        (0..7).filter(|&v| v != b && group[v].is_some()).collect();
                    let mut left: Vec<u32> = others.iter().map(|&v| group[v].unwrap()).collect();
                    let chains = chains(&edge, &group, b);
                    let (mut ways, mut sum, mut squares) = (0.0, [0.0; 5], [0.0; 5]);
                    orders(&mut left, 0, &mut |order| {
                        let mut dealt = [None; 7];
                        dealt[b] = Some(own);
                        others
                            .iter()
                            .zip(order)
                            .for_each(|(&v, &g)| dealt[v] = Some(g));
                        ways += 1.0;
                        for (i, x) in count(&chains, &dealt, b).into_iter().enumerate() {
                            sum[i] += x;
                            squares[i] += x * x;
                        }
                    });
                    for i in 0..5 {
                        let mean = sum[i] / ways;
                        let variance = squares[i] / ways - mean * mean;
                        let what = format!("graph {seed}, node {b}, role {i}");
                        near(found[b].mean[i], mean, &what);
                        near(found[b].sd[i].powi(2), variance, &what);
                    }
                }
            }
        }
    }

    /// Drawn at random on a larger graph: within five standard errors.
    #[test]
    fn the_moments_are_those_of_a_simulation() {
        let (topo, _) = random_graph(29, 260, 11);
        let group: Vec<Option<u32>> = (0..30u32)
            .map(|v| (v % 10 != 9).then_some([0, 0, 0, 0, 1, 1, 1, 2, 2, 3][v as usize % 10]))
            .collect();
        let found = brokerage_roles_by_chance(&topo, None, &group);
        let edge = matrix(&topo, None);
        const RUNS: usize = 10_000;
        for b in [0, 4, 7, 13, 21] {
            let mut rng = SplitMix64::keyed(17, b as u64);
            let mut dealt = group.clone();
            let chains = chains(&edge, &group, b);
            let mut sum = [0.0; 5];
            let mut squares = [0.0; 5];
            for _ in 0..RUNS {
                deal(&mut dealt, b, &mut rng);
                let roles = count(&chains, &dealt, b);
                for i in 0..5 {
                    sum[i] += roles[i];
                    squares[i] += roles[i] * roles[i];
                }
            }
            for i in 0..5 {
                let RolesByChance { mean, sd } = found[b];
                let runs = RUNS as f64;
                let drawn = sum[i] / runs;
                let error = sd[i] / runs.sqrt();
                assert!((drawn - mean[i]).abs() <= 5.0 * error, "{b} {i}: {drawn}");
                let drawn = (squares[i] / runs - drawn * drawn).sqrt();
                assert!(
                    (drawn / sd[i] - 1.0).abs() < 0.05,
                    "{b} {i}: {drawn} {}",
                    sd[i]
                );
            }
        }
    }

    /// The pairs of each kind against a look at every pair of chains.
    #[test]
    fn the_pairs_are_those_of_a_scan() {
        for (n, m, seed) in [(9, 40, 1), (20, 150, 2), (25, 400, 3)] {
            let (topo, mask) = random_graph(n, m, seed);
            for mask in [None, Some(&mask)] {
                let edge = matrix(&topo, mask);
                let n = topo.n_nodes();
                let group: Vec<_> = (0..n as u32).map(|v| (v % 6 != 5).then_some(0)).collect();
                let found = pairs_by_kind(&Upper::build(&topo, mask), &group);
                for (b, found) in found.iter().enumerate() {
                    let chains = chains(&edge, &group, b);
                    let mut want = [0u128; KINDS];
                    for &(a, c) in &chains {
                        for &(x, z) in &chains {
                            let kind = match (a == x, c == z, a == z, c == x) {
                                (true, true, _, _) => SAME,
                                (_, _, true, true) => TURNED,
                                (true, _, _, _) => START,
                                (_, true, _, _) => END,
                                (_, _, true, _) | (_, _, _, true) => CROSSED,
                                _ => APART,
                            };
                            want[kind] += 1;
                        }
                    }
                    assert_eq!(*found, want, "graph {seed}, node {b}");
                }
            }
        }
    }

    /// The hub of a star has every pair of the others as a chain, both ways:
    /// the same counts however the groups fall, also where they are large.
    #[test]
    fn the_hub_of_a_star_does_not_vary() {
        let n = 3_001u32;
        let (hub, leaves) = (vec![0; n as usize - 1], (1..n).collect::<Vec<_>>());
        let src = [hub.clone(), leaves.clone()].concat();
        let topo = Topology::build(n as usize, src, [leaves, hub].concat());
        let group: Vec<Option<u32>> = (0..n).map(|v| Some(v * v % 7)).collect();
        let found = brokerage_roles_by_chance(&topo, None, &group);
        let roles = brokerage_roles(&topo, None, &group);
        assert_eq!(found[0].sd, [0.0; 5]);
        for (mean, count) in found[0].mean.iter().zip(roles[0]) {
            near(*mean, count as f64, "the hub");
        }
        assert_eq!(found[1], RolesByChance::default());
    }
}
