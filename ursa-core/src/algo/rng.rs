//! A tiny deterministic PRNG (`splitmix64`) for the seeded, dependency-free
//! kernels — the community-detection visit orders whose result must be
//! reproducible given a `seed` (spec §Determinism) without pulling `rand` into
//! `ursa-core`. (The frame-valued `random_walk` verb, which needs a
//! general-purpose stream, uses the `rand` crate instead.)

use crate::prefetch::prefetch;

/// Default seed for the `seed=None` case, so an unseeded run is still fully
/// deterministic (deterministic-by-default, per the spec).
pub(crate) const DEFAULT_SEED: u64 = 0x5EED_5EED_5EED_5EED;

/// `splitmix64` — a well-distributed 64-bit generator with a tiny state.
struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        SplitMix64 { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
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
}

/// Deterministically choose `k` distinct indices from `0..r` **without
/// replacement**, returned sorted ascending. A partial Fisher–Yates: reproducible
/// from `seed` (and portable/thread-count-independent, like `shuffled_order`);
/// `k` is clamped to `r`. `seed = None` uses `DEFAULT_SEED`, so an unseeded
/// `sample` is still fully reproducible (deterministic-by-default, per the spec).
///
/// The caller is responsible for imposing a content-canonical row order *before*
/// mapping these indices onto rows, so the sample is independent of how the engine
/// partitioned the input (see `ursa_plan::query::sample_rows`).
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

#[cfg(test)]
mod tests {
    use super::*;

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
