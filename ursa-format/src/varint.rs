//! Adjacency codec 1, `varint-gap`: a node's neighbours sorted, stored as
//! the gaps between them, each gap a LEB128 varint.
//!
//! This is byte for byte the segment encoding of the engine's compressed
//! layout (`ursa_core::packed`, #173), so a page's body can be handed to
//! those kernels as it lies: the first neighbour as is, each later one as
//! its distance from the one before (0 for a parallel edge), seven bits a
//! byte, low bits first, the top bit set on every byte but a value's last.
//!
//! The decoders here are for untrusted bytes: they check as they go and
//! never read past the segment.

use crate::error::{corrupt, Result};

/// The bytes a varint of `x` takes.
#[inline]
pub fn varint_len(x: u32) -> usize {
    let bits = 32 - (x | 1).leading_zeros() as usize;
    bits.div_ceil(7)
}

/// Append `x` as a varint.
#[inline]
pub fn put_varint(out: &mut Vec<u8>, mut x: u32) {
    while x >= 0x80 {
        out.push((x as u8) | 0x80);
        x >>= 7;
    }
    out.push(x as u8);
}

/// Append the segment of `values`, which must be ascending.
pub fn encode_segment(values: &[u32], out: &mut Vec<u8>) {
    let mut prev = 0u32;
    for &v in values {
        debug_assert!(v >= prev, "neighbours must be ascending");
        put_varint(out, v.wrapping_sub(prev));
        prev = v;
    }
}

/// The bytes the segment of the ascending `values` takes.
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

/// The number of values in a segment: its bytes without the top bit.
#[inline]
pub fn count(bytes: &[u8]) -> u64 {
    bytes.iter().filter(|&&b| b < 0x80).count() as u64
}

/// Append the values of the segment `bytes` to `out`, checking that every
/// varint is at most five bytes and ends inside the segment, and that every
/// value is below `limit` (the number of nodes).
pub fn decode_segment(bytes: &[u8], limit: u64, out: &mut Vec<u32>) -> Result<()> {
    out.reserve(bytes.len());
    let mut prev = 0u64;
    let mut acc = 0u64;
    let mut shift = 0u32;
    for &b in bytes {
        if shift > 28 {
            return Err(corrupt!("a neighbour gap longer than five bytes"));
        }
        acc |= u64::from(b & 0x7f) << shift;
        if b < 0x80 {
            prev += acc;
            if prev >= limit {
                return Err(corrupt!("a neighbour {prev} out of range ({limit} nodes)"));
            }
            out.push(prev as u32);
            acc = 0;
            shift = 0;
        } else {
            shift += 7;
        }
    }
    if shift != 0 {
        return Err(corrupt!(
            "a neighbour gap cut short at the end of a segment"
        ));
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
            let mut bytes = Vec::new();
            encode_segment(&values, &mut bytes);
            assert_eq!(bytes.len(), segment_len(&values));
            assert_eq!(count(&bytes), values.len() as u64);
            let mut back = Vec::new();
            decode_segment(&bytes, u64::from(u32::MAX) + 1, &mut back).unwrap();
            assert_eq!(back, values);
        }
    }

    #[test]
    fn malformed_segments_are_errors() {
        let mut out = Vec::new();
        assert!(decode_segment(&[0x80], 10, &mut out).is_err());
        assert!(decode_segment(&[3], 3, &mut out).is_err());
        assert!(decode_segment(&[0xff, 0xff, 0xff, 0xff, 0xff, 0x01], 10, &mut out).is_err());
        assert!(decode_segment(&[1, 1], 10, &mut out).is_ok());
    }
}
