//! Damaged, truncated and hostile files: a reader must fail cleanly. It
//! never panics, never reads out of bounds, never allocates without bound,
//! and never returns a wrong answer from a file that was only cut short.

mod common;

use common::{Model, Rng};
use ursa_format::header::{crc32, MAGIC};
use ursa_format::io::{MemSource, Session};
use ursa_format::keys::Key;
use ursa_format::paged::Page;
use ursa_format::segment::{AdjKind, OpenOptions, Segment};
use ursa_format::table::Changes;
use ursa_format::view::{Direction, View};
use ursa_format::writer::{write_delta, DeltaEdges, DeltaInput, NodeGroup, WriteOptions};
use ursa_format::{Error, Result};

fn opts() -> WriteOptions {
    WriteOptions {
        page_size: 256,
        key_page_size: 256,
        dir_chunk: 4,
        bucket_records: 8,
        // Some directories in the prelude, some after it.
        prelude_budget: 2600,
        ..WriteOptions::default()
    }
}

fn sample() -> (Model, Vec<u8>) {
    let mut rng = Rng(21);
    let mut model = Model::random(&mut rng, 90, 700);
    model.kill(7);
    let bytes = model.write(&opts());
    (model, bytes)
}

fn session_of(bytes: &[u8], verify: bool) -> (Session, u32) {
    let mut session = Session::new();
    session.policy.verify = verify;
    session.limits.max_page = 1 << 20;
    session.limits.max_prelude = 1 << 20;
    session.limits.max_rounds = 64;
    let file = session.add_file(MemSource::new(bytes.to_vec()));
    (session, file)
}

/// Every read the crate has, over a file that may be anything. Returns the
/// neighbour lists and keys it read, or the first error.
#[allow(clippy::type_complexity)]
fn exercise(
    bytes: &[u8],
    verify: bool,
    open: &OpenOptions,
) -> Result<(Vec<Vec<u32>>, Vec<Option<Key>>)> {
    let (session, file) = session_of(bytes, verify);
    let seg = session.run(|ctx| Segment::open(ctx, file, open))?;
    let n = seg.nodes_end().min(400);
    let mut lists = Vec::new();
    let mut keys = Vec::new();
    for v in 0..n {
        keys.push(session.run(|ctx| seg.with_key(ctx, v, |k| k.map(|k| k.to_owned())))?);
    }
    for (table, key) in [("person", Key::Int(7879)), ("tag", Key::from("tag:00040/"))] {
        let _ = session.run(|ctx| seg.lookup(ctx, table, key.as_ref()));
    }
    let tables = seg.meta().edge_tables.len().min(8);
    for t in 0..tables {
        for kind in [AdjKind::Out, AdjKind::In, AdjKind::DelOut, AdjKind::DelIn] {
            for v in 0..n {
                let mut out = Vec::new();
                session.run(|ctx| seg.neighbors(ctx, t, kind, v, &mut out))?;
                session.run(|ctx| seg.edge_slots(ctx, t, kind, v))?;
                lists.push(out);
            }
            let mut budget = 100_000u32;
            seg.scan(&session, t, kind, 4096, |_, ns| {
                budget = budget.saturating_sub(ns.len() as u32 + 1);
                if budget == 0 {
                    return Err(Error::Limit("the scan is too long for a test".into()));
                }
                Ok(())
            })?;
        }
    }
    for c in 0..seg.columns().count().min(4) {
        for v in 0..n {
            session.run(|ctx| seg.value(ctx, c, v))?;
        }
    }
    if let Ok(view) = View::single(seg.clone()) {
        for t in 0..tables {
            let _ = session.run(|ctx| view.k_hop(ctx, t, Direction::Out, &[0, 1], 3, 500));
        }
    }
    seg.verify_all(&session)?;
    Ok((lists, keys))
}

