//! The communities a graph falls into, found to colour its drawing by.

use ursa_core::algo::louvain;
use ursa_core::topology::{Topology, UndirectedCsr};

/// A graph falls into communities from this modularity up.
const LEAST_MODULARITY: f64 = 0.3;

/// The communities that get a colour hold this share of the edges' ends, or
/// none does: most of the drawing would be the grey of the others.
const LEAST_COLORED: f64 = 0.5;

/// Each node's community, for colours: the `most` largest of Louvain's
/// numbered by size from 0, and `most` for any other. `None` for a graph
/// that does not fall into communities, or into many small ones, whose
/// colours would say nothing.
pub fn colors(adj: &UndirectedCsr, most: usize) -> Option<Vec<u32>> {
    let n = adj.offsets.len() - 1;
    let (mut src, mut dst) = (Vec::new(), Vec::new());
    src.reserve_exact(adj.targets.len() / 2);
    dst.reserve_exact(adj.targets.len() / 2);
    for u in 0..n as u32 {
        for &v in adj.neighbors(u) {
            if u < v {
                src.push(u);
                dst.push(v);
            }
        }
    }
    if src.is_empty() {
        return None;
    }
    let topo = Topology::build(n, src, dst);
    let labels = louvain(&topo, None, 1.0, None, false);
    drop(topo);
    let found = labels.iter().map(|&c| c as usize + 1).max()?;
    // Modularity, from the adjacency: each edge is in it twice.
    let (mut inside, mut volume) = (0u64, vec![0u64; found]);
    let mut size = vec![0u64; found];
    for u in 0..n {
        let c = labels[u];
        size[c as usize] += 1;
        let near = adj.neighbors(u as u32);
        volume[c as usize] += near.len() as u64;
        inside += near.iter().filter(|&&v| labels[v as usize] == c).count() as u64;
    }
    let all: f64 = volume.iter().sum::<u64>() as f64;
    let expected: f64 = volume.iter().map(|&v| (v as f64 / all).powi(2)).sum();
    if inside as f64 / all - expected < LEAST_MODULARITY {
        return None;
    }
    let mut largest: Vec<u32> = (0..found as u32).collect();
    largest.sort_unstable_by_key(|&c| (std::cmp::Reverse(volume[c as usize]), c));
    let colored: u64 = largest.iter().take(most).map(|&c| volume[c as usize]).sum();
    if (colored as f64) < LEAST_COLORED * all {
        return None;
    }
    let mut color = vec![most as u32; found];
    for (i, &c) in largest.iter().take(most).enumerate() {
        if size[c as usize] > 1 {
            color[c as usize] = i as u32;
        }
    }
    Some(labels.into_iter().map(|c| color[c as usize]).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn communities_are_numbered_by_size_and_the_rest_are_other() {
        // Cliques of 9, 7, 5 and 3 nodes in a ring.
        let (mut src, mut dst, mut first) = (Vec::new(), Vec::new(), Vec::new());
        let mut n = 0u32;
        for size in [5, 9, 3, 7] {
            first.push(n);
            for a in n..n + size {
                for b in a + 1..n + size {
                    src.push(a);
                    dst.push(b);
                }
            }
            n += size;
        }
        for i in 0..4 {
            src.push(first[i]);
            dst.push(first[(i + 1) % 4]);
        }
        let adj = UndirectedCsr::from_edges(n as usize, &src, &dst);
        let c = colors(&adj, 3).expect("cliques are communities");
        let of = |i: usize| c[first[i] as usize + 1];
        assert_eq!([of(0), of(1), of(2), of(3)], [2, 0, 3, 1]);
    }

    #[test]
    fn many_small_communities_are_not_told_apart() {
        // Forty triangles in a ring: three communities are little of it.
        let triangle = |t: u32| {
            [
                (3 * t, 3 * t + 1),
                (3 * t + 1, 3 * t + 2),
                (3 * t, 3 * t + 2),
            ]
        };
        let edges = (0..40).flat_map(triangle);
        let ring = (0..40).map(|t| (3 * t, 3 * ((t + 1) % 40)));
        let (src, dst): (Vec<u32>, Vec<u32>) = edges.chain(ring).unzip();
        let adj = UndirectedCsr::from_edges(120, &src, &dst);
        assert_eq!(colors(&adj, 3), None);
        assert!(colors(&adj, 40).is_some());
    }

    #[test]
    fn a_clique_has_no_communities_to_show() {
        let pairs = (0..12u32).flat_map(|a| (a + 1..12).map(move |b| (a, b)));
        let (src, dst): (Vec<u32>, Vec<u32>) = pairs.unzip();
        let adj = UndirectedCsr::from_edges(12, &src, &dst);
        assert_eq!(colors(&adj, 8), None);
        assert_eq!(colors(&UndirectedCsr::from_edges(5, &[], &[]), 8), None);
    }
}
