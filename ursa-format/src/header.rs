//! The fixed parts of a segment file: its header, its section directory and
//! its footer.
//!
//! ```text
//! offset  size  field
//!      0     8  magic            89 'U' 'G' 'I' 0D 0A 1A 0A
//!      8     2  major version    1
//!     10     2  minor version    0
//!     12     4  header length    80
//!     16     8  incompatible feature bits   a reader refuses bits it does not know
//!     24     8  compatible feature bits     a reader ignores bits it does not know
//!     32     8  file length
//!     40     4  prelude length   bytes 0..prelude hold the header, the directory,
//!                                the metadata and every root
//!     44     4  open length      bytes prelude..open hold the page directories
//!     48     4  number of sections
//!     52     4  section entry length   40
//!     56    16  file id          names this file's content
//!     72     4  CRC-32 of the section directory
//!     76     4  CRC-32 of bytes 0..76
//! ```
//!
//! The section directory follows at `header length`: one 40-byte entry a
//! section (see [`Section`]). The file ends with a 16-byte footer: the file
//! length (`u64`), the header's CRC (`u32`) and `"UGI\n"`.
//!
//! All integers are little-endian. CRC-32 is the IEEE one (zlib's, PNG's).

use crate::error::{corrupt, Error, Result};

/// The first eight bytes of a segment file. As PNG's: a byte above 127, so
/// a transfer that strips the top bit is caught; the name; and a CR LF, a
/// control-Z and an LF, so one that rewrites line endings is caught.
pub const MAGIC: [u8; 8] = [0x89, b'U', b'G', b'I', 0x0d, 0x0a, 0x1a, 0x0a];
/// The last four bytes of a segment file.
pub const FOOTER_MAGIC: [u8; 4] = *b"UGI\n";
/// The major version this crate reads and writes.
pub const MAJOR: u16 = 1;
/// The minor version this crate writes.
pub const MINOR: u16 = 0;
/// The length of the header this crate writes.
pub const HEADER_LEN: u32 = 80;
/// The length of a section entry this crate writes.
pub const SECTION_ENTRY_LEN: u32 = 40;
/// The length of the footer.
pub const FOOTER_LEN: u64 = 16;
/// Sections start at multiples of this.
pub const SECTION_ALIGN: u64 = 64;
/// The incompatible feature bits this reader knows: none yet.
pub const KNOWN_INCOMPAT: u64 = 0;
/// The most sections a reader accepts.
pub const MAX_SECTIONS: u32 = 1 << 16;

/// A section's four-byte tag: what kind of bytes it holds. A reader skips
/// tags it does not know.
pub type Tag = [u8; 4];

/// The metadata JSON.
pub const TAG_META: Tag = *b"META";
/// The pages of a paged section.
pub const TAG_PAGE: Tag = *b"PAGE";
/// The page directory of a paged section: 8 bytes a page.
pub const TAG_PDIR: Tag = *b"PDIR";
/// The root of a page directory: 16 bytes a directory chunk.
pub const TAG_PROOT: Tag = *b"PROO";
/// A fixed-width key column: `i64` a node.
pub const TAG_KCOL: Tag = *b"KCOL";
/// A key index's records: 12 bytes a key.
pub const TAG_KREC: Tag = *b"KREC";
/// A key index's bucket starts: `u32` a bucket, plus one.
pub const TAG_KBKT: Tag = *b"KBKT";
/// A fixed-width node column.
pub const TAG_NCOL: Tag = *b"NCOL";
/// A top-k list of a node column: 12 bytes an entry.
pub const TAG_TOPK: Tag = *b"TOPK";
/// The dead nodes: ascending `u32` ids.
pub const TAG_DEAD: Tag = *b"DEAD";
/// An edge column: one fixed-width value an edge of an edge table, in its
/// out-adjacency's slot order (section 4.10).
pub const TAG_ECOL: Tag = *b"ECOL";