#[test]
fn a_cut_file_is_an_error_or_the_truth() {
    let (_, bytes) = sample();
    let open = OpenOptions::default();
    let truth = exercise(&bytes, true, &open).unwrap();
    for len in (0..bytes.len())
        .step_by(7)
        .chain(bytes.len() - 40..bytes.len())
    {
        // `exercise` ends with `verify_all`, which reads the footer, so no
        // cut file passes; before it, whatever was read was right.
        assert!(
            exercise(&bytes[..len], true, &open).is_err(),
            "cut to {len} bytes"
        );
    }
    // Without the final check, a read that succeeds on a cut file is right.
    // (Cut in the last adjacency, so that the first is whole.)
    let (session, file) = session_of(&bytes[..bytes.len() - 300], true);
    if let Ok(seg) = session.run(|ctx| Segment::open(ctx, file, &open)) {
        let mut right = 0;
        for v in 0..seg.nodes_end() {
            let mut out = Vec::new();
            if session
                .run(|ctx| seg.neighbors(ctx, 0, AdjKind::Out, v, &mut out))
                .is_ok()
            {
                assert_eq!(out, truth.0[v as usize]);
                right += 1;
            }
        }
        assert!(right > 0);
    }
}

#[test]
fn every_flipped_bit_is_caught() {
    // Every byte of the file is under a checksum or is zero padding, so no
    // single flipped bit survives a full verification.
    let (_, bytes) = sample();
    let open = OpenOptions {
        full: true,
        ..OpenOptions::default()
    };
    exercise(&bytes, true, &open).unwrap();
    let mut rng = Rng(3);
    for at in 0..bytes.len() {
        let mut bad = bytes.clone();
        bad[at] ^= 1 << rng.below(8);
        assert!(exercise(&bad, true, &open).is_err(), "a flip at byte {at}");
    }
}

/// Recompute every checksum a file carries that this function can find, so
/// that a mutation is not stopped at the first CRC.
fn reseal(bytes: &mut [u8]) {
    let u32_at = |b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap());
    let u64_at = |b: &[u8], at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap());
    if bytes.len() < 96 {
        return;
    }
    let header_len = u32_at(bytes, 12) as usize;
    let n = u32_at(bytes, 48) as usize;
    let entry = u32_at(bytes, 52) as usize;
    if entry < 40 || n > 4096 || header_len < 80 {
        return;
    }
    let dir_end = header_len.saturating_add(n.saturating_mul(entry));
    if dir_end > bytes.len() {
        return;
    }
    for i in 0..n {
        let e = header_len + i * entry;
        let (offset, len) = (u64_at(bytes, e + 8), u64_at(bytes, e + 16));
        if let Some(end) = offset
            .checked_add(len)
            .filter(|&end| end <= bytes.len() as u64)
        {
            let (offset, end) = (offset as usize, end as usize);
            let crc = if &bytes[e..e + 4] == b"PAGE" {
                // Each page's own CRC, then the CRC of those CRCs.
                let mut crcs = Vec::new();
                let mut at = offset;
                while at + 24 <= end {
                    let Ok(len) = Page::len_from_header(&bytes[at..end]) else {
                        break;
                    };
                    let len = len as usize;
                    if len < 32 || len > end - at {
                        break;
                    }
                    let crc = crc32(&bytes[at..at + len - 4]);
                    bytes[at + len - 4..at + len].copy_from_slice(&crc.to_le_bytes());
                    crcs.extend_from_slice(&crc.to_le_bytes());
                    at += len;
                }
                crc32(&crcs)
            } else {
                crc32(&bytes[offset..end])
            };
            bytes[e + 36..e + 40].copy_from_slice(&crc.to_le_bytes());
        }
    }
    let crc = crc32(&bytes[header_len..dir_end]);
    bytes[72..76].copy_from_slice(&crc.to_le_bytes());
    let crc = crc32(&bytes[..76]);
    bytes[76..80].copy_from_slice(&crc.to_le_bytes());
    let at = bytes.len() - 8;
    bytes[at..at + 4].copy_from_slice(&crc.to_le_bytes());
}

