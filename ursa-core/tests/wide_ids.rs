//! String ids of more bytes than `i32` offsets reach (URSA-45), at a limit
//! low enough to test: `limits::lower` puts the 2 GiB of the id store, and of
//! a column of ids that is given out, at a few KB. It is the whole process's,
//! which is why these tests have a binary of their own, and each holds it.
//!
//! What an id map gives must be the same strings whatever the offsets are, so
//! each test compares a map past the limit with the map of the same edges
//! within it.

use std::sync::Arc;

use arrow::array::{Array, ArrayRef, AsArray, LargeStringArray, StringArray, StringViewArray};
use arrow::datatypes::DataType;
use ursa_core::id_map::{gather_ids, limits, string_views, IdColumn, Nodes};
use ursa_core::{EdgeInterner, IdError, IdMap};

/// Ids of 0 to 60 bytes, some of more than one byte a character.
fn name(i: usize) -> String {
    match i {
        0 => String::new(),
        _ if i.is_multiple_of(7) => format!("é{i}"),
        _ => format!("did:plc:{i:0width$}", width = i % 50),
    }
}

/// Edge chunks over `n` nodes: long enough (`rows`) for every parallel path.
fn chunks(n: usize, rows: usize) -> Vec<(ArrayRef, ArrayRef)> {
    (0..3)
        .map(|c| {
            let id = |r: usize| name((r * 7919 + c * 31) % (n * (c + 1) / 3));
            let src: StringArray = (0..rows).map(|r| Some(id(r))).collect();
            let dst: StringArray = (0..rows).map(|r| Some(id(r * 3 + 1))).collect();
            (Arc::new(src) as ArrayRef, Arc::new(dst) as ArrayRef)
        })
        .collect()
}

fn intern(chunks: &[(ArrayRef, ArrayRef)], partitioned: bool) -> (IdMap, Vec<u32>, Vec<u32>) {
    let mut interner = EdgeInterner::with_capacity(0).partitioned(partitioned);
    for (s, d) in chunks {
        interner.push(s.as_ref(), d.as_ref()).unwrap();
    }
    interner.finish()
}

fn strings(column: &dyn Array) -> Vec<&str> {
    let ids = IdColumn::of(column).expect("strings");
    (0..column.len()).map(|i| ids.value(i)).collect()
}

fn is_wide(map: &IdMap) -> bool {
    map.user_id_array().data_type() == &DataType::LargeUtf8
}

#[test]
fn a_map_past_the_limit_holds_the_ids_of_one_within_it() {
    let limits = limits::lower(limits::MAX, limits::MAX);
    for (n, rows) in [(50, 200), (5_000, 40_000)] {
        let chunks = chunks(n, rows);
        for partitioned in [false, true] {
            limits.set(limits::MAX, limits::MAX);
            let (narrow, s, d) = intern(&chunks, partitioned);
            assert!(!is_wide(&narrow));
            let bytes = narrow.user_id_array().as_string::<i32>().values().len();
            // Past it from the first id, midway, at the last byte, and not.
            for most in [0, 1, bytes / 2, bytes - 1, bytes] {
                limits.set(most, limits::MAX);
                let (map, s2, d2) = intern(&chunks, partitioned);
                assert_eq!((&s, &d), (&s2, &d2), "limit {most} of {bytes}");
                assert_eq!(is_wide(&map), most < bytes, "limit {most} of {bytes}");
                assert_eq!(map.user_type(), DataType::Utf8);
                let (ids, before) = (map.user_id_array(), narrow.user_id_array());
                assert_eq!(strings(&ids), strings(&before));
                assert_eq!(map.lookup_table(), narrow.lookup_table());
                assert_eq!(
                    map.dense_from_array(&before).unwrap(),
                    (0..map.len() as u32).map(Some).collect::<Vec<_>>()
                );
                let nobody = StringArray::from(vec!["nobody"]);
                assert_eq!(map.dense_from_array(&nobody).unwrap(), vec![None]);
                assert_eq!(
                    map.gather_user(&s).as_ref(),
                    narrow.gather_user(&s).as_ref()
                );
                // Rebuilt from its column: as a stored index is, or whole.
                for ids in [&ids, &before] {
                    let rebuilt = IdMap::from_user_ids(ids.as_ref()).unwrap();
                    assert_eq!(
                        rebuilt.user_id_array().as_ref(),
                        map.user_id_array().as_ref()
                    );
                    let stored = IdMap::from_stored_ids(Arc::clone(ids), None).unwrap();
                    assert_eq!(stored.dense_from_array(&before).unwrap().len(), map.len());
                    assert_eq!(strings(&stored.user_id_array()), strings(&before));
                }
                // Renumbered (#172).
                let order: Vec<u32> = (0..map.len() as u32).rev().collect();
                let reordered = map.reordered(&order);
                assert_eq!(is_wide(&reordered), is_wide(&map));
                let mut reversed = strings(&before);
                reversed.reverse();
                assert_eq!(strings(&reordered.user_id_array()), reversed);
            }
        }
    }
}