/// One entry of the section directory.
///
/// ```text
/// offset  size  field
///      0     4  tag
///      4     4  flags (reserved, zero)
///      8     8  offset in the file
///     16     8  length in bytes
///     24     8  element count (pages, records, values)
///     32     4  element width in bytes (0: variable)
///     36     4  CRC-32 of the section's bytes; of a `PAGE` section, the
///               CRC-32 of its pages' CRC fields in page order (the CRC of
///               blocks that each end in their own CRC depends only on
///               their lengths, so it would not tell two files apart)
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Section {
    pub tag: Tag,
    pub flags: u32,
    pub offset: u64,
    pub len: u64,
    pub count: u64,
    pub width: u32,
    pub crc: u32,
}

impl Section {
    /// The section's byte range in the file.
    pub fn range(&self) -> std::ops::Range<u64> {
        self.offset..self.offset + self.len
    }

    fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.tag);
        out.extend_from_slice(&self.flags.to_le_bytes());
        out.extend_from_slice(&self.offset.to_le_bytes());
        out.extend_from_slice(&self.len.to_le_bytes());
        out.extend_from_slice(&self.count.to_le_bytes());
        out.extend_from_slice(&self.width.to_le_bytes());
        out.extend_from_slice(&self.crc.to_le_bytes());
    }

    fn decode(b: &[u8]) -> Section {
        Section {
            tag: [b[0], b[1], b[2], b[3]],
            flags: u32_at(b, 4),
            offset: u64_at(b, 8),
            len: u64_at(b, 16),
            count: u64_at(b, 24),
            width: u32_at(b, 32),
            crc: u32_at(b, 36),
        }
    }
}

/// The `u16` at `at` of `b`.
#[inline]
pub(crate) fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

/// The `u32` at `at` of `b`.
#[inline]
pub(crate) fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// The `u64` at `at` of `b`.
#[inline]
pub(crate) fn u64_at(b: &[u8], at: usize) -> u64 {
    let mut a = [0u8; 8];
    a.copy_from_slice(&b[at..at + 8]);
    u64::from_le_bytes(a)
}

/// `x` rounded up to a multiple of `to` (a power of two).
#[inline]
pub(crate) fn align_up(x: u64, to: u64) -> u64 {
    (x + to - 1) & !(to - 1)
}

/// The CRC-32 (IEEE) of `bytes`.
pub fn crc32(bytes: &[u8]) -> u32 {
    crc32fast::hash(bytes)
}

/// A segment file's header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub major: u16,
    pub minor: u16,
    pub header_len: u32,
    pub incompat: u64,
    pub compat: u64,
    pub file_len: u64,
    pub prelude_len: u32,
    pub open_len: u32,
    pub n_sections: u32,
    pub section_entry_len: u32,
    pub file_id: [u8; 16],
    pub dir_crc: u32,
    /// The CRC-32 of the header's first 76 bytes, as stored.
    pub header_crc: u32,
}

