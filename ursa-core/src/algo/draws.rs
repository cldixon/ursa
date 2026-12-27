//! The same draw made for up to 64 runs at once: whether draw number `i` of
//! each run's stream is below a bound ([`super::spread`]).
//!
//! The numbers are those of [`splitmix64_at`], which counts, so a draw is two
//! 64-bit multiplications away from its number. Eight runs' are made together
//! where the CPU has AVX-512 (URSA-212), picked at run time.

use super::rng::splitmix64_at;

/// The most runs in a block.
pub(super) const LANES: usize = 64;

/// The streams of a block's runs, one per lane.
#[repr(align(64))]
pub(super) struct Keys(pub(super) [u64; LANES]);

impl Keys {
    pub(super) fn new() -> Keys {
        Keys([0; LANES])
    }
}

/// The draws, of 53 bits, that are below probability `p`: all of them for 1,
/// none for 0.
#[inline(always)]
pub(super) fn below(p: f64) -> u64 {
    (p * (1u64 << 53) as f64).ceil() as u64
}

/// Whether draw number `i` of the stream `key` falls in the first `below`.
#[inline(always)]
fn drawn(key: u64, i: u32, below: u64) -> bool {
    splitmix64_at(key, u64::from(i)).next_u64() >> 11 < below
}

/// The probability of each edge row, as [`below`].
#[derive(Clone, Copy)]
pub(super) enum Bound<'a> {
    Same(u64),
    PerRow(&'a [f64]),
}

impl Bound<'_> {
    #[inline(always)]
    fn of(self, row: u32) -> u64 {
        match self {
            Bound::Same(below) => below,
            Bound::PerRow(p) => below(p[row as usize]),
        }
    }
}

/// The instructions to draw with: the same results from any.
#[derive(Clone, Copy)]
pub(super) enum Cpu {
    /// One draw at a time.
    Plain,
    #[cfg(target_arch = "x86_64")]
    Avx512(simd::Avx512),
}

impl Cpu {
    /// What this CPU has, asked at run time.
    pub(super) fn best() -> Cpu {
        #[cfg(test)]
        if tests::PLAIN_ONLY.load(std::sync::atomic::Ordering::Relaxed) {
            return Cpu::Plain;
        }
        Cpu::detected()
    }

    fn detected() -> Cpu {
        #[cfg(target_arch = "x86_64")]
        if let Some(cpu) = simd::Avx512::new() {
            return Cpu::Avx512(cpu);
        }
        Cpu::Plain
    }

    /// Makes the draws of the edges of one node, `rows`, to `targets`, in
    /// `lanes`. Those that are a yes are added to `live`: the place of the
    /// edge in `rows` and the lanes, once or in parts. A lane that `seen` has
    /// the target in may be left out.
    ///
    /// With no more than `first` lanes every draw is made, and only the nodes
    /// a yes leads to are ever looked up. With more, the targets are looked up
    /// in `seen` first and an edge no lane needs is not drawn for: that pays
    /// where most targets are seen, and costs a read of memory for each.
    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw(
        self,
        keys: &Keys,
        lanes: u64,
        first: u32,
        targets: &[u32],
        rows: &[u32],
        bound: Bound,
        seen: &[u64],
        live: &mut Vec<(u32, u64)>,
    ) {
        if lanes.count_ones() <= first {
            match self {
                Cpu::Plain => each(keys, lanes, rows, bound, live),
                #[cfg(target_arch = "x86_64")]
                Cpu::Avx512(cpu) => cpu.each(keys, lanes, rows, bound, live),
            }
        } else {
            match self {
                Cpu::Plain => open(keys, lanes, targets, rows, bound, seen, live),
                #[cfg(target_arch = "x86_64")]
                Cpu::Avx512(cpu) => cpu.open(keys, lanes, targets, rows, bound, seen, live),
            }
        }
    }

    /// The lanes of `wanted` whose draw number `i` falls in the first `below`.
    #[inline(always)]
    pub(super) fn among(self, keys: &Keys, i: u32, below: u64, wanted: u64) -> u64 {
        match self {
            Cpu::Plain => among(keys, i, below, wanted),
            #[cfg(target_arch = "x86_64")]
            Cpu::Avx512(cpu) => cpu.among(keys, i, below, wanted),
        }
    }
}

#[inline(always)]
fn among(keys: &Keys, i: u32, below: u64, wanted: u64) -> u64 {
    lanes_of(wanted).fold(0, |yes, lane| {
        yes | u64::from(drawn(keys.0[lane], i, below)) << lane
    })
}

