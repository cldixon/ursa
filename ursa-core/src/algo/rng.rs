//! A tiny deterministic PRNG (`splitmix64`) for the seeded, dependency-free
//! kernels — the community-detection visit orders whose result must be
//! reproducible given a `seed` (spec §Determinism) without pulling `rand` into
//! `ursa-core`. (The frame-valued `random_walk` verb, which needs a
//! general-purpose stream, uses the `rand` crate instead.)

use rustc_hash::FxHashMap;

use crate::prefetch::prefetch;

/// Default seed for the `seed=None` case, so an unseeded run is still fully
/// deterministic (deterministic-by-default, per the spec).
pub(crate) const DEFAULT_SEED: u64 = 0x5EED_5EED_5EED_5EED;

/// `splitmix64` — a well-distributed 64-bit generator with a tiny state.
pub(crate) struct SplitMix64 {
    state: u64,
}

/// What each draw adds to the state.
pub(super) const GAMMA: u64 = 0x9E37_79B9_7F4A_7C15;

/// The splitmix64 sequence of `seed` from draw number `i` on: the state only
/// counts, so any draw can be reached at once.
pub(crate) fn splitmix64_at(seed: u64, i: u64) -> SplitMix64 {
    SplitMix64::new(seed.wrapping_add(i.wrapping_mul(GAMMA)))
}

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        SplitMix64 { state: seed }
    }

    /// The stream of item `key` under `seed`: each item's draws are its own,
    /// whichever thread makes them and in whatever order. Both are hashed, so
    /// streams of neighbouring keys do not overlap.
    pub(crate) fn keyed(seed: u64, key: u64) -> Self {
        let base = SplitMix64::new(seed ^ 0xA076_1D64_78BD_642F).next_u64();
        SplitMix64::new(SplitMix64::new(base ^ key).next_u64())
    }

    /// Stream number `i` of `seed`, for work cut into parts that each draw
    /// numbers of their own: the start is hashed, so that the streams of near
    /// seeds and parts are far apart.
    pub(crate) fn stream(seed: u64, i: u64) -> Self {
        let start = SplitMix64::new(seed ^ 0xA076_1D64_78BD_642F).next_u64();
        SplitMix64::new(SplitMix64::new(start ^ i).next_u64())
    }

    pub(crate) fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(GAMMA);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `[0, bound)`. `bound` must be non-zero. The modulo bias is
    /// negligible for the vertex-count bounds these kernels use.
    fn below(&mut self, bound: usize) -> usize {
        (self.next_u64() % bound as u64) as usize
    }

    /// Uniform in `[0, bound)`, without bias at any bound (Lemire, "Fast
    /// random integer generation in an interval", 2019). `bound` must be
    /// non-zero.
    pub(crate) fn below_u64(&mut self, bound: u64) -> u64 {
        loop {
            let wide = u128::from(self.next_u64()) * u128::from(bound);
            let low = wide as u64;
            if low >= bound || low >= bound.wrapping_neg() % bound {
                return (wide >> 64) as u64;
            }
        }
    }

    /// Uniform in `[0, 1)`, a multiple of 2^-53.
    pub(crate) fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// Deterministically choose `k` distinct indices from `0..r` **without
/// replacement**, returned sorted ascending. A partial Fisher–Yates: reproducible
/// from `seed` (and portable/thread-count-independent, like `shuffled_order`);
/// `k` is clamped to `r`. `seed = None` uses `DEFAULT_SEED`, so an unseeded
/// `sample` is still fully reproducible (deterministic-by-default, per the spec).
///
/// The caller is responsible for imposing a content-canonical row order *before*
/// mapping these indices onto rows, so the sample is independent of how the engine
/// partitioned the input.
pub fn sample_indices(r: usize, k: usize, seed: Option<u64>) -> Vec<usize> {
    let k = k.min(r);
    let mut pool: Vec<usize> = (0..r).collect();
    // A distinct fold constant from `shuffled_order` so the two never share a stream
    // for the same seed.
    let mut rng = SplitMix64::new(seed.unwrap_or(DEFAULT_SEED) ^ 0x2545_F491_4F6C_DD1D);
    // Partial Fisher–Yates: pick position i uniformly from the unpicked suffix.
    for i in 0..k {
        let j = i + rng.below(r - i);
        pool.swap(i, j);
    }
    let mut chosen = pool[..k].to_vec();
    chosen.sort_unstable();
    chosen
}

