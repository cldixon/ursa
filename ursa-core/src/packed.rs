//! The compressed adjacency layout (#173): each node's neighbours sorted,
//! stored as the gaps between them, each gap a byte-aligned varint.
//!
//! A node's segment holds its neighbours in ascending order. The first is
//! stored as is and each later one as its distance from the one before, a
//! parallel edge being a gap of 0, so multiplicity is kept. Each gap is a
//! LEB128 varint: seven bits a byte, low bits first, the top bit set on
//! every byte but the last. A gap below 128 (most of them, once the nodes
//! are numbered for locality, #172) is one byte.
//!
//! [`Packed`] holds the bytes and, per node, the byte position its segment
//! starts at (`byte_offsets`, `n_nodes + 1` of them). The adjacency keeps
//! its slot offsets beside them, so a node's degree and its range of edge
//! ids are read without decoding (see [`Adjacency`]).
//!
//! On x86-64 [`Packed::for_each`] and [`Packed::decode_into`] decode a block
//! of values at a time, four in a step, with SSSE3 when the CPU has it
//! (URSA-83, see `simd`); elsewhere, and for a segment at the very end of the
//! bytes, a byte at a time. The values are the same.
//!
//! Decoding streams: a kernel that reads a segment front to back
//! ([`Adjacency::for_each_neighbor`]) decodes it as it goes, and one that
//! needs a slice decodes it into a scratch buffer of its own
//! ([`Adjacency::neighbors_in`]).
//!
//! [`Adjacency`]: crate::topology::Adjacency
//! [`Adjacency::for_each_neighbor`]: crate::topology::Adjacency::for_each_neighbor
//! [`Adjacency::neighbors_in`]: crate::topology::Adjacency::neighbors_in

#[cfg(target_arch = "x86_64")]
use std::mem::MaybeUninit;

use arrow::buffer::ScalarBuffer;

/// The varint-coded, sorted neighbour segments of a compressed adjacency.
#[derive(Debug, Clone)]
pub struct Packed {
    /// Where node `u`'s segment starts in `bytes`; `n_nodes + 1` positions,
    /// from 0 to `bytes.len()`.
    pub byte_offsets: ScalarBuffer<u64>,
    /// The segments, one after another.
    pub bytes: ScalarBuffer<u8>,
}

impl Packed {
    /// Node `u`'s segment.
    #[inline]
    pub fn segment(&self, u: u32) -> &[u8] {
        let s = self.byte_offsets[u as usize] as usize;
        let e = self.byte_offsets[u as usize + 1] as usize;
        &self.bytes[s..e]
    }

    /// Call `f` with each of node `u`'s neighbours, in order.
    #[inline]
    pub fn for_each(&self, u: u32, f: impl FnMut(u32)) {
        #[cfg(target_arch = "x86_64")]
        if let Some(mut blocks) = simd::Blocks::new(self, u) {
            let mut f = f;
            let mut buf = [const { MaybeUninit::uninit() }; simd::BLOCK];
            while !blocks.is_done() {
                for &v in blocks.next_into(&mut buf) {
                    f(v);
                }
            }
            return;
        }
        for_each(self.segment(u), f)
    }

    /// Node `u`'s `k`-th neighbour, or `None` if it has no more than `k`: the
    /// segment is decoded up to it only.
    pub fn nth(&self, u: u32, mut k: usize) -> Option<u32> {
        #[cfg(target_arch = "x86_64")]
        if let Some(mut blocks) = simd::Blocks::new(self, u) {
            let mut buf = [const { MaybeUninit::uninit() }; simd::BLOCK];
            while !blocks.is_done() {
                let block = blocks.next_into(&mut buf);
                if let Some(&v) = block.get(k) {
                    return Some(v);
                }
                k -= block.len();
            }
            return None;
        }
        let mut found = None;
        any(self.segment(u), |v| {
            found = (k == 0).then_some(v);
            k = k.wrapping_sub(1);
            found.is_some()
        });
        found
    }

    /// Append node `u`'s neighbours to `out`.
    #[inline]
    pub fn decode_into(&self, u: u32, out: &mut Vec<u32>) {
        #[cfg(target_arch = "x86_64")]
        if let Some(mut blocks) = simd::Blocks::new(self, u) {
            // At most one value a byte, and room for the last block.
            out.reserve(self.segment(u).len() + simd::BLOCK);
            while !blocks.is_done() {
                let n = blocks.next_into(out.spare_capacity_mut()).len();
                // SAFETY: the block's values were just written there.
                unsafe { out.set_len(out.len() + n) };
            }
            return;
        }
        decode_into(self.segment(u), out)
    }