/// [`Cpu::draw`], every draw.
fn each(keys: &Keys, lanes: u64, rows: &[u32], bound: Bound, live: &mut Vec<(u32, u64)>) {
    for lane in lanes_of(lanes) {
        let key = keys.0[lane];
        for (k, &row) in rows.iter().enumerate() {
            if drawn(key, row, bound.of(row)) {
                live.push((k as u32, 1 << lane));
            }
        }
    }
}

/// [`Cpu::draw`], those that `seen` leaves.
fn open(
    keys: &Keys,
    lanes: u64,
    targets: &[u32],
    rows: &[u32],
    bound: Bound,
    seen: &[u64],
    live: &mut Vec<(u32, u64)>,
) {
    for (k, (&v, &row)) in targets.iter().zip(rows).enumerate() {
        let open = lanes & !seen[v as usize];
        if open != 0 {
            let yes = among(keys, row, bound.of(row), open);
            if yes != 0 {
                live.push((k as u32, yes));
            }
        }
    }
}

/// Eight draws at a time.
#[cfg(target_arch = "x86_64")]
mod simd {
    use std::arch::x86_64::*;

    use super::super::rng::GAMMA;
    use super::{lanes_of, Bound, Keys};

    /// Proof that the CPU has AVX-512F, AVX-512DQ and BMI2, which is all that
    /// the functions below are compiled for: the field is private to this
    /// module and only [`Avx512::new`] makes one, after asking the CPU. So
    /// whoever holds one may call them.
    #[derive(Clone, Copy)]
    pub struct Avx512(());

    impl Avx512 {
        pub fn new() -> Option<Avx512> {
            (is_x86_feature_detected!("avx512f")
                && is_x86_feature_detected!("avx512dq")
                && is_x86_feature_detected!("bmi2"))
            .then_some(Avx512(()))
        }

        #[inline(always)]
        pub fn each(
            self,
            keys: &Keys,
            lanes: u64,
            rows: &[u32],
            bound: Bound,
            live: &mut Vec<(u32, u64)>,
        ) {
            // SAFETY: `self` is the proof that the CPU has the features.
            unsafe { each(keys, lanes, rows, bound, live) }
        }

        #[inline(always)]
        #[allow(clippy::too_many_arguments)]
        pub fn open(
            self,
            keys: &Keys,
            lanes: u64,
            targets: &[u32],
            rows: &[u32],
            bound: Bound,
            seen: &[u64],
            live: &mut Vec<(u32, u64)>,
        ) {
            // SAFETY: `self` is the proof that the CPU has the features.
            unsafe { open(keys, lanes, targets, rows, bound, seen, live) }
        }

        #[inline(always)]
        pub fn among(self, keys: &Keys, i: u32, below: u64, wanted: u64) -> u64 {
            if wanted.count_ones() < 4 {
                return super::among(keys, i, below, wanted);
            }
            // SAFETY: `self` is the proof that the CPU has the features.
            unsafe { among(keys, i, _mm512_set1_epi64(below as i64), wanted) }
        }
    }

    /// Eight numbers, unaligned.
    #[inline]
    #[target_feature(enable = "avx512f,avx512dq")]
    fn load(x: &[u64; 8]) -> __m512i {
        // SAFETY: `x` is 64 bytes to read, and the load asks no alignment.
        unsafe { _mm512_loadu_si512(x.as_ptr().cast()) }
    }

    /// Which of the draws from the states `z` (after counting) are `below`.
    #[inline]
    #[target_feature(enable = "avx512f,avx512dq")]
    fn drawn(z: __m512i, below: __m512i) -> __mmask8 {
        let first = _mm512_set1_epi64(0xBF58_476D_1CE4_E5B9_u64 as i64);
        let second = _mm512_set1_epi64(0x94D0_49BB_1331_11EB_u64 as i64);
        let z = _mm512_mullo_epi64(_mm512_xor_si512(z, _mm512_srli_epi64::<30>(z)), first);
        let z = _mm512_mullo_epi64(_mm512_xor_si512(z, _mm512_srli_epi64::<27>(z)), second);
        let z = _mm512_xor_si512(z, _mm512_srli_epi64::<31>(z));
        _mm512_cmplt_epu64_mask(_mm512_srli_epi64::<11>(z), below)
    }

