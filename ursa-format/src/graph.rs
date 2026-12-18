//! A plain in-memory graph for the writer to read from, and the node orders
//! a writer can choose.
//!
//! The writer takes anything that gives a node's sorted neighbours
//! ([`Neighbors`]): the [`Csr`] here, the engine's own topology (the
//! `ursa-core` feature), or a snapshot's merged view (compaction).

use crate::error::{invalid, Result};
use crate::keys::{mix64, Keys};

/// A graph a node at a time: what the writer reads.
pub trait Neighbors {
    /// The size of the node id space.
    fn n_nodes(&self) -> u32;

    /// Append `v`'s neighbours to `out`, in ascending order, a neighbour
    /// once per parallel edge.
    fn neighbors(&self, v: u32, out: &mut Vec<u32>) -> Result<()>;
}

/// Compressed sparse rows: `targets[offsets[v]..offsets[v + 1]]` are node
/// `v`'s neighbours, ascending.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Csr {
    pub offsets: Vec<u64>,
    pub targets: Vec<u32>,
}

impl Csr {
    /// A graph of `n` nodes and no edges.
    pub fn empty(n: u32) -> Csr {
        Csr {
            offsets: vec![0; n as usize + 1],
            targets: Vec::new(),
        }
    }

    /// The graph of the edges `src[i] -> dst[i]` over `n` nodes. Parallel
    /// edges are kept.
    pub fn from_pairs(n: u32, src: &[u32], dst: &[u32]) -> Result<Csr> {
        if src.len() != dst.len() {
            return Err(invalid!("sources and destinations differ in length"));
        }
        let mut offsets = vec![0u64; n as usize + 1];
        for (&s, &d) in src.iter().zip(dst) {
            if s >= n || d >= n {
                return Err(invalid!("edge {s} -> {d} names a node outside 0..{n}"));
            }
            offsets[s as usize + 1] += 1;
        }
        for v in 0..n as usize {
            offsets[v + 1] += offsets[v];
        }
        let mut at = offsets.clone();
        let mut targets = vec![0u32; src.len()];
        for (&s, &d) in src.iter().zip(dst) {
            targets[at[s as usize] as usize] = d;
            at[s as usize] += 1;
        }
        for v in 0..n as usize {
            targets[offsets[v] as usize..offsets[v + 1] as usize].sort_unstable();
        }
        Ok(Csr { offsets, targets })
    }

    /// [`Csr::from_pairs`] of a list of `(source, destination)` pairs.
    pub fn from_edges(n: u32, edges: &[(u32, u32)]) -> Result<Csr> {
        let (src, dst): (Vec<u32>, Vec<u32>) = edges.iter().copied().unzip();
        Csr::from_pairs(n, &src, &dst)
    }

    /// The number of nodes.
    pub fn n(&self) -> u32 {
        (self.offsets.len() - 1) as u32
    }

    /// The number of edges.
    pub fn n_edges(&self) -> u64 {
        self.targets.len() as u64
    }

    /// Node `v`'s neighbours.
    pub fn of(&self, v: u32) -> &[u32] {
        &self.targets[self.offsets[v as usize] as usize..self.offsets[v as usize + 1] as usize]
    }

    /// Node `v`'s degree.
    pub fn degree(&self, v: u32) -> u64 {
        self.offsets[v as usize + 1] - self.offsets[v as usize]
    }

    /// The graph with every edge reversed.
    pub fn transpose(&self) -> Csr {
        let n = self.n();
        let mut offsets = vec![0u64; n as usize + 1];
        for &t in &self.targets {
            offsets[t as usize + 1] += 1;
        }
        for v in 0..n as usize {
            offsets[v + 1] += offsets[v];
        }
        let mut at = offsets.clone();
        let mut targets = vec![0u32; self.targets.len()];
        // Sources ascend, so each node's in-neighbours come out sorted.
        for v in 0..n {
            for &t in self.of(v) {
                targets[at[t as usize] as usize] = v;
                at[t as usize] += 1;
            }
        }
        Csr { offsets, targets }
    }

    /// The same graph with node `v` renumbered `new_of_old[v]`.
    pub fn permuted(&self, new_of_old: &[u32]) -> Csr {
        let n = self.n();
        let mut old_of_new = vec![0u32; n as usize];
        for (old, &new) in new_of_old.iter().enumerate() {
            old_of_new[new as usize] = old as u32;
        }
        let mut offsets = Vec::with_capacity(n as usize + 1);
        let mut targets = Vec::with_capacity(self.targets.len());
        offsets.push(0u64);
        for &old in &old_of_new {
            let at = targets.len();
            targets.extend(self.of(old).iter().map(|&t| new_of_old[t as usize]));
            targets[at..].sort_unstable();
            offsets.push(targets.len() as u64);
        }
        Csr { offsets, targets }
    }
}

