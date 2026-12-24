//! The minimum node cut between two sets of nodes: the fewest other nodes
//! whose removal leaves no path from any source to any target.
//!
//! By Menger's theorem their number is that of the paths from the sources to
//! the targets that share no node in between, a maximum flow in which each
//! node carries at most 1 (Even and Tarjan's reduction, which NetworkX's
//! `minimum_node_cut` and igraph's `vertex_connectivity` run). Each node is
//! split in two, an arc of capacity 1 from the half its edges enter to the
//! half they leave, and every edge is an arc of unlimited capacity, so a
//! minimum cut is made of split nodes only. The flow is `flow.rs`'s Dinic's
//! algorithm, which on such a network takes `O(sqrt(n))` phases of `O(m)`.
//!
//! The cut is read off the residual graph as `min_cut`'s is: of the minimum
//! cuts, the one nearest the targets. It does not depend on which maximum flow
//! was found, so neither on the numbering of the nodes nor on threads.
//!
//! An edge from a source straight to a target leaves nothing to remove, and
//! is an error.

use super::edge_betweenness::kept_ends;
use super::flow::{endpoints, FlowError, Residual};
use crate::topology::{Direction, EdgeMask, Topology};

/// The fewest nodes, none of them among `sources` or `targets`, whose removal
/// leaves no path from a source to a target along the edges `mask` keeps, read
/// in `direction`; in node order (that of their original ids). Empty when
/// there is no path already, or no source or target. Parallel rows and
/// self-loops change nothing.
///
/// # Errors
///
/// [`FlowError::SameNode`] or [`FlowError::SharedNode`] if a node is both a
/// source and a target, [`FlowError::Adjacent`] if an edge joins a source to a
/// target.
pub fn min_node_cut(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    sources: &[u32],
    targets: &[u32],
    direction: Direction,
) -> Result<Vec<u32>, FlowError> {
    let (sources, targets) = endpoints(sources, targets)?;
    if sources.is_empty() || targets.is_empty() {
        return Ok(Vec::new());
    }
    #[derive(Clone, Copy, PartialEq)]
    enum Role {
        Source,
        Target,
        Between,
    }
    let n = topo.n_nodes();
    let mut role = vec![Role::Between; n];
    for &s in &sources {
        role[s as usize] = Role::Source;
    }
    for &t in &targets {
        role[t as usize] = Role::Target;
    }
    // Node `v` is entered at `v` and left at `n + v`; the sources are one
    // node and the targets another.
    let half = n as u32;
    let (s, t) = (2 * half, 2 * half + 1);
    let mut arcs = Vec::new();
    for (u, v) in kept_ends(topo, mask) {
        if u == v {
            // A self-loop, or a row left out.
            continue;
        }
        let ways: &[(u32, u32)] = match direction {
            Direction::Out => &[(u, v)],
            Direction::In => &[(v, u)],
            Direction::Both => &[(u, v), (v, u)],
        };
        for &(a, b) in ways {
            let tail = match role[a as usize] {
                Role::Source => s,
                // A path need not go on from a target, or come back to a
                // source: a shorter one starts or ends there.
                Role::Target => continue,
                Role::Between => half + a,
            };
            let head = match role[b as usize] {
                Role::Source => continue,
                Role::Target if tail == s => {
                    return Err(FlowError::Adjacent {
                        source: a,
                        target: b,
                    })
                }
                Role::Target => t,
                Role::Between => b,
            };
            arcs.push((tail, head, f64::INFINITY, 0.0));
        }
    }
    let between = (0..half).filter(|&v| role[v as usize] == Role::Between);
    arcs.extend(between.map(|v| (v, half + v, 1.0, 0.0)));
    let mut residual = Residual::new(2 * n + 2, &arcs, false);
    drop(arcs);
    loop {
        let mut level = residual.levels(s, |c| c > 0.0);
        if level[t as usize] < 0 {
            break;
        }
        residual.blocking_flow(s, t, &mut level);
    }
    let reaches = residual.reaching(t);
    let mut cut: Vec<u32> = (0..half)
        .filter(|&v| {
            role[v as usize] == Role::Between
                && !reaches[v as usize]
                && reaches[(half + v) as usize]
        })
        .collect();
    cut.sort_unstable_by_key(|&v| topo.original_id(v));
    Ok(cut)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::topology::NodeOrder;

    /// Whether some source reaches some target without the nodes in `gone`.
    fn joined(rows: &[(u32, u32)], s: &[u32], t: &[u32], d: Direction, gone: u32) -> bool {
        let mut seen: u32 = s.iter().map(|&v| 1 << v).sum();
        loop {
            let mut next = seen;
            for &(u, v) in rows {
                let mut step = |a: u32, b: u32| {
                    if next >> a & 1 == 1 && gone >> b & 1 == 0 {
                        next |= 1 << b;
                    }
                };
                if d != Direction::In {
                    step(u, v);
                }
                if d != Direction::Out {
                    step(v, u);
                }
            }
            if next == seen {
                return t.iter().any(|&v| seen >> v & 1 == 1);
            }
            seen = next;
        }
    }

    /// Against every subset of the other nodes, on small random multigraphs.
    #[test]
    fn matches_brute_force() {
        let mut x = 88172645463325252u64;
        let mut next = move |k: u32| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x % u64::from(k)) as u32
        };
        let (mut cuts, mut adjacent) = (0, 0);
        for case in 0..600 {
            let n = 4 + next(5);
            let m = next(3 * n);
            let rows: Vec<(u32, u32)> = (0..m).map(|_| (next(n), next(n))).collect();
            let (s, t) = match case % 3 {
                0 => (vec![0, 1], vec![2, 2, 3]),
                _ => (vec![0], vec![1]),
            };
            let (src, dst): (Vec<u32>, Vec<u32>) = rows.iter().copied().unzip();
            let plain = Topology::build(n as usize, src.clone(), dst.clone());
            let moved = Topology::build_ordered(n as usize, src, dst, NodeOrder::InDegree);
            for d in [Direction::Out, Direction::In, Direction::Both] {
                let got = min_node_cut(&plain, None, &s, &t, d);
                let node = |v: &[u32]| -> Vec<u32> {
                    v.iter().map(|&v| moved.node_of_original(v)).collect()
                };
                let other = min_node_cut(&moved, None, &node(&s), &node(&t), d);
                let ends: u32 = s.iter().chain(&t).fold(0, |b, &v| b | 1 << v);
                let best = (0..1u32 << n)
                    .filter(|gone| gone & ends == 0 && !joined(&rows, &s, &t, d, *gone))
                    .map(u32::count_ones)
                    .min();
                match best {
                    None => {
                        assert!(matches!(got, Err(FlowError::Adjacent { .. })), "{rows:?}");
                        assert!(matches!(other, Err(FlowError::Adjacent { .. })));
                        adjacent += 1;
                    }
                    Some(best) => {
                        let got = got.unwrap();
                        assert_eq!(got.len() as u32, best, "{rows:?} {d:?}");
                        let gone = got.iter().fold(0, |b, &v| b | 1 << v);
                        assert!(gone & ends == 0 && !joined(&rows, &s, &t, d, gone));
                        assert_eq!(node(&got), other.unwrap());
                        cuts += usize::from(best > 0);
                    }
                }
            }
        }
        assert!(cuts > 200 && adjacent > 200, "{cuts} {adjacent}");
    }

    /// Of the minimum cuts the nearest the target, and the errors.
    #[test]
    fn nearest_the_target() {
        let t = Topology::build(5, vec![0, 1, 2, 3, 3], vec![1, 2, 3, 4, 4]);
        let cut = |s: &[u32], d: &[u32], dir| min_node_cut(&t, None, s, d, dir);
        assert_eq!(cut(&[0], &[4], Direction::Out), Ok(vec![3]));
        assert_eq!(cut(&[4], &[0], Direction::In), Ok(vec![1]));
        assert_eq!(cut(&[4], &[0], Direction::Out), Ok(vec![]));
        assert_eq!(cut(&[], &[0], Direction::Out), Ok(vec![]));
        assert_eq!(cut(&[1], &[1], Direction::Out), Err(FlowError::SameNode));
        assert_eq!(
            cut(&[1, 2], &[2], Direction::Out),
            Err(FlowError::SharedNode)
        );
        assert_eq!(
            cut(&[2], &[3], Direction::Out),
            Err(FlowError::Adjacent {
                source: 2,
                target: 3
            })
        );
    }
}