/// How many swaps ahead [`shuffled_order`] draws its random places, so it can
/// ask for each one to be fetched into cache before the swap reads it.
const SHUFFLE_AHEAD: usize = 32;

/// A deterministic, seed-derived permutation of `0..n` (Fisher–Yates). Community
/// kernels sweep nodes in this order so the `seed` knob reproducibly perturbs the
/// outcome.
///
/// Each swap reads a random place of an array that, for a large graph, is far
/// bigger than the cache: a miss per swap, which is most of the time (URSA-59:
/// about 0.2 s for 37M nodes, once per Louvain level). The places depend on
/// the generator alone, never on the array, so they are drawn
/// [`SHUFFLE_AHEAD`] swaps early and prefetched. The draws and the swaps are
/// each in the order they always were, so the permutation is the same.
pub(crate) fn shuffled_order(n: usize, seed: u64) -> Vec<u32> {
    let mut order: Vec<u32> = (0..n as u32).collect();
    // Fold in a constant so seed 0 isn't a degenerate all-zero state.
    let mut rng = SplitMix64::new(seed ^ 0xD1B5_4A32_D192_ED03);
    // Swap `t` exchanges place `n - 1 - t` with a place drawn below `n - t`.
    let swaps = n.saturating_sub(1);
    let mut draw = |t: usize, order: &[u32]| {
        let j = rng.below(n - t);
        prefetch(order, j);
        j
    };
    let mut ahead = [0usize; SHUFFLE_AHEAD];
    for (t, slot) in ahead.iter_mut().enumerate().take(swaps) {
        *slot = draw(t, &order);
    }
    for t in 0..swaps {
        let j = ahead[t % SHUFFLE_AHEAD];
        if t + SHUFFLE_AHEAD < swaps {
            ahead[t % SHUFFLE_AHEAD] = draw(t + SHUFFLE_AHEAD, &order);
        }
        order.swap(n - 1 - t, j);
    }
    order
}

/// A sample of at least one node in this many is drawn over an array of every
/// node: past that, the map [`sampled_order`] keeps otherwise is the larger and
/// slower of the two.
const SAMPLE_DENSE_SHARE: usize = 16;

/// `k` distinct nodes of `0..n` in random order, derived from `seed`: the
/// start of a Fisher–Yates shuffle run from the first place up, which settles
/// place `i` with its `i`-th draw and so can stop after `k` of them.
///
/// Only the places a swap has written differ from the identity, so for a small
/// sample they are kept in a map, and the cost is `O(k)` however many nodes
/// there are (URSA-100; shuffling 40M nodes to take four took 0.6 s). A large
/// sample swaps in an array. The nodes and their order are the same either way.
/// It is not the start of [`shuffled_order`], which settles its places from
/// the last one down.
pub(crate) fn sampled_order(n: usize, k: usize, seed: u64) -> Vec<u32> {
    sampled_order_in(n, k, seed, k >= n / SAMPLE_DENSE_SHARE)
}

