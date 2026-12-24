//! The walks a seed gives, pinned (URSA-203): how the kernel reads a node's
//! neighbours (by edge row, decoded, from lists gathered as the walks reach
//! them) must not change which walk a seed names.
//!
//! The hashes of the unbiased walks, the default's among them, are those of
//! the kernel before the lists. The biased ones pin the sampler that draws
//! the step back apart.

use ursa_core::algo::{random_walk_with, WalkOptions};
use ursa_core::{Direction, EdgeMask, Topology};

/// splitmix64.
fn next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// 9,000 edges over 600 nodes, skewed to the low ids: hubs of over a hundred
/// neighbours, parallel edges, self-loops, nodes with no out-edge.
fn edges() -> (Vec<u32>, Vec<u32>) {
    let mut st = 203u64;
    let mut end = || {
        let x = (next(&mut st) >> 11) as f64 / (1u64 << 53) as f64;
        (x * x * x * 600.0) as u32
    };
    (0..9_000).map(|_| (end(), end())).unzip()
}

fn fnv(nodes: &[u32]) -> u64 {
    nodes.iter().fold(0xCBF2_9CE4_8422_2325, |h, &v| {
        (h ^ u64::from(v)).wrapping_mul(0x0000_0100_0000_01B3)
    })
}

/// The hash of the walks with each direction, with and without weights, on
/// the whole graph and under a mask.
fn hashes(t: &Topology, p: f64, q: f64) -> Vec<u64> {
    let m = t.n_edges();
    let weights: Vec<f64> = (0..m).map(|e| (e % 7) as f64 * 0.3).collect();
    let mask = EdgeMask::from_bools(&(0..m).map(|e| e % 3 != 0).collect::<Vec<_>>());
    // Enough walks that every way to read a node's neighbours is met.
    let starts: Vec<u32> = (0..600).collect();
    let mut out = Vec::new();
    for direction in [Direction::Out, Direction::In, Direction::Both] {
        for weights in [None, Some(&weights[..])] {
            for mask in [None, Some(&mask)] {
                let options = WalkOptions {
                    direction,
                    return_factor: p,
                    in_out_factor: q,
                    restart: 0.05,
                };
                let run = |starts: &[u32]| {
                    random_walk_with(t, mask, weights, starts, 20, 2, Some(9), options).node
                };
                let all = run(&starts);
                // A few walks alone are the first of the many.
                let few = run(&starts[..2]);
                assert_eq!(few, all[..few.len()]);
                out.push(fnv(&all));
            }
        }
    }
    out
}

fn plain() -> Topology {
    let (src, dst) = edges();
    Topology::build(600, src, dst)
}

/// Not biased: along out-edges, in-edges and both; each without weights and
/// with; each of those whole and masked.
const UNBIASED: [u64; 12] = [
    0x881F_D7BB_DFC0_E414,
    0x8D1C_FF19_170A_019A,
    0xEFCA_FFEE_99C8_ECBA,
    0x17EE_981F_996C_D19C,
    0x66CB_4586_DDCA_EE17,
    0x67D3_3364_5C09_A0A3,
    0x1EDE_D88B_25EC_C43D,
    0x5470_3E9B_A6B1_72DE,
    0x30AF_5744_E2CD_D9A1,
    0x4DD4_C014_3B84_7771,
    0xA151_861E_C8AA_F185,
    0x23D8_0FD2_1B27_F302,
];

/// The same of the compressed layout, whose segments are in another order.
const UNBIASED_COMPRESSED: [u64; 12] = [
    0x0894_C3EC_1F92_F3EC,
    0xEAB6_6D6F_825D_F468,
    0x3062_43BB_AE13_C8CC,
    0x6442_5307_02F5_AF16,
    0x4AFF_8FE9_1044_C287,
    0x1D5B_4DB6_6046_2CF2,
    0xD446_C0E0_C2ED_9275,
    0x5470_3E9B_A6B1_72DE,
    0xD010_144C_ACEF_ADC3,
    0xDC81_9C7D_832F_82C4,
    0x4ED6_AE9A_1EE5_5473,
    0x0E7C_6857_719A_0F75,
];

const BIASED: [u64; 12] = [
    0xB39C_9934_FF01_6B77,
    0x8EBE_E9F4_96F1_AACD,
    0xEBE7_46C5_CE2C_1796,
    0xA537_9056_2B87_EA14,
    0xE444_6275_B8F8_2C8B,
    0xDA28_DBB2_A7ED_60B2,
    0xEFBC_44E0_89B3_76DF,
    0x8F60_9E80_AE41_1AA8,
    0x7A02_2E81_6964_219D,
    0x16F3_1C70_3EED_9B88,
    0x4383_EFAB_C824_A871,
    0x160E_02DC_F17D_54D2,
];

const BIASED_COMPRESSED: [u64; 12] = [
    0xDA04_629F_5A8F_76E8,
    0x1CB6_99B8_3EE5_A72C,
    0xEBE7_46C5_CE2C_1796,
    0xA537_9056_2B87_EA14,
    0x805F_88FE_756D_5A0E,
    0x539D_6F37_3A38_194D,
    0xEFBC_44E0_89B3_76DF,
    0x8F60_9E80_AE41_1AA8,
    0x8835_F2C5_17FD_7708,
    0x79DC_B46F_36F9_B99F,
    0x4383_EFAB_C824_A871,
    0x160E_02DC_F17D_54D2,
];

#[test]
fn unbiased_walks_are_pinned() {
    assert_eq!(hashes(&plain(), 1.0, 1.0), UNBIASED);
    let packed = plain().compressed(None);
    assert_eq!(hashes(&packed, 1.0, 1.0), UNBIASED_COMPRESSED);
}

/// On any number of threads, which decide when a list is sorted and who keeps
/// it.
#[test]
fn biased_walks_are_pinned() {
    let packed = plain().compressed(None);
    for threads in [1, 2, 7] {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads);
        pool.build().unwrap().install(|| {
            assert_eq!(hashes(&plain(), 0.25, 8.0), BIASED, "{threads} threads");
            assert_eq!(hashes(&packed, 0.25, 8.0), BIASED_COMPRESSED);
        });
    }
}
