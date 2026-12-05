//! The parallel components kernels find the serial kernels' components
//! (URSA-67).
//!
//! The parallel forms do not reproduce the serial forms' work: the weak one
//! is a union-find shared by every thread, whose joins land in whatever order
//! the threads run. Only the partition is fixed, and the public labels are
//! canonical, so they must not depend on the threads or on the blocks the
//! nodes are cut into. Here random multigraphs with isolated nodes,
//! self-loops and a mask, over the parallel threshold (65,536 edges), run at
//! several thread counts and block counts: every result must equal the
//! serial kernel's (one thread), and the weak one a plain union-find's
//! written here.
//!
//! One test function: the block count is process-wide.
#![cfg(feature = "rayon")]

use rayon::ThreadPoolBuilder;
use ursa_core::algo::{connected_components_strong, connected_components_weak};
use ursa_core::set_block_count;
use ursa_core::topology::{EdgeMask, NodeOrder, Topology};

/// splitmix64.
fn next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// `m` random rows among `used` of the `n` node slots (scattered over the
/// ids, the rest isolated), about one in sixteen a self-loop and one in
/// eight a repeat of the row before, and whether the mask keeps each.
fn rows(seed: u64, n: u32, used: u32, m: usize) -> (Vec<u32>, Vec<u32>, Vec<bool>) {
    let mut st = seed;
    let pick =
        |st: &mut u64| ((next(st) % used as u64).wrapping_mul(0x9E37_79B9) % n as u64) as u32;
    let (mut src, mut dst) = (Vec::with_capacity(m), Vec::with_capacity(m));
    for i in 0..m {
        let (s, d) = match next(&mut st) % 16 {
            0 => {
                let v = pick(&mut st);
                (v, v)
            }
            1 | 2 if i > 0 => (src[i - 1], dst[i - 1]),
            _ => (pick(&mut st), pick(&mut st)),
        };
        src.push(s);
        dst.push(d);
    }
    let keep = (0..m).map(|_| !next(&mut st).is_multiple_of(3)).collect();
    (src, dst, keep)
}

/// The weak components of the kept rows, each labelled by its smallest node:
/// the canonical labels of a graph that was not relabelled.
fn weak_reference(n: u32, src: &[u32], dst: &[u32], keep: Option<&[bool]>) -> Vec<u32> {
    let mut parent: Vec<u32> = (0..n).collect();
    fn find(parent: &mut [u32], mut x: u32) -> u32 {
        while parent[x as usize] != x {
            parent[x as usize] = parent[parent[x as usize] as usize];
            x = parent[x as usize];
        }
        x
    }
    for (e, (&s, &d)) in src.iter().zip(dst).enumerate() {
        if keep.is_none_or(|k| k[e]) {
            let (a, b) = (find(&mut parent, s), find(&mut parent, d));
            // The smaller root stays one: a root is its set's smallest node.
            parent[a.max(b) as usize] = a.min(b);
        }
    }
    (0..n).map(|v| find(&mut parent, v)).collect()
}

fn on_pool<T: Send>(threads: usize, f: impl FnOnce() -> T + Send) -> T {
    ThreadPoolBuilder::new()
        .num_threads(threads)
        .build()
        .expect("thread pool builds")
        .install(f)
}

#[test]
fn parallel_components_are_the_serial_components() {
    // (seed, node slots, slots used, rows): many small components; a giant
    // one and many isolated nodes; dense.
    let cases: [(u64, u32, u32, usize); 3] = [
        (1, 150_000, 120_000, 80_000),
        (2, 400_000, 60_000, 110_000),
        (3, 9_000, 8_000, 140_000),
    ];
    for (seed, n, used, m) in cases {
        let (src, dst, keep) = rows(seed, n, used, m);
        let build = |order| Topology::build_ordered(n as usize, src.clone(), dst.clone(), order);
        let plain = build(NodeOrder::AsGiven);
        let relabelled = build(NodeOrder::InDegree);
        let packed = build(NodeOrder::AsGiven).compressed(None);
        assert!(plain.n_edges() >= 1 << 16, "over the parallel threshold");
        let mask = EdgeMask::from_bools(&keep);

        // The serial kernels' labels, against the union-find here.
        let want_weak = weak_reference(n, &src, &dst, None);
        let want_weak_masked = weak_reference(n, &src, &dst, Some(&keep));
        let mut linked = vec![false; n as usize];
        src.iter()
            .chain(&dst)
            .for_each(|&v| linked[v as usize] = true);
        assert!(linked.contains(&false), "graph {seed} has isolated nodes");

        let graphs = [
            ("plain", &plain, None),
            ("plain, masked", &plain, Some(&mask)),
            ("relabelled", &relabelled, None),
            ("relabelled, masked", &relabelled, Some(&mask)),
            ("packed", &packed, None),
            ("packed, masked", &packed, Some(&mask)),
        ];
        for (name, t, m) in graphs {
            let weak = || connected_components_weak(t, m);
            let strong = || connected_components_strong(t, m);
            set_block_count(None);
            let serial = on_pool(1, || (weak(), strong()));
            // A relabelled build's labels are indexed by its own nodes.
            if !name.starts_with("relabelled") {
                let want = if m.is_some() {
                    &want_weak_masked
                } else {
                    &want_weak
                };
                assert_eq!(&serial.0, want, "serial weak: graph {seed}, {name}");
            }
            // From one block to a node per block.
            for blocks in [None, Some(1), Some(7), Some(1000), Some(n as usize)] {
                set_block_count(blocks);
                for threads in [2, 3, 4, 8] {
                    let case =
                        format!("graph {seed}, {name}, {threads} threads, {blocks:?} blocks");
                    let got = on_pool(threads, weak);
                    assert!(got == serial.0, "weak components differ: {case}");
                    // The strong kernel's many loops are slow at a node per
                    // block, and `edge_blocks` runs it so.
                    if blocks.is_none_or(|b| b <= 1000) && threads != 3 {
                        let got = on_pool(threads, strong);
                        assert!(got == serial.1, "strong components differ: {case}");
                    }
                }
            }
            set_block_count(None);
        }
    }
}