    /// The bytes held, offsets included.
    pub fn heap_bytes(&self) -> usize {
        self.bytes.len() + 8 * self.byte_offsets.len()
    }
}

/// The segments decoded four values at a time (URSA-83): Masked VByte
/// (Plaisance, Kurz and Lemire, 2015) over the same bytes. The continuation
/// bits of the next twelve bytes index a table of shuffles, each laying out
/// up to four varints, one a 32-bit lane; two multiply-adds squeeze out the
/// continuation bits and two shifted adds sum the gaps.
#[cfg(target_arch = "x86_64")]
mod simd {
    use std::arch::x86_64::*;
    use std::mem::MaybeUninit;

    use super::Packed;

    /// The room a block of values takes.
    pub const BLOCK: usize = 64;

    /// The bytes whose continuation bits are read at once, the most read past
    /// the position of a step.
    const AHEAD: usize = 64;

    /// Reads one segment, a block of values at a time.
    ///
    /// `at < end` implies `at + AHEAD <= bytes.len()`, and one is only made on
    /// a CPU with SSSE3 and POPCNT.
    pub struct Blocks<'a> {
        bytes: &'a [u8],
        at: usize,
        end: usize,
        prev: u32,
    }

    impl<'a> Blocks<'a> {
        /// Node `u`'s segment, unless the CPU lacks the instructions or the
        /// segment is so near the end of the bytes that a step at its last
        /// byte would read past them.
        #[inline]
        pub fn new(p: &'a Packed, u: u32) -> Option<Blocks<'a>> {
            let bytes = &p.bytes[..];
            let at = p.byte_offsets[u as usize] as usize;
            let end = p.byte_offsets[u as usize + 1] as usize;
            (end.checked_add(AHEAD - 1)? <= bytes.len()
                && is_x86_feature_detected!("ssse3")
                && is_x86_feature_detected!("popcnt"))
            .then_some(Blocks {
                bytes,
                at,
                end,
                prev: 0,
            })
        }

        #[inline]
        pub fn is_done(&self) -> bool {
            self.at >= self.end
        }

        /// The next values, written to the front of `out`, which has room
        /// for [`BLOCK`].
        #[inline]
        pub fn next_into<'b>(&mut self, out: &'b mut [MaybeUninit<u32>]) -> &'b [u32] {
            assert!(out.len() >= BLOCK);
            // SAFETY: the CPU has the instructions (`new`), `out` has room,
            // and the first `n` values are written.
            unsafe {
                let n = self.fill(out.as_mut_ptr().cast());
                std::slice::from_raw_parts(out.as_ptr().cast(), n)
            }
        }

        /// Write the next values to `out`; how many.
        ///
        /// # Safety
        ///
        /// The CPU has the features, and `out` has room for [`BLOCK`] values.
        #[target_feature(enable = "ssse3,popcnt")]
        unsafe fn fill(&mut self, out: *mut u32) -> usize {
            let (index, shuffles) = &TABLE;
            let (mut at, end) = (self.at, self.end);
            let mut prev = _mm_set1_epi32(self.prev as i32);
            let mut n = 0;
            // The continuation bits of the `known` bytes from `at` on. Read
            // well ahead, so that a step waits on the table for where it
            // starts, not on the bytes too.
            let (mut bits, mut known) = (0u64, 0);
            while at < end && n <= BLOCK - 4 {
                // Every read below is in bounds: `at < end` (see `Blocks`).
                if known < 12 {
                    bits = continuations(self.bytes.as_ptr().add(at));
                    known = AHEAD;
                }
                let raw = _mm_loadu_si128(self.bytes.as_ptr().add(at).cast());
                let entry = usize::from(index[(bits & 0xfff) as usize]);
                let mut count = entry >> 9 & 7;
                if count == 0 {
                    // A gap of five bytes.
                    let (v, next) = super::next(self.bytes, at, _mm_cvtsi128_si32(prev) as u32);
                    out.add(n).write(v);
                    prev = _mm_set1_epi32(v as i32);
                    at = next;
                    known = 0;
                    n += 1;
                    continue;
                }
                // Seven bits a byte to 14 a pair, then 28 a lane.
                let shuffle = shuffles.get_unchecked(entry & 0x1ff);
                let x = _mm_shuffle_epi8(raw, _mm_loadu_si128(shuffle.as_ptr().cast()));
                let x = _mm_and_si128(x, _mm_set1_epi8(0x7f));
                let x = _mm_maddubs_epi16(_mm_set1_epi16(0x8001_u16 as i16), x);
                let x = _mm_madd_epi16(x, _mm_set1_epi32(0x4000_0001));
                // The running sums, on from `prev`.
                let x = _mm_add_epi32(x, _mm_slli_si128::<4>(x));
                let x = _mm_add_epi32(x, _mm_slli_si128::<8>(x));
                let x = _mm_add_epi32(x, prev);
                // Room for four: `n <= BLOCK - 4`.
                _mm_storeu_si128(out.add(n).cast(), x);
                prev = _mm_shuffle_epi32::<0xff>(x);
                let len = entry >> 12;
                let next = at + len;
                if next > end {
                    // The varints past the end are the next segment's.
                    let ends = !bits & ((1 << (end - at)) - 1);
                    count = count.min(ends.count_ones() as usize);
                }
                n += count;
                at = next;
                bits >>= len;
                known -= len;
            }
            self.at = at;
            self.prev = _mm_cvtsi128_si32(prev) as u32;
            n
        }
    }

    /// The top bits of the [`AHEAD`] bytes at `p`, the first byte's lowest.
    ///
    /// # Safety
    ///
    /// The bytes can be read.
    #[inline]
    #[target_feature(enable = "ssse3")]
    unsafe fn continuations(p: *const u8) -> u64 {
        let top = |k: usize| {
            // SAFETY: the caller's bytes `16 * k..16 * k + 16`.
            let x = unsafe { _mm_loadu_si128(p.add(16 * k).cast()) };
            u64::from(_mm_movemask_epi8(x) as u32) << (16 * k)
        };
        top(0) | top(1) | top(2) | top(3)
    }

    /// The shuffles, and by the continuation bits of twelve bytes, which one
    /// they take: its number in the low 9 bits, then the varints it lays out
    /// (3 bits, 0 when the first is over four bytes long), then their bytes
    /// (4 bits).
    static TABLE: ([u16; 4096], [[u8; 16]; SHUFFLES]) = table();

    /// The distinct shuffles.
    const SHUFFLES: usize = 306;

    const fn table() -> ([u16; 4096], [[u8; 16]; SHUFFLES]) {
        let mut index = [0u16; 4096];
        let mut shuffles = [[0xff; 16]; SHUFFLES];
        // Shuffle 0 takes nothing.
        let mut n = 1;
        let mut bits = 0;
        while bits < 4096 {
            let mut shuffle = [0xff; 16];
            let (mut at, mut count) = (0, 0);
            while count < 4 {
                let mut len = 1;
                while at + len <= 12 && bits >> (at + len - 1) & 1 == 1 {
                    len += 1;
                }
                if at + len > 12 || len > 4 {
                    break;
                }
                let mut b = 0;
                while b < len {
                    shuffle[4 * count + b] = (at + b) as u8;
                    b += 1;
                }
                at += len;
                count += 1;
            }
            let mut k = 0;
            while k < n && !same(&shuffles[k], &shuffle) {
                k += 1;
            }
            if k == n {
                shuffles[n] = shuffle;
                n += 1;
            }
            index[bits] = (k | count << 9 | at << 12) as u16;
            bits += 1;
        }
        (index, shuffles)
    }

    const fn same(a: &[u8; 16], b: &[u8; 16]) -> bool {
        let mut k = 0;
        while k < 16 {
            if a[k] != b[k] {
                return false;
            }
            k += 1;
        }
        true
    }
}