impl Header {
    /// The header's bytes, with its CRC computed.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(HEADER_LEN as usize);
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&self.major.to_le_bytes());
        out.extend_from_slice(&self.minor.to_le_bytes());
        out.extend_from_slice(&self.header_len.to_le_bytes());
        out.extend_from_slice(&self.incompat.to_le_bytes());
        out.extend_from_slice(&self.compat.to_le_bytes());
        out.extend_from_slice(&self.file_len.to_le_bytes());
        out.extend_from_slice(&self.prelude_len.to_le_bytes());
        out.extend_from_slice(&self.open_len.to_le_bytes());
        out.extend_from_slice(&self.n_sections.to_le_bytes());
        out.extend_from_slice(&self.section_entry_len.to_le_bytes());
        out.extend_from_slice(&self.file_id);
        out.extend_from_slice(&self.dir_crc.to_le_bytes());
        let crc = crc32(&out);
        out.extend_from_slice(&crc.to_le_bytes());
        debug_assert_eq!(out.len(), HEADER_LEN as usize);
        out
    }

    /// Read and check a header from the first bytes of a file. `bytes` may
    /// be longer than the header.
    pub fn decode(bytes: &[u8]) -> Result<Header> {
        if bytes.len() < 16 {
            return Err(corrupt!("{} bytes is too short for a header", bytes.len()));
        }
        if bytes[..8] != MAGIC {
            return Err(corrupt!("not a graph index file (wrong magic)"));
        }
        let major = u16_at(bytes, 8);
        let minor = u16_at(bytes, 10);
        if major != MAJOR {
            return Err(Error::Unsupported(format!(
                "major version {major} (this reader reads version {MAJOR})"
            )));
        }
        let header_len = u32_at(bytes, 12);
        // A later minor version may add fields after the ones known here.
        if !(HEADER_LEN..=4096).contains(&header_len) {
            return Err(corrupt!("a header of {header_len} bytes"));
        }
        if bytes.len() < HEADER_LEN as usize {
            return Err(corrupt!("the file ends inside its header"));
        }
        let stored = u32_at(bytes, 76);
        if crc32(&bytes[..76]) != stored {
            return Err(corrupt!("the header's checksum does not match"));
        }
        let h = Header {
            major,
            minor,
            header_len,
            incompat: u64_at(bytes, 16),
            compat: u64_at(bytes, 24),
            file_len: u64_at(bytes, 32),
            prelude_len: u32_at(bytes, 40),
            open_len: u32_at(bytes, 44),
            n_sections: u32_at(bytes, 48),
            section_entry_len: u32_at(bytes, 52),
            file_id: {
                let mut id = [0u8; 16];
                id.copy_from_slice(&bytes[56..72]);
                id
            },
            dir_crc: u32_at(bytes, 72),
            header_crc: stored,
        };
        let unknown = h.incompat & !KNOWN_INCOMPAT;
        if unknown != 0 {
            return Err(Error::Unsupported(format!(
                "the file needs features this reader does not have (bits {unknown:#x})"
            )));
        }
        if h.n_sections > MAX_SECTIONS {
            return Err(corrupt!("{} sections", h.n_sections));
        }
        if h.section_entry_len < SECTION_ENTRY_LEN || h.section_entry_len > 1024 {
            return Err(corrupt!("section entries of {} bytes", h.section_entry_len));
        }
        let dir_end =
            u64::from(h.header_len) + u64::from(h.n_sections) * u64::from(h.section_entry_len);
        if dir_end > u64::from(h.prelude_len)
            || h.prelude_len > h.open_len
            || u64::from(h.open_len) + FOOTER_LEN > h.file_len
        {
            return Err(corrupt!(
                "the header's lengths do not nest (directory to {dir_end}, prelude {}, open {}, file {})",
                h.prelude_len,
                h.open_len,
                h.file_len
            ));
        }
        Ok(h)
    }

    /// The byte range of the section directory.
    pub fn directory_range(&self) -> std::ops::Range<usize> {
        let start = self.header_len as usize;
        start..start + self.n_sections as usize * self.section_entry_len as usize
    }

    /// Read and check the section directory from the file's first bytes
    /// (`prelude`, at least up to the directory's end).
    pub fn decode_directory(&self, prelude: &[u8]) -> Result<Vec<Section>> {
        let range = self.directory_range();
        let bytes = prelude
            .get(range)
            .ok_or_else(|| corrupt!("the file ends inside its section directory"))?;
        if crc32(bytes) != self.dir_crc {
            return Err(corrupt!("the section directory's checksum does not match"));
        }
        let mut out = Vec::with_capacity(self.n_sections as usize);
        for entry in bytes.chunks_exact(self.section_entry_len as usize) {
            let s = Section::decode(entry);
            let end = s
                .offset
                .checked_add(s.len)
                .ok_or_else(|| corrupt!("a section's range overflows"))?;
            if s.offset < u64::from(self.header_len) || end > self.file_len - FOOTER_LEN {
                return Err(corrupt!(
                    "section {:?} at {}..{end} is outside the file",
                    String::from_utf8_lossy(&s.tag),
                    s.offset
                ));
            }
            if s.width != 0 && s.count.checked_mul(u64::from(s.width)) != Some(s.len) {
                return Err(corrupt!(
                    "section {:?}: {} elements of {} bytes is not its {} bytes",
                    String::from_utf8_lossy(&s.tag),
                    s.count,
                    s.width,
                    s.len
                ));
            }
            out.push(s);
        }
        Ok(out)
    }
}