/// A `LargeUtf8` id column past the limit is used as it lies, no copy.
#[test]
fn a_stored_wide_column_is_not_copied() {
    let _limits = limits::lower(100, 100);
    let column: LargeStringArray = (0..500).map(|i| Some(name(i))).collect();
    let ids: ArrayRef = Arc::new(column.clone());
    let map = IdMap::from_stored_ids(ids, None).unwrap();
    let held = map.user_id_array();
    let held = held.as_string::<i64>();
    assert_eq!(held.values().as_ptr(), column.values().as_ptr());
    let run = map.user_ids(Nodes::All(5..8)).unwrap();
    let run = run.as_string::<i32>();
    let start = column.value_offsets()[5] as usize;
    assert_eq!(run.values().as_ptr(), column.values()[start..].as_ptr());
}

/// The rows of a batch are as many as fit: the cuts a row at a time gives.
#[test]
fn rows_are_cut_where_a_column_would_pass_the_limit() {
    let limits = limits::lower(1_000, limits::MAX);
    let n = 5_000;
    let ids: StringArray = (0..n).map(|i| Some(name(i))).collect();
    let map = IdMap::from_user_ids(&ids).unwrap();
    for rows in [0, 1, 7, 3_000, 100_000] {
        let a: Vec<u32> = (0..rows).map(|r| (r * 7919 % n) as u32).collect();
        let b: Vec<u32> = (0..rows).map(|r| (r * r % 40) as u32).collect();
        for most in [1, 40, 59, 1_000, 70_000, 1 << 20, 1 << 30] {
            limits.set(1_000, most);
            let mut columns = vec![Nodes::List(&a), Nodes::List(&b)];
            if rows <= n {
                columns.push(Nodes::All(n - rows..n));
            }
            let mut expected = Vec::new();
            let (mut start, mut held) = (0, vec![0; columns.len()]);
            for row in 0..rows {
                let at = |c: usize| match c {
                    0 => a[row] as usize,
                    1 => b[row] as usize,
                    _ => n - rows + row,
                };
                let lengths: Vec<usize> = (0..held.len()).map(|c| ids.value(at(c)).len()).collect();
                if row > start && held.iter().zip(&lengths).any(|(h, l)| h + l > most) {
                    expected.push(start..row);
                    start = row;
                    held.fill(0);
                }
                held.iter_mut().zip(lengths).for_each(|(h, l)| *h += l);
            }
            expected.push(start..rows);
            let cuts = map.id_cuts(rows, &columns);
            assert_eq!(cuts, expected, "{rows} rows, {most} bytes");
            for cut in cuts {
                for column in &columns {
                    let part = column.slice(cut.clone());
                    assert!(map.ids_fit(part.clone()));
                    let ids = map.user_ids(part).unwrap();
                    assert_eq!(ids.len(), cut.len());
                    assert_eq!(ids.data_type(), &DataType::Utf8);
                }
            }
            if expected.len() > 1 {
                assert!(!columns.iter().all(|c| map.ids_fit(c.clone())));
                let whole = columns.iter().map(|c| map.user_ids(c.clone()));
                assert!(whole
                    .into_iter()
                    .any(|r| r == Err(IdError::IdBytesOverflow)));
            }
        }
    }
    let ints = IdMap::from_ids(0..100);
    assert_eq!(ints.id_cuts(100, &[Nodes::All(0..100)]), vec![0..100]);
}