/// The bytes a varint of `x` takes.
#[inline]
pub fn varint_len(x: u32) -> usize {
    let bits = 32 - (x | 1).leading_zeros() as usize;
    bits.div_ceil(7)
}

/// Write `x` as a varint at `out[at..]`; the position after it.
#[inline]
pub fn put_varint(out: &mut [u8], mut at: usize, mut x: u32) -> usize {
    while x >= 0x80 {
        out[at] = (x as u8) | 0x80;
        x >>= 7;
        at += 1;
    }
    out[at] = x as u8;
    at + 1
}

/// The bytes of a segment of the sorted values `values`.
#[inline]
pub fn segment_len(values: &[u32]) -> usize {
    let mut prev = 0u32;
    values
        .iter()
        .map(|&v| {
            let len = varint_len(v.wrapping_sub(prev));
            prev = v;
            len
        })
        .sum()
}

/// Encode the sorted values `values` into `out`, which is
/// [`segment_len`]`(values)` bytes.
#[inline]
pub fn encode_segment(values: &[u32], out: &mut [u8]) {
    let mut prev = 0u32;
    let mut at = 0;
    for &v in values {
        at = put_varint(out, at, v.wrapping_sub(prev));
        prev = v;
    }
    debug_assert_eq!(at, out.len());
}

