//! The specification's worked example (`design/graph-index-format.md`,
//! "A worked example"), pinned byte for byte, and the properties of the
//! format the specification states that no other test pins.
//!
//! If a test here fails because the layout changed on purpose, the
//! specification's example must change with it: run
//! `cargo run -p ursa-format --example inspect` and paste its output.

use ursa_format::graph::Csr;
use ursa_format::header::{crc32, hex, Header, FOOTER_MAGIC, MAGIC};
use ursa_format::io::{MemSource, Session};
use ursa_format::keys::{hash_bytes, hash_int, mix64, Keys};
use ursa_format::segment::{OpenOptions, Segment};
use ursa_format::writer::{write_base, BaseInput, EdgeTable, NodeGroup, WriteOptions};

/// Three people with keys 10, 20, 30; 10 follows 20 and 30 (or the edges
/// given).
fn example(edges: &[(u32, u32)]) -> Vec<u8> {
    let out = Csr::from_edges(3, edges).unwrap();
    let inc = out.transpose();
    write_base(
        &BaseInput {
            groups: vec![NodeGroup {
                table: "person".into(),
                keys: Keys::Int(vec![10, 20, 30]),
            }],
            dead: vec![],
            edge_tables: vec![EdgeTable {
                name: "follows".into(),
                source: "person".into(),
                destination: "person".into(),
                out: &out,
                in_: Some(&inc),
                columns: vec![],
            }],
            columns: vec![],
        },
        &WriteOptions {
            // The worked example's bytes name a fixed writer (section 4.15).
            writer: Some("ursa-format 0.16.0-dev".into()),
            ..WriteOptions::default()
        },
    )
    .unwrap()
}

#[test]
fn the_worked_example_is_byte_for_byte_the_specification() {
    let bytes = example(&[(0, 1), (0, 2)]);
    assert_eq!(bytes.len(), 1720);
    let h = Header::decode(&bytes).unwrap();
    assert_eq!((h.major, h.minor, h.header_len), (1, 0, 80));
    assert_eq!((h.prelude_len, h.open_len, h.file_len), (1472, 1472, 1720));
    assert_eq!((h.n_sections, h.section_entry_len), (10, 40));
    assert_eq!(&bytes[..8], &MAGIC);
    assert_eq!(&bytes[1716..], &FOOTER_MAGIC);

    let sections = h.decode_directory(&bytes).unwrap();
    let got: Vec<(String, u64, u64, u64, u32)> = sections
        .iter()
        .map(|s| {
            (
                String::from_utf8_lossy(&s.tag).into_owned(),
                s.offset,
                s.len,
                s.count,
                s.width,
            )
        })
        .collect();
    let want = [
        ("META", 512, 605, 0, 0),
        ("KCOL", 1472, 24, 3, 8),
        ("KREC", 1536, 36, 3, 12),
        ("KBKT", 1280, 8, 2, 4),
        ("PAGE", 1600, 40, 1, 0),
        ("PDIR", 1344, 8, 1, 8),
        ("PROO", 1152, 32, 2, 16),
        ("PAGE", 1664, 40, 1, 0),
        ("PDIR", 1408, 8, 1, 8),
        ("PROO", 1216, 32, 2, 16),
    ];
    for (g, w) in got.iter().zip(want) {
        assert_eq!((g.0.as_str(), g.1, g.2, g.3, g.4), w);
    }

    // The out-adjacency's one page, as the specification prints it.
    let page = &bytes[1600..1640];
    #[rustfmt::skip]
    let want_page: [u8; 36] = [
        0, 0, 0, 0,             // first node 0
        3, 0, 0, 0,             // three nodes
        0, 0, 0, 0, 0, 0, 0, 0, // no edges before this page
        0, 0, 0, 0,             // flags: dense, narrow
        2, 0, 0, 0,             // two bytes of body
        0, 0, 2, 0, 2, 0, 2, 0, // offsets 0, 2, 2, 2
        1, 1,                   // node 0: neighbour 1, then a gap of 1
        0, 0,                   // padding
    ];
    assert_eq!(&page[..36], &want_page);
    assert_eq!(page[36..], crc32(&page[..36]).to_le_bytes());
    // A pages section's checksum is the CRC-32 of its pages' CRC fields.
    assert_eq!(sections[4].crc, crc32(&page[36..]));

    // The key index: one bucket; records sorted by key.
    assert_eq!(&bytes[1280..1288], &[0, 0, 0, 0, 3, 0, 0, 0]);
    let mut records = Vec::new();
    for (key, node) in [(10i64, 0u32), (20, 1), (30, 2)] {
        records.extend_from_slice(&key.to_le_bytes());
        records.extend_from_slice(&node.to_le_bytes());
    }
    assert_eq!(&bytes[1536..1572], &records[..]);

    // The whole file, so that no byte moves unnoticed.
    assert_eq!(
        (hex(&h.file_id), crc32(&bytes)),
        (EXAMPLE_FILE_ID.to_string(), EXAMPLE_FILE_CRC),
        "the worked example changed: update the specification"
    );
}

