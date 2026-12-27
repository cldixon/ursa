//! What each triangle of the simple directed graph gives its three corners
//! (URSA-232), summed per node: the pass the directed clustering
//! coefficients and the brokerage roles share.
//!
//! The nodes are found as [`super::directed_triangles`] finds them, over the
//! same lists ([`Upper`]): once each, at the corner of lowest rank, by the
//! forward algorithm. The sums are of integers, so they are the same on any
//! number of threads.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;

use super::motifs::Upper;

/// What a triangle gives its corners `a`, `b` and `c`.
pub(super) type Corners<const K: usize> = [[u64; K]; 3];

/// The codes of a triangle's three pairs as an index below 64, `ab` and `ac`
/// read from `a` and `bc` from `b`.
#[inline(always)]
pub(super) fn codes_index(ab: u8, ac: u8, bc: u8) -> usize {
    usize::from(ab) << 4 | usize::from(ac) << 2 | usize::from(bc)
}

/// Per node, the sum over the triangles it is in of what `credit` gives it.
/// `credit` is asked with the three nodes and the codes of their pairs
/// ([`codes_index`]).
pub(super) fn corner_sums<'c, const K: usize>(
    upper: &Upper,
    credit: impl Fn([u32; 3], usize) -> &'c Corners<K> + Sync + Send,
) -> Vec<[u64; K]> {
    let n = upper.n_ranks();
    let sums: Vec<[AtomicU64; K]> = (0..n)
        .map(|_| std::array::from_fn(|_| AtomicU64::new(0)))
        .collect();
    // For each rank, its place in the list being read, plus one: 4 bytes a
    // node for each thread.
    let pool = Mutex::new(Vec::<Vec<u32>>::new());
    upper.blocks().for_each(|ranks| {
        let table = pool.lock().unwrap().pop();
        let mut place = table.unwrap_or_else(|| vec![0u32; n]);
        // What the node being read found, by entry of its list.
        let mut found: Vec<[u64; K]> = Vec::new();
        for a in ranks {
            let (near, codes) = upper.of(a);
            if near.len() < 2 {
                continue;
            }
            for (i, &b) in near.iter().enumerate() {
                place[b as usize] = i as u32 + 1;
            }
            found.clear();
            found.resize(near.len(), [0; K]);
            let node_a = upper.order[a];
            let mut at_a = [0u64; K];
            for (i, (&b, &ab)) in near.iter().zip(codes).enumerate() {
                let node_b = upper.order[b as usize];
                let mut at_b = [0u64; K];
                let (of_b, codes_b) = upper.of(b as usize);
                for (&c, &bc) in of_b.iter().zip(codes_b) {
                    let p = place[c as usize] as usize;
                    if p != 0 {
                        let nodes = [node_a, node_b, upper.order[c as usize]];
                        let [to_a, to_b, to_c] = credit(nodes, codes_index(ab, codes[p - 1], bc));
                        add(&mut at_a, to_a);
                        add(&mut at_b, to_b);
                        add(&mut found[p - 1], to_c);
                    }
                }
                add(&mut found[i], &at_b);
            }
            for &b in near {
                place[b as usize] = 0;
            }
            let ends = std::iter::once((node_a, &at_a))
                .chain(near.iter().map(|&b| upper.order[b as usize]).zip(&found));
            for (v, sum) in ends {
                for (total, &x) in sums[v as usize].iter().zip(sum) {
                    if x > 0 {
                        total.fetch_add(x, Relaxed);
                    }
                }
            }
        }
        pool.lock().unwrap().push(place);
    });
    sums.into_iter()
        .map(|s| s.map(AtomicU64::into_inner))
        .collect()
}

#[inline(always)]
fn add<const K: usize>(sum: &mut [u64; K], more: &[u64; K]) {
    for (s, m) in sum.iter_mut().zip(more) {
        *s += m;
    }
}
