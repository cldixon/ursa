//! VoteRank (Zhang et al. 2016): spreaders far apart, by election (URSA-198).
//!
//! In each round every node votes for its neighbours (directed: for the nodes
//! with an edge to it) with its voting ability, 1 at first. The node with the
//! most votes is elected; it votes no more, and the nodes it got its votes
//! from lose `1 / average degree` of their ability, down to 0. The rounds end
//! once no node gets a vote.
//!
//! This is `nx.voterank` to the bit, on the `nx.Graph` or `nx.DiGraph` of the
//! rows: parallel rows are one edge; a self-loop is a vote for oneself, twice
//! when undirected, where it also adds 2 to the degree; a tie goes to the node
//! first in the graph's order. The votes are floats, and which of two equal
//! sums rounds higher depends on the order they are added in, so they are
//! added in NetworkX's: a node's voters by the row that first joins them, but
//! when undirected those earlier in the graph's order than the node before
//! that, in that order.
//!
//! Abilities only fall, and so do sums of them added in a fixed order: a
//! node's last count is a bound on its votes. So the counts sit in a heap, and
//! a round counts again only at its top, until a count that was still right.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use super::bfs::TotalF64;
use crate::parallel::*;
use crate::topology::{Direction, EdgeMask, Topology};

/// The nodes that vote for `v`, each once, in the order their votes are added.
fn voters(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    direction: Direction,
    v: u32,
    found: &mut Vec<(u32, u32, bool)>,
) {
    found.clear();
    let mut read = |u: u32, e: u32| {
        if mask.is_none_or(|m| m.keep(e)) {
            found.push((u, e, true));
        }
    };
    if direction != Direction::In {
        topo.out().for_each_neighbor_row(v, &mut read);
    }
    if direction != Direction::Out {
        topo.incoming().for_each_neighbor_row(v, &mut read);
    }
    // The first row of each.
    found.sort_unstable();
    found.dedup_by_key(|x| x.0);
    if direction == Direction::Both {
        let id = topo.original_id(v);
        for (u, key, later) in found.iter_mut() {
            let other = topo.original_id(*u);
            if other < id {
                (*key, *later) = (other, false);
            }
        }
    }
    found.sort_unstable_by_key(|&(_, key, later)| (later, key));
}

/// The nodes elected, in order: at most `k`, or as many as get a vote. `n` is
/// how many nodes the graph has, those left out by `mask` not counted.
pub fn voterank(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    n: usize,
    k: Option<u32>,
    direction: Direction,
) -> Vec<u32> {
    // Built here, not inside a worker.
    if direction != Direction::In {
        let _ = &topo.out().edge_ids[..];
    }
    if direction != Direction::Out {
        let _ = &topo.incoming().edge_ids[..];
    }
    let twice = |u: u32, v: u32| u == v && direction == Direction::Both;
    let degree: Vec<u32> = (0..topo.n_nodes() as u32)
        .into_par_iter()
        .map_init(Vec::new, |found, v| {
            voters(topo, mask, direction, v, found);
            found.len() as u32 + u32::from(found.iter().any(|x| twice(x.0, v)))
        })
        .collect();
    let total: u64 = degree.iter().map(|&d| u64::from(d)).sum();
    let lost = 1.0 / (total as f64 / n as f64);
    let mut ability = vec![1.0f64; topo.n_nodes()];
    let mut heap: BinaryHeap<(TotalF64, Reverse<u32>)> = degree
        .iter()
        .enumerate()
        .filter(|(_, &d)| d > 0)
        .map(|(v, &d)| (TotalF64(f64::from(d)), Reverse(topo.original_id(v as u32))))
        .collect();
    let most = k.map_or(usize::MAX, |k| k as usize);
    let mut elected = Vec::new();
    let mut found = Vec::new();
    while elected.len() < most {
        let Some((TotalF64(last), Reverse(id))) = heap.pop() else {
            break;
        };
        let v = topo.node_of_original(id);
        voters(topo, mask, direction, v, &mut found);
        let mut votes = 0.0;
        for &(u, _, _) in &found {
            votes += ability[u as usize];
            if twice(u, v) {
                votes += ability[u as usize];
            }
        }
        if votes < last {
            if votes > 0.0 {
                heap.push((TotalF64(votes), Reverse(id)));
            }
            continue;
        }
        elected.push(v);
        for &(u, _, _) in &found {
            ability[u as usize] = (ability[u as usize] - lost).max(0.0);
        }
        ability[v as usize] = 0.0;
    }
    elected
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_star_and_a_path() {
        // 0 is the hub of 1..=4; 5 - 6 - 7 apart; 8 alone.
        let t = Topology::build(9, vec![0, 0, 0, 0, 5, 6], vec![1, 2, 3, 4, 6, 7]);
        // Average degree 12 / 9: the voters of the elected keep 1/4.
        assert_eq!(voterank(&t, None, 9, None, Direction::Both)[..2], [0, 6]);
        assert_eq!(voterank(&t, None, 9, Some(1), Direction::Both), [0]);
        // Directed, 0, 5 and 6 get votes, from the nodes they point at.
        assert_eq!(voterank(&t, None, 9, None, Direction::Out), [0, 5, 6]);
        let none = Topology::build(3, vec![], vec![]);
        assert!(voterank(&none, None, 3, None, Direction::Both).is_empty());
        let none = Topology::build(0, vec![], vec![]);
        assert!(voterank(&none, None, 0, None, Direction::Out).is_empty());
    }
}