/// Call `f` with each value of the segment `bytes`, in order.
#[inline]
pub fn for_each(bytes: &[u8], mut f: impl FnMut(u32)) {
    let mut prev = 0u32;
    let mut acc = 0u32;
    let mut shift = 0u32;
    for &b in bytes {
        if b < 0x80 {
            // The common case: a one-byte gap, or the last byte of one.
            prev = prev.wrapping_add(acc | u32::from(b).wrapping_shl(shift));
            f(prev);
            acc = 0;
            shift = 0;
        } else {
            acc |= u32::from(b & 0x7f).wrapping_shl(shift);
            shift += 7;
        }
    }
}

/// Whether `f` holds for some value of the segment `bytes`, read in order
/// up to the first that does.
#[inline]
pub fn any(bytes: &[u8], mut f: impl FnMut(u32) -> bool) -> bool {
    let mut prev = 0u32;
    let mut acc = 0u32;
    let mut shift = 0u32;
    for &b in bytes {
        if b < 0x80 {
            prev = prev.wrapping_add(acc | u32::from(b).wrapping_shl(shift));
            if f(prev) {
                return true;
            }
            acc = 0;
            shift = 0;
        } else {
            acc |= u32::from(b & 0x7f).wrapping_shl(shift);
            shift += 7;
        }
    }
    false
}

/// Append the values of the segment `bytes` to `out`.
#[inline]
pub fn decode_into(bytes: &[u8], out: &mut Vec<u32>) {
    // At most one value a byte.
    out.reserve(bytes.len());
    for_each(bytes, |v| out.push(v));
}

/// The next value of a segment read from byte `at` of `bytes`, after the
/// value `prev`: the value and the byte after it.
#[inline]
pub fn next(bytes: &[u8], mut at: usize, prev: u32) -> (u32, usize) {
    let mut acc = 0u32;
    let mut shift = 0u32;
    loop {
        let b = bytes[at];
        at += 1;
        acc |= u32::from(b & 0x7f).wrapping_shl(shift);
        if b < 0x80 {
            return (prev.wrapping_add(acc), at);
        }
        shift += 7;
    }
}