    #[inline]
    #[target_feature(enable = "avx512f,avx512dq")]
    fn among(keys: &Keys, i: u32, below: __m512i, wanted: u64) -> u64 {
        let number = (u64::from(i) + 1).wrapping_mul(GAMMA);
        let number = _mm512_set1_epi64(number as i64);
        let (keys, _) = keys.0.as_chunks::<8>();
        let mut yes = 0;
        for (eight, keys) in keys.iter().enumerate() {
            let shift = 8 * eight as u32;
            if wanted >> shift & 0xff != 0 {
                let state = _mm512_add_epi64(load(keys), number);
                yes |= u64::from(drawn(state, below)) << shift;
            }
        }
        yes & wanted
    }

    #[target_feature(enable = "avx512f,avx512dq")]
    fn each(keys: &Keys, lanes: u64, rows: &[u32], bound: Bound, live: &mut Vec<(u32, u64)>) {
        let gamma = _mm512_set1_epi64(GAMMA as i64);
        let mut below = match bound {
            Bound::Same(below) => _mm512_set1_epi64(below as i64),
            Bound::PerRow(_) => _mm512_setzero_si512(),
        };
        for (eight, rows) in rows.chunks(8).enumerate() {
            let mut wide = [0u64; 8];
            for (wide, &row) in wide.iter_mut().zip(rows) {
                *wide = u64::from(row);
            }
            // Counted from 1: `key + (row + 1) * GAMMA`.
            let number = _mm512_mullo_epi64(load(&wide), gamma);
            let number = _mm512_add_epi64(number, gamma);
            if let Bound::PerRow(_) = bound {
                for (wide, &row) in wide.iter_mut().zip(rows) {
                    *wide = bound.of(row);
                }
                below = load(&wide);
            }
            let all = 0xff_u8 >> (8 - rows.len());
            for lane in lanes_of(lanes) {
                let key = _mm512_set1_epi64(keys.0[lane] as i64);
                let yes = drawn(_mm512_add_epi64(key, number), below) & all;
                for k in lanes_of(u64::from(yes)) {
                    live.push(((8 * eight + k) as u32, 1 << lane));
                }
            }
        }
    }

    #[target_feature(enable = "avx512f,avx512dq,bmi2")]
    fn open(
        keys: &Keys,
        lanes: u64,
        targets: &[u32],
        rows: &[u32],
        bound: Bound,
        seen: &[u64],
        live: &mut Vec<(u32, u64)>,
    ) {
        // The keys of the lanes side by side.
        let mut near = [0; super::LANES];
        for (near, lane) in near.iter_mut().zip(lanes_of(lanes)) {
            *near = keys.0[lane];
        }
        let mut state = [_mm512_setzero_si512(); super::LANES / 8];
        let (eights, _) = near.as_chunks::<8>();
        for (state, eight) in state.iter_mut().zip(eights) {
            *state = load(eight);
        }
        let state = &state[..lanes.count_ones().div_ceil(8) as usize];
        for (k, (&v, &row)) in targets.iter().zip(rows).enumerate() {
            let open = lanes & !seen[v as usize];
            if open == 0 {
                continue;
            }
            let below = _mm512_set1_epi64(bound.of(row) as i64);
            let number = (u64::from(row) + 1).wrapping_mul(GAMMA);
            let number = _mm512_set1_epi64(number as i64);
            let mut yes = 0;
            for (eight, &keys) in state.iter().enumerate() {
                yes |= u64::from(drawn(_mm512_add_epi64(keys, number), below)) << (8 * eight);
            }
            let yes = _pdep_u64(yes, lanes) & open;
            if yes != 0 {
                live.push((k as u32, yes));
            }
        }
    }
}

/// The lanes of a word, one at a time.
#[inline(always)]
pub(super) fn lanes_of(mut word: u64) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        let lane = (word != 0).then(|| word.trailing_zeros() as usize);
        word &= word.wrapping_sub(1);
        lane
    })
}

