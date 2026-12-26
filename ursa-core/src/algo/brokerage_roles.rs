//! Gould and Fernandez's brokerage roles (URSA-232): in which ways a node
//! stands between two others, by the groups the three are in.
//!
//! A chain is an ordered triple of distinct nodes `a → b → c` with no edge
//! `a → c`; `b` is its broker, and the groups of `a`, `b` and `c` give the
//! role ([`ROLES`]). An edge `c → a` does not matter. The graph is read as the
//! **simple directed graph**: parallel rows are one edge, and self-loops are
//! left out. A node without a group is in no chain.
//!
//! The chains are counted, not listed: a hub has as many as its in-degree
//! times its out-degree. The pairs of an in-neighbour and an out-neighbour of
//! `b`, by role, follow from how many of each are in each group. From them
//! come off the pairs of one node with itself, which are the reciprocated
//! neighbours, and the pairs joined by `a → c`, found with the triangles
//! ([`corner_sums`]). The counts are of integers, so they do not depend on the
//! threads.

use super::motifs::{blocks, pairs_of, Upper, IN, MUTUAL, OUT};
use super::triangle_corners::{corner_sums, Corners};
use crate::topology::{EdgeMask, Topology};

/// The roles, in the order of [`BrokerageRoles`]' counts, with `a → b → c`
/// the chain and `b` its broker:
///
/// - coordinator: all three in one group;
/// - itinerant (or consultant): `a` and `c` in one group, `b` in another;
/// - gatekeeper: `b` and `c` in one group, `a` in another;
/// - representative: `a` and `b` in one group, `c` in another;
/// - liaison: three groups.
pub const ROLES: [&str; 5] = [
    "coordinator",
    "itinerant",
    "gatekeeper",
    "representative",
    "liaison",
];

const COORDINATOR: usize = 0;
const ITINERANT: usize = 1;
const GATEKEEPER: usize = 2;
const REPRESENTATIVE: usize = 3;
const LIAISON: usize = 4;

/// Per node, how many chains it brokers in each of the [`ROLES`].
pub type BrokerageRoles = Vec<[u64; 5]>;

/// The role of the broker of a chain `a → b → c`, by which of the three are
/// in one group.
pub(super) fn role(ab: bool, bc: bool, ac: bool) -> usize {
    match (ab, bc, ac) {
        (true, true, _) => COORDINATOR,
        (_, _, true) => ITINERANT,
        (_, true, _) => GATEKEEPER,
        (true, _, _) => REPRESENTATIVE,
        _ => LIAISON,
    }
}

/// How three nodes divide into groups, as an index below 8: which pairs of
/// the three are in one group.
fn division(ab: bool, ac: bool, bc: bool) -> usize {
    usize::from(ab) << 2 | usize::from(ac) << 1 | usize::from(bc)
}

/// The chains `x → y → z` that an edge `x → z` closes, credited to `y` by its
/// role, on three nodes by their [`division`] and the codes of their pairs.
fn closed_chains() -> Vec<[Corners<5>; 64]> {
    let mut table = vec![[[[0; 5]; 3]; 64]; 8];
    for (ab, ac, bc) in (0..8).map(|d| (d & 4 != 0, d & 2 != 0, d & 1 != 0)) {
        let same = |x: usize, y: usize| match x + y {
            1 => ab,
            2 => ac,
            _ => bc,
        };
        let table = &mut table[division(ab, ac, bc)];
        for (codes, to) in table.iter_mut().enumerate() {
            let code = |shift: usize| (codes >> shift) as u8 & MUTUAL;
            let edge = |x: usize, y: usize| {
                let code = match x + y {
                    1 => code(4),
                    2 => code(2),
                    _ => code(0),
                };
                code & if x < y { OUT } else { IN } != 0
            };
            for (x, y, z) in [
                (0, 1, 2),
                (2, 1, 0),
                (1, 0, 2),
                (2, 0, 1),
                (0, 2, 1),
                (1, 2, 0),
            ] {
                if edge(x, y) && edge(y, z) && edge(x, z) {
                    to[y][role(same(x, y), same(y, z), same(x, z))] += 1;
                }
            }
        }
    }
    table
}

