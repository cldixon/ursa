//! A cache prefetch hint for the kernels whose reads are random.
//!
//! A kernel that visits nodes in a seeded order, or reads one array through
//! another (`comm[targets[k]]`), misses the cache on most reads. It usually
//! knows the address a few steps before it needs it, so it asks for it then.
//!
//! The hint is real on x86-64 and on aarch64 (Graviton, Apple silicon), and
//! nothing elsewhere (wasm32 has no such instruction).

/// Ask the CPU to bring `xs[i]` into cache (a hint only: it reads nothing and
/// changes nothing, so results cannot depend on it). `i` must be in bounds.
#[inline(always)]
pub(crate) fn prefetch<T>(xs: &[T], i: usize) {
    debug_assert!(i < xs.len());
    #[cfg(target_arch = "x86_64")]
    // SAFETY: a prefetch never faults, and the address is inside `xs`.
    unsafe {
        use std::arch::x86_64::{_mm_prefetch, _MM_HINT_T0};
        _mm_prefetch(xs.as_ptr().add(i).cast::<i8>(), _MM_HINT_T0);
    }
    #[cfg(target_arch = "aarch64")]
    // SAFETY: `prfm` never faults and writes nothing (no memory, no register,
    // no flags), and the address is inside `xs`. `pldl1keep` is the hint
    // `_MM_HINT_T0` gives: for a read, into every cache level, to stay.
    // (`core::arch::aarch64::_prefetch` is not stable, hence the instruction.)
    unsafe {
        std::arch::asm!(
            "prfm pldl1keep, [{p}]",
            p = in(reg) xs.as_ptr().add(i),
            options(nostack, preserves_flags, readonly),
        );
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    let _ = (xs, i);
}

#[cfg(test)]
mod tests {
    use super::prefetch;

    /// The hint leaves what it points at alone, at either end of a slice and
    /// for element sizes from a byte up.
    #[test]
    fn a_prefetch_changes_nothing() {
        let bytes = vec![7u8; 3];
        let words: Vec<u64> = (0..1000).collect();
        for i in [0, bytes.len() - 1] {
            prefetch(&bytes, i);
        }
        for i in [0, 1, words.len() - 1] {
            prefetch(&words, i);
        }
        assert_eq!(bytes, [7, 7, 7]);
        assert!(words.iter().copied().eq(0..1000));
    }
}