/// Views have no limit: a store past it is several buffers of the same
/// bytes, each id whole in one.
#[test]
fn views_of_a_wide_store_are_its_strings() {
    let limits = limits::lower(100, 100);
    let n = 40_000;
    let distinct: Vec<String> = (0..n).map(name).collect();
    let ids: StringArray = distinct.iter().map(Some).collect();
    let map = IdMap::from_user_ids(&ids).unwrap();
    assert!(is_wide(&map));
    let store = map.user_id_array();
    let held = store.as_string::<i64>().values().clone();
    let dense: Vec<u32> = (0..n as u32).map(|r| r * 7919 % n as u32).collect();
    let others = StringArray::from(vec!["one of the other source's ids", "x"]);
    for most in [2, 64, 1 << 12, limits::MAX] {
        limits.set(100, most);
        for (view, nodes) in [
            (map.gather_view(&dense).unwrap(), dense.clone()),
            (
                map.view_ids(Nodes::All(10..n)).unwrap(),
                (10..n as u32).collect(),
            ),
        ] {
            view.to_data().validate_full().unwrap();
            assert!(view
                .iter()
                .zip(&nodes)
                .all(|(v, &d)| v == Some(&distinct[d as usize])));
            assert_eq!(view.data_buffers().len() == 1, held.len() <= most);
            let range = held.as_slice().as_ptr_range();
            assert!(view
                .data_buffers()
                .iter()
                .all(|b| range.contains(&b.as_ptr())));
            assert!(view.views().iter().all(|&v| {
                let v = arrow::array::ByteView::from(v);
                v.length <= 12 || v.offset as usize <= most
            }));
        }
        // Two sources, the narrow one first and last.
        let (wide, narrow) = (IdColumn::of(&store).unwrap(), IdColumn::Utf8(&others));
        for sources in [[wide, narrow], [narrow, wide]] {
            let at = |r: usize| match (r % 3, r % 2) {
                (0, _) => (usize::from(matches!(sources[0], IdColumn::Large(_))), r % 2),
                _ => (usize::from(matches!(sources[1], IdColumn::Large(_))), r),
            };
            let views: StringViewArray = string_views(&sources, 900, at);
            views.to_data().validate_full().unwrap();
            let expected = |r: usize| match r % 3 {
                0 => others.value(r % 2),
                _ => distinct[r].as_str(),
            };
            assert!((0..900).all(|r| views.value(r) == expected(r)));
            match gather_ids(&sources, 900, at) {
                Ok(ids) => assert!((0..900).all(|r| ids.value(r) == expected(r))),
                Err(e) => assert_eq!((e, most < 60_000), (IdError::IdBytesOverflow, true)),
            }
            let one = gather_ids(&sources, 1, |_| at(1)).unwrap();
            assert_eq!(one.value(0), expected(1));
        }
    }
}

/// A vertex table's nodes, and edges interned before them, past the limit.
#[test]
fn a_fixed_node_set_past_the_limit() {
    let limits = limits::lower(limits::MAX, limits::MAX);
    let n = 5_000;
    let keys: StringArray = (0..n).map(|i| Some(name(i))).collect();
    // Edges over twice as many ids: half are dropped.
    let chunks = chunks(2 * n, 40_000);
    let build = || {
        let mut interner = EdgeInterner::with_capacity(0);
        interner.push_nodes(&keys).unwrap();
        interner.close_nodes();
        let mut early = EdgeInterner::provisional(0).partitioned(true);
        for (s, d) in &chunks {
            early.push(s.as_ref(), d.as_ref()).unwrap();
        }
        interner.adopt(early).unwrap();
        for (s, d) in &chunks {
            interner.push(s.as_ref(), d.as_ref()).unwrap();
        }
        let dropped = interner.n_dropped();
        let (map, s, d) = interner.finish();
        (map, s, d, dropped)
    };
    let narrow = build();
    limits.set(1_000, 1_000);
    let wide = build();
    assert!(is_wide(&wide.0) && !is_wide(&narrow.0));
    assert!(wide.3 > 0);
    assert_eq!((&wide.1, &wide.2, wide.3), (&narrow.1, &narrow.2, narrow.3));
    assert_eq!(
        strings(&wide.0.user_id_array()),
        strings(&narrow.0.user_id_array())
    );
}