/// Per node, the chains it brokers in each role. `group` gives each node's
/// group (any number), or `None`: such a node brokers nothing, and no chain
/// starts or ends at it.
///
/// # Panics
///
/// If `group` is not one per node.
pub fn brokerage_roles(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    group: &[Option<u32>],
) -> BrokerageRoles {
    assert_eq!(group.len(), topo.n_nodes(), "one group or none per node");
    let table = closed_chains();
    let none = [[0; 5]; 3];
    let upper = Upper::build(topo, mask);
    let closed = corner_sums(&upper, |[a, b, c], codes| {
        match (group[a as usize], group[b as usize], group[c as usize]) {
            (Some(a), Some(b), Some(c)) => &table[division(a == b, a == c, b == c)][codes],
            _ => &none,
        }
    });
    drop(upper);

    let mut roles = closed;
    blocks(topo).for_each_mut(&mut roles, |nodes, roles| {
        let mut near = Vec::new();
        // The other groups' neighbours, as `group << 2 | code`.
        let mut others: Vec<u64> = Vec::new();
        for (b, roles) in nodes.zip(roles) {
            let Some(own) = group[b] else { continue };
            pairs_of(topo, mask, b as u32, &mut near, Some);
            others.clear();
            let mut same = Ends::default();
            for &pair in &near {
                let code = pair as u8 & MUTUAL;
                match group[(pair >> 2) as usize] {
                    Some(g) if g == own => same.add(code),
                    Some(g) => others.push(u64::from(g) << 2 | u64::from(code)),
                    None => {}
                }
            }
            others.sort_unstable();
            let (mut other, mut within) = (Ends::default(), 0);
            for of_group in others.chunk_by(|x, y| x >> 2 == y >> 2) {
                let mut ends = Ends::default();
                of_group.iter().for_each(|&p| ends.add(p as u8 & MUTUAL));
                within += ends.from * ends.to;
                other.from += ends.from;
                other.to += ends.to;
                other.mutual += ends.mutual;
            }
            let mut pairs = [0; 5];
            pairs[COORDINATOR] = same.from * same.to - same.mutual;
            pairs[ITINERANT] = within - other.mutual;
            pairs[GATEKEEPER] = other.from * same.to;
            pairs[REPRESENTATIVE] = same.from * other.to;
            pairs[LIAISON] = other.from * other.to - within;
            for (role, pairs) in roles.iter_mut().zip(pairs) {
                // It holds the closed ones.
                *role = pairs - *role;
            }
        }
    });
    roles
}

/// How many neighbours a node has an edge from, an edge to, and both.
#[derive(Default)]
struct Ends {
    from: u64,
    to: u64,
    mutual: u64,
}

impl Ends {
    fn add(&mut self, code: u8) {
        self.from += u64::from(code & IN != 0);
        self.to += u64::from(code & OUT != 0);
        self.mutual += u64::from(code == MUTUAL);
    }
}

#[cfg(test)]
mod tests {
    use super::super::motifs::testing::{matrix, random_graph};
    use super::*;

    #[test]
    fn counts_match_a_scan_of_all_chains() {
        for (n, m, seed) in [
            (4, 9, 7),
            (9, 30, 1),
            (30, 300, 3),
            (40, 900, 4),
            (120, 1_200, 5),
        ] {
            let (topo, mask) = random_graph(n, m, seed);
            for (mask, groups) in [(None, 1), (None, 3), (Some(&mask), 4), (None, 50)] {
                let edge = matrix(&topo, mask);
                let n = topo.n_nodes();
                // Every seventh node has none.
                let group: Vec<Option<u32>> = (0..n as u32)
                    .map(|v| (v % 7 != 6).then_some(v * 31 % 17 % groups))
                    .collect();
                let mut want = vec![[0u64; 5]; n];
                for a in 0..n {
                    for b in 0..n {
                        for c in 0..n {
                            if a == c || !edge[a][b] || !edge[b][c] || edge[a][c] {
                                continue;
                            }
                            if let (Some(x), Some(y), Some(z)) = (group[a], group[b], group[c]) {
                                let role = if x == y && y == z {
                                    0
                                } else if x == z {
                                    1
                                } else if y == z {
                                    2
                                } else if x == y {
                                    3
                                } else {
                                    4
                                };
                                want[b][role] += 1;
                            }
                        }
                    }
                }
                assert_eq!(brokerage_roles(&topo, mask, &group), want);
            }
        }
    }

    /// One chain, with the groups that make each role.
    #[test]
    fn each_role_by_its_name() {
        let chain = Topology::build(3, vec![0, 1], vec![1, 2]);
        for (name, groups) in
            ROLES
                .iter()
                .zip([[5, 5, 5], [5, 9, 5], [5, 9, 9], [5, 5, 9], [5, 9, 1]])
        {
            let found = brokerage_roles(&chain, None, &groups.map(Some));
            let want = ROLES.map(|r| u64::from(r == *name));
            assert_eq!(found, [[0; 5], want, [0; 5]], "{name}");
        }
    }
}