/// A bit for each of the first `lanes` lanes.
#[inline(always)]
pub(super) fn first_lanes(lanes: usize) -> u64 {
    u64::MAX >> (LANES - lanes)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::super::rng::SplitMix64;
    use super::super::{cascade, cascade_sizes, influence_maximization, sir, Chance};
    use super::*;
    use crate::topology::{Direction, EdgeMask, Topology};

    /// Makes [`Cpu::best`] the plain one. Other tests may run meanwhile: they
    /// get the same results, only without AVX-512.
    pub(super) static PLAIN_ONLY: AtomicBool = AtomicBool::new(false);

    /// Every function that draws, whole, without AVX-512 and with what the CPU
    /// has.
    #[test]
    fn every_cpu_spreads_the_same() {
        let mut rng = SplitMix64::stream(212, 1);
        // Some nodes with many edges, so that eights are full and not.
        let mut ends = |skew: u64| -> Vec<u32> {
            let end = |_| (rng.below_u64(600) * rng.below_u64(skew) / skew) as u32;
            (0..6000).map(end).collect()
        };
        let t = Topology::build(600, ends(600), ends(4));
        let rows: Vec<f64> = (0..6000).map(|e| (e % 11) as f64 / 40.0).collect();
        let keep: Vec<bool> = (0..6000).map(|e| e % 5 != 0).collect();
        let keep = EdgeMask::from_bools(&keep);
        let all = || {
            let mut found = Vec::new();
            for dir in [Direction::Out, Direction::In, Direction::Both] {
                for mask in [None, Some(&keep)] {
                    // Either side of where every draw is made first.
                    for p in [
                        Chance::Same(0.02),
                        Chance::Same(0.15),
                        Chance::PerRow(&rows),
                    ] {
                        found.push((
                            cascade(&t, mask, p, &[1, 9], dir, 100, Some(5)),
                            cascade_sizes(&t, mask, p, &[1, 9], dir, 100, Some(5)),
                            influence_maximization(&t, mask, |_| true, p, 5, dir, 100, Some(5)),
                            sir(&t, mask, 0.1, 0.4, &[1, 9], dir, 30, 100, Some(5)),
                        ));
                    }
                }
            }
            found
        };
        PLAIN_ONLY.store(true, Ordering::Relaxed);
        assert!(matches!(Cpu::best(), Cpu::Plain));
        let plain = all();
        PLAIN_ONLY.store(false, Ordering::Relaxed);
        if matches!(Cpu::best(), Cpu::Plain) {
            println!("no AVX-512 here: only the plain draws were tested");
        }
        assert!(all() == plain);
    }

    #[test]
    fn every_cpu_draws_the_same() {
        let mut rng = SplitMix64::stream(212, 0);
        for case in 0..4000 {
            let keys = Keys(std::array::from_fn(|_| rng.next_u64()));
            let mut rows: Vec<u32> = (0..case % 40)
                .map(|_| rng.next_u64() as u32 % 500)
                .collect();
            let targets: Vec<u32> = rows.iter().map(|r| r % 100).collect();
            let p: Vec<f64> = (0..500)
                .map(|_| match rng.next_u64() % 4 {
                    0 => (rng.next_u64() % 2) as f64,
                    _ => rng.next_u64() as f64 / u64::MAX as f64,
                })
                .collect();
            let same = below([0.0, 1.0, 1e-300, 0.5, 0.03, 0.97][case % 6]);
            let bound = match case % 7 {
                0 => Bound::PerRow(&p),
                _ => Bound::Same(same),
            };
            if case % 5 == 0 && case % 7 != 0 {
                // The largest row.
                rows.iter_mut().for_each(|r| *r = u32::MAX - *r % 2);
            }
            let few = rng.next_u64() & rng.next_u64() & rng.next_u64() & rng.next_u64();
            for lanes in [0, few, few & rng.next_u64(), rng.next_u64(), u64::MAX] {
                let seen: Vec<u64> = match case % 3 {
                    0 => vec![0; 100],
                    _ => (0..100).map(|_| rng.next_u64() | rng.next_u64()).collect(),
                };
                for cpu in [Cpu::Plain, Cpu::detected()] {
                    let mut live = Vec::new();
                    let first = [0, 4, 64][case % 11 % 3];
                    cpu.draw(
                        &keys, lanes, first, &targets, &rows, bound, &seen, &mut live,
                    );
                    let mut found = vec![0; rows.len()];
                    live.iter().for_each(|&(k, yes)| found[k as usize] |= yes);
                    for (k, &row) in rows.iter().enumerate() {
                        let open = !seen[targets[k] as usize];
                        let one = |&lane: &usize| drawn(keys.0[lane], row, bound.of(row));
                        let want = lanes_of(lanes).filter(one);
                        let want = want.fold(0u64, |all, lane| all | 1 << lane);
                        assert_eq!(found[k] & !want, 0);
                        assert_eq!(found[k] & open, want & open, "{case} {k}");
                        assert_eq!(cpu.among(&keys, row, bound.of(row), lanes), want);
                    }
                }
            }
        }
    }
}
