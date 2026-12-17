//! Node keys, and the key index that finds a key's node in one request.
//!
//! A vertex table's keys are 64-bit integers or byte strings. The **key
//! index** of a table is its `(key, node)` pairs laid out by a hash of the
//! key, so that the reader computes where a key is instead of searching for
//! it:
//!
//! - `bucket = (hash(key) * n_buckets) >> 64`, the hash's high bits scaled
//!   to the bucket count;
//! - the **bucket starts** (`KBKT`, a `u32` a bucket plus one) say which
//!   records are bucket `b`'s: `starts[b]..starts[b + 1]`;
//! - the **records** (`KREC`, 12 bytes each) of a bucket are one small range
//!   of the file, about 24 KiB by default.
//!
//! An integer key's record is `(key i64, node u32)`, sorted by key within
//! its bucket, and a match is exact. A byte-string key's record is
//! `(hash u64, node u32)`, sorted by hash; a match is a candidate that the
//! reader confirms against the key column, which it can do in the same round
//! as whatever it reads of that node next.
//!
//! The hashes are fixed by the format: [`hash_int`] and [`hash_bytes`].

use std::ops::Range;

use crate::error::{corrupt, invalid, Result};
use crate::header::{u32_at, u64_at};

/// The length of a key index record.
pub const RECORD_LEN: u64 = 12;
/// The records a bucket holds on average, by default: about 24 KiB.
pub const DEFAULT_BUCKET_RECORDS: u32 = 2048;

/// The type of a vertex table's keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyType {
    /// 64-bit signed integers.
    Int64,
    /// Byte strings (UTF-8 text, usually).
    Bytes,
}

impl KeyType {
    /// The name the metadata uses.
    pub fn name(self) -> &'static str {
        match self {
            KeyType::Int64 => "int64",
            KeyType::Bytes => "bytes",
        }
    }

    /// The type the metadata names.
    pub fn parse(name: &str) -> Option<KeyType> {
        match name {
            "int64" => Some(KeyType::Int64),
            "bytes" => Some(KeyType::Bytes),
            _ => None,
        }
    }
}

/// One key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum KeyRef<'a> {
    Int(i64),
    Bytes(&'a [u8]),
}

impl KeyRef<'_> {
    /// The key's type.
    pub fn key_type(&self) -> KeyType {
        match self {
            KeyRef::Int(_) => KeyType::Int64,
            KeyRef::Bytes(_) => KeyType::Bytes,
        }
    }

    /// The key's hash.
    pub fn hash(&self) -> u64 {
        match self {
            KeyRef::Int(k) => hash_int(*k),
            KeyRef::Bytes(b) => hash_bytes(b),
        }
    }

    /// An owned copy.
    pub fn to_owned(&self) -> Key {
        match self {
            KeyRef::Int(k) => Key::Int(*k),
            KeyRef::Bytes(b) => Key::Bytes(b.to_vec()),
        }
    }
}

/// One key, owned.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Key {
    Int(i64),
    Bytes(Vec<u8>),
}

impl Key {
    /// A borrowed view.
    pub fn as_ref(&self) -> KeyRef<'_> {
        match self {
            Key::Int(k) => KeyRef::Int(*k),
            Key::Bytes(b) => KeyRef::Bytes(b),
        }
    }
}

impl From<i64> for Key {
    fn from(k: i64) -> Self {
        Key::Int(k)
    }
}

impl From<&str> for Key {
    fn from(k: &str) -> Self {
        Key::Bytes(k.as_bytes().to_vec())
    }
}

/// A column of keys, one a node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Keys {
    Int(Vec<i64>),
    /// Byte strings: `offsets` has one more entry than there are keys, from
    /// 0 to `data.len()`.
    Bytes {
        offsets: Vec<u64>,
        data: Vec<u8>,
    },
}

impl Keys {
    /// An empty column of `ty` keys.
    pub fn empty(ty: KeyType) -> Keys {
        match ty {
            KeyType::Int64 => Keys::Int(Vec::new()),
            KeyType::Bytes => Keys::Bytes {
                offsets: vec![0],
                data: Vec::new(),
            },
        }
    }

    /// A column of string keys.
    pub fn from_strs<S: AsRef<[u8]>>(keys: impl IntoIterator<Item = S>) -> Keys {
        let mut out = Keys::empty(KeyType::Bytes);
        for k in keys {
            out.push(KeyRef::Bytes(k.as_ref()))
                .expect("a bytes column takes bytes");
        }
        out
    }

    /// The keys' type.
    pub fn key_type(&self) -> KeyType {
        match self {
            Keys::Int(_) => KeyType::Int64,
            Keys::Bytes { .. } => KeyType::Bytes,
        }
    }

    /// The number of keys.
    pub fn len(&self) -> usize {
        match self {
            Keys::Int(v) => v.len(),
            Keys::Bytes { offsets, .. } => offsets.len().saturating_sub(1),
        }
    }