fn sampled_order_in(n: usize, k: usize, seed: u64, dense: bool) -> Vec<u32> {
    let k = k.min(n);
    // A fold constant of its own, so no stream is shared with the others here.
    let mut rng = SplitMix64::new(seed ^ 0x9FB2_1C65_1E98_DF25);
    if dense {
        let mut order: Vec<u32> = (0..n as u32).collect();
        for i in 0..k {
            order.swap(i, i + rng.below(n - i));
        }
        order.truncate(k);
        return order;
    }
    let mut moved: FxHashMap<usize, u32> = FxHashMap::default();
    (0..k)
        .map(|i| {
            let j = i + rng.below(n - i);
            // Place `i` is never read again, so only place `j` is written.
            let at_i = moved.remove(&i).unwrap_or(i as u32);
            if j == i {
                at_i
            } else {
                moved.insert(j, at_i).unwrap_or(j as u32)
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sampled_order_is_the_same_from_the_map_and_the_array() {
        for n in [0, 1, 2, 5, 100, 10_007] {
            for k in [0, 1, 2, n / 20, n / 2, n, n + 3] {
                for seed in [0, 1, DEFAULT_SEED] {
                    let sparse = sampled_order_in(n, k, seed, false);
                    assert_eq!(sparse, sampled_order_in(n, k, seed, true), "{n} {k} {seed}");
                    assert_eq!(sparse, sampled_order(n, k, seed));
                    // Distinct nodes of `0..n`, `k` of them.
                    let mut nodes = sparse;
                    nodes.sort_unstable();
                    nodes.dedup();
                    assert_eq!(nodes.len(), k.min(n));
                    assert!(nodes.iter().all(|&v| (v as usize) < n));
                }
            }
        }
        // Pinned: which sources a seed picks is part of a sampled result.
        assert_eq!(
            sampled_order(1_000_000, 4, 1),
            [953_091, 101_038, 315_412, 802_492]
        );
    }

    #[test]
    fn a_sampled_order_favours_no_node() {
        // 10 nodes, 3 taken, 20,000 seeds: each node is expected 6000 times
        // overall and 2000 times first, within five standard deviations.
        let (mut taken, mut first) = ([0i64; 10], [0i64; 10]);
        for seed in 0..20_000 {
            let order = sampled_order_in(10, 3, seed, false);
            first[order[0] as usize] += 1;
            order.iter().for_each(|&v| taken[v as usize] += 1);
        }
        assert!(taken.iter().all(|&c| (c - 6000).abs() < 325), "{taken:?}");
        assert!(first.iter().all(|&c| (c - 2000).abs() < 213), "{first:?}");
    }

    /// The shuffle as it was before it drew its places ahead: one draw, one
    /// swap, from the last place down.
    fn shuffled_one_by_one(n: usize, seed: u64) -> Vec<u32> {
        let mut order: Vec<u32> = (0..n as u32).collect();
        let mut rng = SplitMix64::new(seed ^ 0xD1B5_4A32_D192_ED03);
        for i in (1..n).rev() {
            let j = rng.below(i + 1);
            order.swap(i, j);
        }
        order
    }

    /// Drawing ahead changes no permutation: sizes around the look-ahead,
    /// and one well past it.
    #[test]
    fn shuffle_drawn_ahead_is_the_one_by_one_shuffle() {
        let around = SHUFFLE_AHEAD;
        let sizes = [0, 1, 2, 3, around - 1, around, around + 1, around + 2];
        for n in sizes.into_iter().chain([2 * around + 1, 100_003]) {
            for seed in [0, 1, 42, DEFAULT_SEED] {
                assert_eq!(
                    shuffled_order(n, seed),
                    shuffled_one_by_one(n, seed),
                    "n {n}, seed {seed}"
                );
            }
        }
    }

    /// Times both shuffles (`cargo test --release -- --ignored --nocapture
    /// shuffle_timing`).
    #[test]
    #[ignore = "a timing, not a check"]
    fn shuffle_timing() {
        let n = 37_200_000;
        for _ in 0..3 {
            let t = std::time::Instant::now();
            let a = shuffled_one_by_one(n, 1);
            let one = t.elapsed();
            let t = std::time::Instant::now();
            let b = shuffled_order(n, 1);
            let ahead = t.elapsed();
            assert_eq!(a, b);
            println!("{n} nodes: one by one {one:.2?}, drawn ahead {ahead:.2?}");
        }
    }

    #[test]
    fn shuffle_is_a_permutation() {
        let order = shuffled_order(100, 42);
        let mut seen = order.clone();
        seen.sort_unstable();
        assert_eq!(seen, (0..100u32).collect::<Vec<_>>());
    }

    #[test]
    fn shuffle_is_seed_deterministic() {
        assert_eq!(shuffled_order(50, 7), shuffled_order(50, 7));
        assert_ne!(shuffled_order(50, 7), shuffled_order(50, 8));
    }

    #[test]
    fn sample_is_a_sorted_distinct_subset() {
        let s = sample_indices(100, 10, Some(7));
        assert_eq!(s.len(), 10);
        assert!(s.iter().all(|&i| i < 100));
        assert!(s.windows(2).all(|w| w[0] < w[1])); // sorted, no duplicates
    }

    #[test]
    fn sample_is_seed_deterministic() {
        assert_eq!(
            sample_indices(100, 10, Some(7)),
            sample_indices(100, 10, Some(7))
        );
        assert_ne!(
            sample_indices(100, 10, Some(7)),
            sample_indices(100, 10, Some(8))
        );
        // seed=None is reproducible (uses DEFAULT_SEED).
        assert_eq!(sample_indices(100, 10, None), sample_indices(100, 10, None));
    }

    #[test]
    fn sample_clamps_when_k_exceeds_r() {
        assert_eq!(sample_indices(4, 1000, Some(1)), vec![0, 1, 2, 3]);
        assert_eq!(sample_indices(0, 5, Some(1)), Vec::<usize>::new());
    }
}