/// The example's file id and the CRC-32 of the whole file, as the
/// specification prints them.
const EXAMPLE_FILE_ID: &str = "b73d8f74fc0ab1236dc4bc2bdc4df7dd";
const EXAMPLE_FILE_CRC: u32 = 0x61a3_f4f4;

#[test]
fn the_hashes_are_the_ones_the_specification_gives() {
    // SplitMix64's finalizer, and FNV-1a 64 under it.
    assert_eq!(mix64(0), 0);
    assert_eq!(mix64(1), 0x5692_161d_100b_05e5);
    assert_eq!(hash_int(-1), mix64(u64::MAX));
    assert_eq!(hash_bytes(b""), mix64(0xcbf2_9ce4_8422_2325));
    assert_eq!(hash_bytes(b"a"), mix64(0xaf63_dc4c_8601_ec8c));
}

#[test]
fn files_of_one_layout_and_different_edges_have_different_ids() {
    // The same page lengths, the same counts, one neighbour changed. The
    // file id is made from the section directory, so every section's
    // checksum there must depend on what the section holds. (The CRC-32 of
    // a run of pages that each end in their own CRC-32 does not: that is
    // why a pages section's checksum is the CRC of its pages' CRCs.)
    let a = example(&[(0, 1), (1, 2)]);
    let b = example(&[(0, 2), (1, 2)]);
    assert_eq!(a.len(), b.len());
    let (ha, hb) = (Header::decode(&a).unwrap(), Header::decode(&b).unwrap());
    assert_ne!(ha.file_id, hb.file_id);
    let (sa, sb) = (
        ha.decode_directory(&a).unwrap(),
        hb.decode_directory(&b).unwrap(),
    );
    // Out and in pages both differ; nothing else does.
    let differing: Vec<usize> = (0..sa.len()).filter(|&i| sa[i].crc != sb[i].crc).collect();
    assert_eq!(differing, vec![4, 7]);
}

#[test]
fn a_full_verification_passes_on_a_file_held_whole_and_on_one_fetched() {
    let bytes = example(&[(0, 1), (0, 2)]);
    let mut whole = Session::new();
    let f = whole.add_whole(std::sync::Arc::new(bytes.clone()));
    let seg = whole
        .run(|ctx| Segment::open(ctx, f, &OpenOptions::default()))
        .unwrap();
    seg.verify_all(&whole).unwrap();
    assert_eq!(whole.stats().requests, 0, "nothing is fetched from a map");

    let mut remote = Session::new();
    let f = remote.add_file(MemSource::new(bytes));
    let seg = remote
        .run(|ctx| Segment::open(ctx, f, &OpenOptions::default()))
        .unwrap();
    seg.verify_all(&remote).unwrap();
}