#[test]
fn resealed_mutations_never_panic() {
    // Mutate a good file anywhere, fix the checksums so the mutation gets
    // past them, and run every read, with and without page checksums. The
    // test is that this returns: an error or an answer, not a panic, a hang
    // or a huge allocation.
    let (_, base) = sample();
    let delta = {
        let mut rng = Rng(77);
        let add: Vec<(u32, u32)> = (0..300)
            .map(|_| (rng.below(95) as u32, rng.below(95) as u32))
            .collect();
        let del: Vec<(u32, u32)> = (0..80)
            .map(|_| (rng.below(90) as u32, rng.below(90) as u32))
            .collect();
        write_delta(
            &DeltaInput {
                node_start: 90,
                groups: vec![NodeGroup {
                    table: "person".into(),
                    keys: ursa_format::keys::Keys::Int(vec![-1, -2, -3, -4, -5]),
                }],
                dead: vec![3, 91],
                edge_tables: vec![DeltaEdges {
                    name: "follows".into(),
                    source: "person".into(),
                    destination: "person".into(),
                    add,
                    del,
                }],
            },
            &opts(),
        )
        .unwrap()
    };
    let _ = Changes::default();
    let mut rng = Rng(1234);
    let (mut errors, mut answers) = (0u32, 0u32);
    for good in [&base, &delta] {
        // Where the metadata JSON is: section 0, by the writer's layout.
        let meta_at = u64::from_le_bytes(good[88..96].try_into().unwrap()) as usize;
        let meta_len = u64::from_le_bytes(good[96..104].try_into().unwrap()) as usize;
        let prelude = u32::from_le_bytes(good[40..44].try_into().unwrap()) as usize;
        for round in 0..2500u32 {
            let mut bad = good.clone();
            match round % 5 {
                // A digit of the metadata becomes another digit.
                0 | 1 => {
                    for _ in 0..1 + rng.below(3) {
                        let at = meta_at + rng.below(meta_len as u64) as usize;
                        if bad[at].is_ascii_digit() {
                            bad[at] = b'0' + rng.below(10) as u8;
                        }
                    }
                }
                // Bytes of the prelude (header, directory, roots).
                2 => {
                    for _ in 0..1 + rng.below(4) {
                        let at = 8 + rng.below(prelude as u64 - 8) as usize;
                        bad[at] = rng.next() as u8;
                    }
                }
                // Bytes anywhere.
                3 => {
                    for _ in 0..1 + rng.below(6) {
                        let at = rng.below(bad.len() as u64) as usize;
                        bad[at] = rng.next() as u8;
                    }
                }
                // A run of bytes set to 0xff or 0, anywhere.
                _ => {
                    let at = rng.below(bad.len() as u64) as usize;
                    let len = (1 + rng.below(24) as usize).min(bad.len() - at);
                    let fill = if rng.chance(50) { 0xff } else { 0 };
                    bad[at..at + len].fill(fill);
                }
            }
            reseal(&mut bad);
            for verify in [true, false] {
                let open = OpenOptions {
                    full: round % 2 == 0,
                    first_read: if round % 3 == 0 { 100 } else { 64 << 10 },
                    ..OpenOptions::default()
                };
                match exercise(&bad, verify, &open) {
                    Ok(_) => answers += 1,
                    Err(_) => errors += 1,
                }
            }
        }
    }
    // Most mutations are caught; some land where they change nothing a
    // reader checks (a key's value, with page checksums off).
    assert!(
        errors > 2000 && answers > 0,
        "{errors} errors, {answers} answers"
    );
}

#[test]
fn garbage_is_refused() {
    let mut rng = Rng(99);
    let open = OpenOptions::default();
    for round in 0..2000 {
        let len = rng.below(600) as usize;
        let mut bytes: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
        if round % 2 == 0 && len >= 8 {
            // The right magic gets it further.
            bytes[..8].copy_from_slice(&MAGIC);
            if round % 4 == 0 && len >= 96 {
                bytes[8..12].copy_from_slice(&[1, 0, 0, 0]);
                bytes[12..16].copy_from_slice(&80u32.to_le_bytes());
                bytes[16..24].fill(0);
                bytes[32..40].copy_from_slice(&(len as u64).to_le_bytes());
                bytes[48..52].copy_from_slice(&(rng.below(3) as u32).to_le_bytes());
                bytes[52..56].copy_from_slice(&40u32.to_le_bytes());
                reseal(&mut bytes);
            }
        }
        assert!(exercise(&bytes, true, &open).is_err());
    }
}