/// The bytes of a section directory.
pub fn encode_directory(sections: &[Section]) -> Vec<u8> {
    let mut out = Vec::with_capacity(sections.len() * SECTION_ENTRY_LEN as usize);
    for s in sections {
        s.encode(&mut out);
    }
    out
}

/// The footer's bytes.
pub fn encode_footer(file_len: u64, header_crc: u32) -> [u8; 16] {
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&file_len.to_le_bytes());
    out[8..12].copy_from_slice(&header_crc.to_le_bytes());
    out[12..].copy_from_slice(&FOOTER_MAGIC);
    out
}

/// Check a file's last 16 bytes against its header.
pub fn check_footer(footer: &[u8], header: &Header) -> Result<()> {
    if footer.len() != FOOTER_LEN as usize
        || footer[12..] != FOOTER_MAGIC
        || u64_at(footer, 0) != header.file_len
        || u32_at(footer, 8) != header.header_crc
    {
        return Err(corrupt!(
            "the footer does not match the header: the file was cut short or joined from two"
        ));
    }
    Ok(())
}

/// A 128-bit id for a file from the bytes that describe it (its header
/// fields and its section directory, which holds every section's length and
/// CRC): two FNV-1a 64 hashes with different offsets. It names content for
/// caches; it is **not** a cryptographic hash.
pub fn file_id(described_by: &[&[u8]]) -> [u8; 16] {
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut a: u64 = 0xcbf2_9ce4_8422_2325;
    let mut b: u64 = 0x8422_2325_cbf2_9ce4;
    for part in described_by {
        for &x in *part {
            a = (a ^ u64::from(x)).wrapping_mul(PRIME);
            b = (b ^ u64::from(x ^ 0x5a)).wrapping_mul(PRIME);
        }
    }
    // A final mix, so that the two halves do not differ by a constant.
    a = crate::keys::mix64(a);
    b = crate::keys::mix64(b ^ a);
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&a.to_le_bytes());
    out[8..].copy_from_slice(&b.to_le_bytes());
    out
}

/// `id` as 32 hex digits.
pub fn hex(id: &[u8]) -> String {
    id.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Header {
        Header {
            major: MAJOR,
            minor: MINOR,
            header_len: HEADER_LEN,
            incompat: 0,
            compat: 0,
            file_len: 4096,
            prelude_len: 256,
            open_len: 512,
            n_sections: 2,
            section_entry_len: SECTION_ENTRY_LEN,
            file_id: [7; 16],
            dir_crc: 0,
            header_crc: 0,
        }
    }

    #[test]
    fn header_round_trips() {
        let bytes = sample().encode();
        let back = Header::decode(&bytes).unwrap();
        assert_eq!(back.file_len, 4096);
        assert_eq!(back.file_id, [7; 16]);
        assert_eq!(back.header_crc, u32_at(&bytes, 76));
    }

    #[test]
    fn a_damaged_header_is_refused() {
        let good = sample().encode();
        for i in 0..good.len() {
            let mut bad = good.clone();
            bad[i] ^= 0x40;
            assert!(Header::decode(&bad).is_err(), "byte {i}");
        }
        for len in 0..good.len() {
            assert!(Header::decode(&good[..len]).is_err(), "length {len}");
        }
    }

    #[test]
    fn unknown_incompatible_bits_are_unsupported() {
        let mut h = sample();
        h.incompat = 1 << 40;
        assert!(matches!(
            Header::decode(&h.encode()),
            Err(Error::Unsupported(_))
        ));
        let mut h = sample();
        h.compat = 1 << 40;
        assert!(Header::decode(&h.encode()).is_ok());
        let mut h = sample();
        h.major = 2;
        assert!(matches!(
            Header::decode(&h.encode()),
            Err(Error::Unsupported(_))
        ));
    }
}