/// Check that the segment `bytes` holds exactly `degree` values, each
/// below `n_nodes` and none below the one before, every varint at most
/// five bytes long and ending inside the segment.
pub fn check_segment(bytes: &[u8], degree: usize, n_nodes: usize) -> Result<(), &'static str> {
    let mut count = 0usize;
    let mut prev = 0u64;
    let mut acc = 0u64;
    let mut shift = 0u32;
    for &b in bytes {
        if shift > 28 {
            return Err("has a gap longer than five bytes");
        }
        acc |= u64::from(b & 0x7f) << shift;
        if b < 0x80 {
            prev += acc;
            if prev >= n_nodes as u64 {
                return Err("has a target out of range");
            }
            count += 1;
            acc = 0;
            shift = 0;
        } else {
            shift += 7;
        }
    }
    if shift != 0 {
        return Err("has a gap cut short at the end of a segment");
    }
    if count != degree {
        return Err("has a segment whose length is not its degree");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_round_trip() {
        for values in [
            vec![],
            vec![0],
            vec![0, 0, 0],
            vec![5, 5, 127, 128, 255, 16_383, 16_384, 2_097_151, 2_097_152],
            vec![
                1,
                268_435_455,
                268_435_456,
                u32::MAX - 1,
                u32::MAX,
                u32::MAX,
            ],
        ] {
            let mut bytes = vec![0u8; segment_len(&values)];
            encode_segment(&values, &mut bytes);
            let mut back = Vec::new();
            decode_into(&bytes, &mut back);
            assert_eq!(back, values);
            // Read one at a time.
            let (mut at, mut prev, mut one) = (0, 0, Vec::new());
            while at < bytes.len() {
                (prev, at) = next(&bytes, at, prev);
                one.push(prev);
            }
            assert_eq!(one, values);
            assert!(check_segment(&bytes, values.len(), u32::MAX as usize + 1).is_ok());
            assert_eq!(any(&bytes, |v| v == u32::MAX), values.contains(&u32::MAX));
        }
        assert_eq!(varint_len(0), 1);
        assert_eq!(varint_len(127), 1);
        assert_eq!(varint_len(128), 2);
        assert_eq!(varint_len(u32::MAX), 5);
    }

    /// A graph's segments decoded by [`Packed`] (in blocks where the CPU can)
    /// are the values encoded, whatever the gaps' lengths, the segments'
    /// degrees and where they end.
    #[test]
    fn packed_segments_decode_to_their_values() {
        // xorshift64.
        let mut x = 0x9E37_79B9_7F4A_7C15_u64;
        let mut below = |n: u64| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 16) % n
        };
        // The most bits a gap has: one-byte gaps only up to all five lengths.
        for bits in [1, 7, 8, 14, 15, 21, 22, 28, 32] {
            for last_degree in 0..20 {
                let mut segments: Vec<Vec<u32>> = Vec::new();
                for k in 0..150u64 {
                    let degree = if k == 149 { last_degree } else { below(k + 1) };
                    let mut v = 0u32;
                    let mut seg = Vec::new();
                    for _ in 0..degree {
                        let bits = 1 + below(bits);
                        let gap = below(1 << bits);
                        let Some(next) = v.checked_add(gap as u32) else {
                            break;
                        };
                        v = next;
                        seg.push(v);
                    }
                    segments.push(seg);
                }
                let (mut byte_offsets, mut bytes) = (vec![0u64], Vec::new());
                for seg in &segments {
                    let at = bytes.len();
                    bytes.resize(at + segment_len(seg), 0);
                    encode_segment(seg, &mut bytes[at..]);
                    byte_offsets.push(bytes.len() as u64);
                }
                let packed = Packed {
                    byte_offsets: byte_offsets.into(),
                    bytes: bytes.into(),
                };
                for (u, seg) in segments.iter().enumerate() {
                    let mut one = Vec::new();
                    packed.for_each(u as u32, |v| one.push(v));
                    assert_eq!(&one, seg);
                    for k in [0, 1, seg.len() / 2, seg.len().saturating_sub(1), seg.len()] {
                        assert_eq!(packed.nth(u as u32, k), seg.get(k).copied());
                    }
                    // Appended after what the buffer holds.
                    let mut all = vec![7];
                    packed.decode_into(u as u32, &mut all);
                    assert_eq!((all[0], &all[1..]), (7, &seg[..]));
                }
            }
        }
    }

    /// Bytes that are no valid segments (a damaged file's) decode to
    /// something, or panic, but never read out of bounds or loop for ever.
    #[test]
    fn damaged_bytes_end() {
        let mut x = 1u64;
        let bytes: Vec<u8> = (0..4000)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 24) as u8 | if x & 3 == 0 { 0 } else { 0x80 }
            })
            .collect();
        let packed = Packed {
            byte_offsets: (0..=400).map(|u| u * 10).collect::<Vec<u64>>().into(),
            bytes: bytes.into(),
        };
        for u in 0..400 {
            let decoded = std::panic::catch_unwind(|| {
                let mut n = 0;
                packed.for_each(u, |_| n += 1);
                n
            });
            assert!(decoded.unwrap_or(0) <= 10);
        }
    }

    #[test]
    fn malformed_segments_are_found() {
        assert!(check_segment(&[0x80], 1, 10).is_err());
        assert!(check_segment(&[3], 1, 3).is_err());
        assert!(check_segment(&[1, 1], 1, 10).is_err());
        assert!(check_segment(&[0xff, 0xff, 0xff, 0xff, 0xff, 0x01], 1, 10).is_err());
        assert!(check_segment(&[1, 1], 2, 10).is_ok());
    }
}