impl Neighbors for Csr {
    fn n_nodes(&self) -> u32 {
        self.n()
    }

    fn neighbors(&self, v: u32, out: &mut Vec<u32>) -> Result<()> {
        out.extend_from_slice(self.of(v));
        Ok(())
    }
}

/// `keys` with key `v` moved to `new_of_old[v]`.
pub fn permute_keys(keys: &Keys, new_of_old: &[u32]) -> Keys {
    let mut old_of_new = vec![0u32; new_of_old.len()];
    for (old, &new) in new_of_old.iter().enumerate() {
        old_of_new[new as usize] = old as u32;
    }
    let mut out = Keys::empty(keys.key_type());
    for &old in &old_of_new {
        out.push(keys.get(old as usize)).expect("the same key type");
    }
    out
}

/// A node order a writer can lay a graph out in. Any order gives a correct
/// file; the order decides how many pages a neighbourhood touches and how
/// small the neighbour gaps are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// The ids as given.
    Given,
    /// By in-degree, highest first (the engine's `NodeOrder::InDegree`).
    InDegree,
    /// Breadth-first from the node of highest degree, over the undirected
    /// graph, component by component.
    Bfs,
    /// The `hot` nodes of highest in-degree first; then the rest grouped by
    /// community (label propagation, `sweeps` sweeps), the communities
    /// largest first, each by in-degree.
    HotCommunity { hot: u32, sweeps: u32 },
}

impl Order {
    /// The name recorded in a file's metadata.
    pub fn name(&self) -> &'static str {
        match self {
            Order::Given => "given",
            Order::InDegree => "in-degree",
            Order::Bfs => "bfs",
            Order::HotCommunity { .. } => "hot-community",
        }
    }

    /// The number of hot nodes the order puts first.
    pub fn hot(&self, n: u32) -> u32 {
        match self {
            Order::HotCommunity { hot, .. } => (*hot).min(n),
            _ => 0,
        }
    }

    /// The permutation `new_of_old` of the graph `out` (with its transpose
    /// `inc`) under this order. Deterministic.
    pub fn permutation(&self, out: &Csr, inc: &Csr) -> Vec<u32> {
        let n = out.n();
        let rank_to_perm = |seq: &[u32]| {
            let mut new_of_old = vec![0u32; n as usize];
            for (new, &old) in seq.iter().enumerate() {
                new_of_old[old as usize] = new as u32;
            }
            new_of_old
        };
        match *self {
            Order::Given => (0..n).collect(),
            Order::InDegree => {
                let mut seq: Vec<u32> = (0..n).collect();
                seq.sort_by_key(|&v| (std::cmp::Reverse(inc.degree(v)), v));
                rank_to_perm(&seq)
            }
            Order::Bfs => rank_to_perm(&bfs_sequence(out, inc)),
            Order::HotCommunity { hot, sweeps } => {
                let label = label_propagation(out, inc, sweeps);
                let mut size = vec![0u32; n as usize];
                for &l in &label {
                    size[l as usize] += 1;
                }
                let mut by_in: Vec<u32> = (0..n).collect();
                by_in.sort_by_key(|&v| (std::cmp::Reverse(inc.degree(v)), v));
                let hot = hot.min(n) as usize;
                let mut seq: Vec<u32> = by_in[..hot].to_vec();
                let mut rest: Vec<u32> = by_in[hot..].to_vec();
                rest.sort_by_key(|&v| {
                    let l = label[v as usize];
                    (
                        std::cmp::Reverse(size[l as usize]),
                        l,
                        std::cmp::Reverse(inc.degree(v)),
                        v,
                    )
                });
                seq.extend(rest);
                rank_to_perm(&seq)
            }
        }
    }
}