    /// Whether there are no keys.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Key `i`.
    pub fn get(&self, i: usize) -> KeyRef<'_> {
        match self {
            Keys::Int(v) => KeyRef::Int(v[i]),
            Keys::Bytes { offsets, data } => {
                KeyRef::Bytes(&data[offsets[i] as usize..offsets[i + 1] as usize])
            }
        }
    }

    /// Append a key of the column's type.
    pub fn push(&mut self, key: KeyRef<'_>) -> Result<()> {
        match (self, key) {
            (Keys::Int(v), KeyRef::Int(k)) => v.push(k),
            (Keys::Bytes { offsets, data }, KeyRef::Bytes(b)) => {
                data.extend_from_slice(b);
                offsets.push(data.len() as u64);
            }
            _ => return Err(invalid!("a key of the wrong type for its column")),
        }
        Ok(())
    }

    /// Append every key of `other`, which must have the same type.
    pub fn extend(&mut self, other: &Keys) -> Result<()> {
        for i in 0..other.len() {
            self.push(other.get(i))?;
        }
        Ok(())
    }
}

/// The 64-bit finalizer of SplitMix64 (and MurmurHash3): every input bit
/// affects every output bit.
#[inline]
pub fn mix64(mut x: u64) -> u64 {
    x ^= x >> 30;
    x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// The hash of an integer key: [`mix64`] of its bits.
#[inline]
pub fn hash_int(key: i64) -> u64 {
    mix64(key as u64)
}

/// The hash of a byte-string key: FNV-1a 64 over its bytes, then [`mix64`].
#[inline]
pub fn hash_bytes(key: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in key {
        h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    mix64(h)
}

/// The bucket of hash `h` among `n_buckets`.
#[inline]
pub fn bucket_of(h: u64, n_buckets: u64) -> u64 {
    ((u128::from(h) * u128::from(n_buckets)) >> 64) as u64
}

/// A built key index: the bytes of its two sections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyIndexBytes {
    pub records: Vec<u8>,
    pub buckets: Vec<u8>,
    pub n_records: u64,
    pub n_buckets: u64,
}

/// Build the key index of `(key, node)` pairs, about `bucket_records` to a
/// bucket. Refuses a key given twice.
pub fn build_key_index<'a>(
    pairs: impl Iterator<Item = (KeyRef<'a>, u32)>,
    bucket_records: u32,
) -> Result<KeyIndexBytes> {
    // (bucket order key, record's first eight bytes as a sortable value, node)
    let mut recs: Vec<(u64, u64, u32, &'a [u8])> = Vec::new();
    let mut is_int = true;
    for (key, node) in pairs {
        match key {
            // Flip the sign bit so that the unsigned order is the signed one.
            KeyRef::Int(k) => recs.push((hash_int(k), (k as u64) ^ (1 << 63), node, &[])),
            KeyRef::Bytes(b) => {
                is_int = false;
                let h = hash_bytes(b);
                recs.push((h, h, node, b));
            }
        }
    }
    let n = recs.len() as u64;
    if n > u64::from(u32::MAX) {
        return Err(invalid!("{n} keys is more than a key index holds"));
    }
    let n_buckets = n.div_ceil(u64::from(bucket_records.max(1))).max(1);
    for r in &mut recs {
        r.0 = bucket_of(r.0, n_buckets);
    }
    recs.sort_unstable();
    // Equal keys have equal hashes, so they sort next to each other, but for
    // the nodes between them of other keys with that hash (never seen in
    // practice with 64 bits; the scan below allows for it).
    for (i, a) in recs.iter().enumerate() {
        for b in recs[i + 1..].iter().take_while(|b| b.1 == a.1) {
            if a.3 == b.3 {
                return Err(if is_int {
                    invalid!("key {} is given twice", (a.1 ^ (1 << 63)) as i64)
                } else {
                    invalid!("key {:?} is given twice", String::from_utf8_lossy(a.3))
                });
            }
        }
    }
    let mut records = Vec::with_capacity(recs.len() * RECORD_LEN as usize);
    let mut starts = vec![0u32; n_buckets as usize + 1];
    for &(bucket, sortable, node, _) in &recs {
        starts[bucket as usize + 1] += 1;
        let first = if is_int {
            sortable ^ (1 << 63)
        } else {
            sortable
        };
        records.extend_from_slice(&first.to_le_bytes());
        records.extend_from_slice(&node.to_le_bytes());
    }
    for b in 0..n_buckets as usize {
        starts[b + 1] += starts[b];
    }
    let buckets = starts.iter().flat_map(|s| s.to_le_bytes()).collect();
    Ok(KeyIndexBytes {
        records,
        buckets,
        n_records: n,
        n_buckets,
    })
}

/// The byte range, within the bucket-starts section, of the two starts that
/// bound `key`'s bucket.
pub fn bucket_entry_range(key: KeyRef<'_>, n_buckets: u64) -> Range<u64> {
    let b = bucket_of(key.hash(), n_buckets);
    4 * b..4 * b + 8
}

/// The byte range, within the records section, of the bucket whose two
/// starts are `entry` (8 bytes), checked against the record count.
pub fn bucket_records_range(entry: &[u8], n_records: u64) -> Result<Range<u64>> {
    let (s, e) = (u64::from(u32_at(entry, 0)), u64::from(u32_at(entry, 4)));
    if s > e || e > n_records {
        return Err(corrupt!("a key bucket of records {s}..{e} of {n_records}"));
    }
    Ok(s * RECORD_LEN..e * RECORD_LEN)
}

/// The nodes `key` may be, from its bucket's records: exactly its node (or
/// none) for an integer key, and every node whose key has the same hash for
/// a byte string, to be confirmed against the key column.
pub fn candidates(bucket: &[u8], key: KeyRef<'_>, out: &mut Vec<u32>) {
    let n = bucket.len() / RECORD_LEN as usize;
    let first = |i: usize| u64_at(bucket, i * RECORD_LEN as usize);
    let node = |i: usize| u32_at(bucket, i * RECORD_LEN as usize + 8);
    match key {
        KeyRef::Int(k) => {
            // Sorted by key within the bucket.
            let (mut lo, mut hi) = (0usize, n);
            while lo < hi {
                let mid = (lo + hi) / 2;
                if (first(mid) as i64) < k {
                    lo = mid + 1;
                } else {
                    hi = mid;
                }
            }
            if lo < n && first(lo) as i64 == k {
                out.push(node(lo));
            }
        }
        KeyRef::Bytes(b) => {
            let h = hash_bytes(b);
            let (mut lo, mut hi) = (0usize, n);
            while lo < hi {
                let mid = (lo + hi) / 2;
                if first(mid) < h {
                    lo = mid + 1;
                } else {
                    hi = mid;
                }
            }
            while lo < n && first(lo) == h {
                out.push(node(lo));
                lo += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup(idx: &KeyIndexBytes, key: KeyRef<'_>) -> Vec<u32> {
        let e = bucket_entry_range(key, idx.n_buckets);
        let r = bucket_records_range(
            &idx.buckets[e.start as usize..e.end as usize],
            idx.n_records,
        )
        .unwrap();
        let mut out = Vec::new();
        candidates(
            &idx.records[r.start as usize..r.end as usize],
            key,
            &mut out,
        );
        out
    }

    #[test]
    fn integer_keys_are_found_exactly() {
        let keys: Vec<i64> = (0..5000).map(|i| (i * 7919 - 20_000) * 3).collect();
        let idx = build_key_index(
            keys.iter()
                .enumerate()
                .map(|(i, &k)| (KeyRef::Int(k), i as u32)),
            64,
        )
        .unwrap();
        assert!(idx.n_buckets > 50);
        for (i, &k) in keys.iter().enumerate() {
            assert_eq!(lookup(&idx, KeyRef::Int(k)), vec![i as u32]);
            assert_eq!(lookup(&idx, KeyRef::Int(k + 1)), Vec::<u32>::new());
        }
        assert!(lookup(&idx, KeyRef::Int(i64::MIN)).is_empty());
    }

    #[test]
    fn string_keys_are_candidates_by_hash() {
        let keys: Vec<String> = (0..3000).map(|i| format!("did:plc:{i:08x}")).collect();
        let idx = build_key_index(
            keys.iter()
                .enumerate()
                .map(|(i, k)| (KeyRef::Bytes(k.as_bytes()), i as u32)),
            100,
        )
        .unwrap();
        for (i, k) in keys.iter().enumerate() {
            assert_eq!(lookup(&idx, KeyRef::Bytes(k.as_bytes())), vec![i as u32]);
        }
        assert!(lookup(&idx, KeyRef::Bytes(b"nobody")).is_empty());
    }

    #[test]
    fn a_duplicate_integer_key_is_refused() {
        let pairs = [
            (KeyRef::Int(5), 0),
            (KeyRef::Int(9), 1),
            (KeyRef::Int(5), 2),
        ];
        assert!(build_key_index(pairs.into_iter(), 16).is_err());
    }

    #[test]
    fn buckets_are_even() {
        // Sequential integers and common-prefix strings both spread.
        let idx = build_key_index((0..200_000).map(|i| (KeyRef::Int(i), i as u32)), 2048).unwrap();
        let starts: Vec<u32> = idx
            .buckets
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        let largest = starts.windows(2).map(|w| w[1] - w[0]).max().unwrap();
        assert!(largest < 2048 + 6 * 46, "largest bucket {largest}");
    }
}
