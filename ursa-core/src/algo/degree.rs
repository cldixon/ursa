//! Degree — the simplest kernel, and the smoke test for the whole stack.

use crate::blocks::Blocks;
use crate::parallel::*;
use crate::topology::{Adjacency, Direction, EdgeMask, Topology};

/// The nodes one task of the unmasked loop fills: each is a row length or
/// two, so the tasks are cut by node count.
const CHUNK: usize = 1 << 16;

/// Per-node degree in the requested direction, dense-indexed (`result[u]` is the
/// degree of dense node `u`).
///
/// - `Out`  — number of outgoing edges (CSR row length).
/// - `In`   — number of incoming edges (builds the transpose on first use).
/// - `Both` — out + in. Self-loops are counted once per direction (i.e. twice in
///   `Both`), consistent with treating multiplicity as rows.
///
/// With a subgraph `mask`, only kept edges count — the O(1) CSR row length gives
/// way to an O(degree) scan that tallies unmasked incident rows.
///
/// Each node's count is independent and written to its own slot, so the loop
/// runs in parallel and the result is that of a serial pass.
pub fn degree(topo: &Topology, mask: Option<&EdgeMask>, dir: Direction) -> Vec<u32> {
    let n = topo.n_nodes();
    // Resolve the transpose before the parallel loop, so it is built (in
    // parallel) here rather than lazily by the first worker that needs it.
    let out = (dir != Direction::In).then(|| topo.out());
    let inc = (dir != Direction::Out).then(|| topo.incoming());
    let mut degrees = vec![0u32; n];
    let Some(m) = mask else {
        let deg = |u: u32| out.map_or(0, |a| a.degree(u)) + inc.map_or(0, |a| a.degree(u));
        degrees
            .par_chunks_mut(CHUNK)
            .enumerate()
            .for_each(|(c, slots)| {
                for (i, slot) in slots.iter_mut().enumerate() {
                    *slot = deg((c * CHUNK + i) as u32);
                }
            });
        return degrees;
    };
    // The mask reads the edge ids: build them here too, for the same reason.
    for adj in out.iter().chain(&inc) {
        adj.edge_ids.get();
    }
    // Masked degree of node `u` in one adjacency: count its kept incident rows.
    let masked_deg = |adj: &Adjacency, u: u32| -> u32 {
        adj.edge_ids(u).iter().filter(|&&e| m.keep(e)).count() as u32
    };
    // Blocks of about equal degree in `dir`: a node costs its rows.
    let blocks = Blocks::new(n, |u| {
        out.map_or(0, |a| a.offsets[u]) + inc.map_or(0, |a| a.offsets[u])
    });
    blocks.for_each_mut(&mut degrees, |nodes, slots| {
        for (u, slot) in nodes.zip(slots) {
            let u = u as u32;
            *slot = out.map_or(0, |a| masked_deg(a, u)) + inc.map_or(0, |a| masked_deg(a, u));
        }
    });
    degrees
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directions() {
        // 0->1, 0->2, 1->2, 2->0
        let t = Topology::build(3, vec![0, 0, 1, 2], vec![1, 2, 2, 0]);
        assert_eq!(degree(&t, None, Direction::Out), vec![2, 1, 1]);
        assert_eq!(degree(&t, None, Direction::In), vec![1, 1, 2]);
        assert_eq!(degree(&t, None, Direction::Both), vec![3, 2, 3]);
    }

    #[test]
    fn masked_degree_counts_only_kept_edges() {
        use crate::topology::EdgeMask;
        // rows: 0=(0->1), 1=(0->2), 2=(1->2), 3=(2->0). Drop row 1 (0->2).
        let t = Topology::build(3, vec![0, 0, 1, 2], vec![1, 2, 2, 0]);
        let mask = EdgeMask::from_bools(&[true, false, true, true]);
        // out: node 0 loses one out-edge -> 1; node 1 -> 1; node 2 -> 1
        assert_eq!(degree(&t, Some(&mask), Direction::Out), vec![1, 1, 1]);
        // in: node 2 loses one in-edge -> 1; node 1 -> 1; node 0 -> 1
        assert_eq!(degree(&t, Some(&mask), Direction::In), vec![1, 1, 1]);
    }

    /// splitmix64.
    fn next(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// `m` random edges over `n` nodes, every fifth one out of node 0 (a
    /// hub), and a mask keeping two in three.
    fn random(n: usize, m: usize) -> (Vec<u32>, Vec<u32>, Vec<bool>) {
        let mut st = 5;
        let (src, dst): (Vec<u32>, Vec<u32>) = (0..m)
            .map(|i| {
                let s = if i % 5 == 0 {
                    0
                } else {
                    (next(&mut st) % n as u64) as u32
                };
                (s, (next(&mut st) % n as u64) as u32)
            })
            .unzip();
        let keep: Vec<bool> = (0..m).map(|_| !next(&mut st).is_multiple_of(3)).collect();
        (src, dst, keep)
    }

    #[test]
    fn parallel_loops_count_what_a_tally_of_the_rows_does() {
        // More nodes than one chunk of the unmasked loop, and than one block
        // of the masked one.
        let (n, m) = (150_000usize, 400_000usize);
        let (src, dst, keep) = random(n, m);
        let t = Topology::build(n, src.clone(), dst.clone());
        let mask = EdgeMask::from_bools(&keep);
        for mk in [None, Some(&mask)] {
            let (mut want_out, mut want_in) = (vec![0u32; n], vec![0u32; n]);
            for e in 0..m {
                if mk.is_none() || keep[e] {
                    want_out[src[e] as usize] += 1;
                    want_in[dst[e] as usize] += 1;
                }
            }
            let both: Vec<u32> = want_out.iter().zip(&want_in).map(|(a, b)| a + b).collect();
            assert_eq!(degree(&t, mk, Direction::Out), want_out);
            assert_eq!(degree(&t, mk, Direction::In), want_in);
            assert_eq!(degree(&t, mk, Direction::Both), both);
        }
    }

    /// Timing, not a check: masked and unmasked degree on 16M random edges,
    /// on the pool and on one thread.
    /// `cargo test -p ursa-core --release degree_timing -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn degree_timing() {
        let (n, m) = (4_000_000usize, 16_000_000usize);
        let (src, dst, keep) = random(n, m);
        let t = Topology::build(n, src, dst);
        let mask = EdgeMask::from_bools(&keep);
        // Build the transpose and the edge ids outside the timed runs.
        degree(&t, Some(&mask), Direction::Both);
        let time = |mk: Option<&EdgeMask>| {
            let mut best = f64::INFINITY;
            for _ in 0..5 {
                let start = std::time::Instant::now();
                std::hint::black_box(degree(&t, mk, Direction::Both));
                best = best.min(start.elapsed().as_secs_f64() * 1e3);
            }
            best
        };
        let one = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .unwrap();
        println!(
            "degree both, {} threads: unmasked {:.2} ms, masked {:.2} ms",
            current_num_threads(),
            time(None),
            time(Some(&mask))
        );
        println!(
            "degree both, 1 thread: unmasked {:.2} ms, masked {:.2} ms",
            one.install(|| time(None)),
            one.install(|| time(Some(&mask)))
        );
    }
}