/// The nodes in breadth-first order over the undirected graph, each
/// component from its node of highest degree.
fn bfs_sequence(out: &Csr, inc: &Csr) -> Vec<u32> {
    let n = out.n();
    let mut by_degree: Vec<u32> = (0..n).collect();
    by_degree.sort_by_key(|&v| (std::cmp::Reverse(out.degree(v) + inc.degree(v)), v));
    let mut seen = vec![false; n as usize];
    let mut seq = Vec::with_capacity(n as usize);
    for &root in &by_degree {
        if seen[root as usize] {
            continue;
        }
        seen[root as usize] = true;
        seq.push(root);
        let mut head = seq.len() - 1;
        while head < seq.len() {
            let v = seq[head];
            head += 1;
            for &u in out.of(v).iter().chain(inc.of(v)) {
                if !seen[u as usize] {
                    seen[u as usize] = true;
                    seq.push(u);
                }
            }
        }
    }
    seq
}

/// Community labels by label propagation over the undirected graph: in each
/// sweep every node, in id order, takes the label most common among its
/// neighbours (its own current state seen at once, so a sweep converges
/// faster than a synchronous round). Ties go to the label with the smallest
/// mixed hash, which changes by sweep, so no label wins ties throughout.
///
/// A stand-in for the stronger community orders (Rabbit order, Louvain then
/// sort): cheap, deterministic and good enough to measure what a community
/// order buys.
pub fn label_propagation(out: &Csr, inc: &Csr, sweeps: u32) -> Vec<u32> {
    let n = out.n();
    // No community may pass this size. Without a cap the labels of the few
    // very popular nodes flood a heavy-tailed graph and everything ends in
    // one community, which orders nothing.
    let cap = (n / 256).max(1024);
    let mut label: Vec<u32> = (0..n).collect();
    let mut size: Vec<u32> = vec![1; n as usize];
    let mut scratch: Vec<u32> = Vec::new();
    for sweep in 0..sweeps {
        let mut changed = 0u64;
        for v in 0..n {
            scratch.clear();
            scratch.extend(
                out.of(v)
                    .iter()
                    .chain(inc.of(v))
                    .map(|&u| label[u as usize]),
            );
            if scratch.is_empty() {
                continue;
            }
            scratch.sort_unstable();
            let own = label[v as usize];
            let mut best = (0usize, u64::MAX, own);
            let mut i = 0;
            while i < scratch.len() {
                let l = scratch[i];
                let mut j = i;
                while j < scratch.len() && scratch[j] == l {
                    j += 1;
                }
                let tie = mix64(u64::from(l) ^ (u64::from(sweep) << 32));
                let open = l == own || size[l as usize] < cap;
                if open && (j - i > best.0 || (j - i == best.0 && tie < best.1)) {
                    best = (j - i, tie, l);
                }
                i = j;
            }
            if best.2 != own {
                size[own as usize] -= 1;
                size[best.2 as usize] += 1;
                label[v as usize] = best.2;
                changed += 1;
            }
        }
        if changed == 0 {
            break;
        }
    }
    label
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csr_builds_sorts_and_transposes() {
        let g = Csr::from_edges(4, &[(0, 3), (0, 1), (2, 0), (0, 1), (3, 3)]).unwrap();
        assert_eq!(g.of(0), &[1, 1, 3]);
        assert_eq!(g.of(1), &[] as &[u32]);
        assert_eq!(g.of(3), &[3]);
        let t = g.transpose();
        assert_eq!(t.of(1), &[0, 0]);
        assert_eq!(t.of(3), &[0, 3]);
        assert_eq!(t.transpose(), g);
        assert!(Csr::from_edges(2, &[(0, 2)]).is_err());
    }

    #[test]
    fn every_order_is_a_permutation_that_keeps_the_graph() {
        let edges: Vec<(u32, u32)> = (0..400u32)
            .map(|i| ((i * 7) % 50, (i * 13 + i / 7) % 50))
            .collect();
        let g = Csr::from_edges(50, &edges).unwrap();
        let t = g.transpose();
        for order in [
            Order::Given,
            Order::InDegree,
            Order::Bfs,
            Order::HotCommunity { hot: 5, sweeps: 4 },
        ] {
            let p = order.permutation(&g, &t);
            let mut seen = p.clone();
            seen.sort_unstable();
            assert_eq!(seen, (0..50).collect::<Vec<u32>>(), "{order:?}");
            let h = g.permuted(&p);
            let mut back: Vec<(u32, u32)> = Vec::new();
            let mut inv = [0u32; 50];
            for (old, &new) in p.iter().enumerate() {
                inv[new as usize] = old as u32;
            }
            for v in 0..50 {
                for &u in h.of(v) {
                    back.push((inv[v as usize], inv[u as usize]));
                }
            }
            back.sort_unstable();
            let mut want = edges.clone();
            want.sort_unstable();
            assert_eq!(back, want, "{order:?}");
        }
    }
}
