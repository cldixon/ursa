//! String ids are interned exactly as a plain map would intern them (URSA-71).
//!
//! The interner skips work for a row whose id is the previous row's, looks
//! ids up in parallel on a long chunk, and keeps a hash beside each id. None
//! of that may show: the dense ids, the id column, the dropped rows and every
//! lookup must be those of the reference here, a `HashMap` that gives each id
//! its first-seen number, reading the rows in order and a row's source before
//! its destination.
//!
//! The chunks are random: long runs of one source, no runs at all, runs that
//! continue across a chunk boundary, nulls, the three Arrow string layouts
//! (mixed between chunks and between the two columns), sliced arrays, and
//! lengths from nothing to more than the 32,768 rows from which a chunk is
//! interned in parallel.
//!
//! Each test runs both ways an interner can work on a long chunk: with one
//! table and a serial pass for the new ids, and partitioned by hash
//! (`EdgeInterner::partitioned`, URSA-102), which must give the same.

use std::collections::HashMap;
use std::sync::Arc;

use arrow::array::{Array, ArrayRef, LargeStringArray, StringArray, StringViewArray};
use ursa_core::{EdgeInterner, IdError, IdMap};

/// splitmix64.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
}

/// `n` distinct ids of many shapes: empty, shorter and longer than the 12
/// bytes a string view holds inline, of one length with a shared prefix and
/// a difference only in the last bytes, and multi-byte.
fn pool(n: usize) -> Vec<String> {
    (0..n)
        .map(|i| match i % 7 {
            0 if i == 0 => String::new(),
            0 => format!("{i}"),
            1 => format!("n{i:07}"),
            2 => format!("did:plc:{i:024}"),
            3 => format!("{i:024}:did:plc"),
            4 => format!("did:plc:abcdefghijklmnop{i:x}"),
            5 => format!("ü{i}é"),
            _ => format!("{}{i}", "x".repeat(i % 40)),
        })
        .collect()
}

/// How the ids of a column follow one another.
#[derive(Clone, Copy)]
enum Shape {
    /// Runs of one id, `mean` rows long on average.
    Runs { mean: usize },
    /// Every row drawn afresh.
    Fresh,
}

/// The rows of one column of one chunk: pool indices, `None` a null.
type Rows = Vec<Option<usize>>;

/// A column of pool indices (`None` a null) made one chunk at a time; a run
/// carries on from one chunk into the next.
struct Column {
    shape: Shape,
    current: usize,
    /// One row in this many is null; 0 for none.
    nulls: usize,
}

impl Column {
    fn chunk(&mut self, rng: &mut Rng, len: usize, seen: usize) -> Vec<Option<usize>> {
        (0..len)
            .map(|_| {
                let fresh = match self.shape {
                    Shape::Runs { mean } => rng.one_in(mean),
                    Shape::Fresh => true,
                };
                if fresh {
                    self.current = rng.below(seen);
                }
                (self.nulls == 0 || !rng.one_in(self.nulls)).then_some(self.current)
            })
            .collect()
    }
}

/// The ids as an Arrow array of a random string layout, sometimes a slice of
/// a longer one.
fn array(rng: &mut Rng, pool: &[String], rows: &[Option<usize>]) -> ArrayRef {
    let (before, after) = match rng.below(3) {
        0 => (rng.below(5), rng.below(5)),
        _ => (0, 0),
    };
    let padding = |n: usize| (0..n).map(|k| Some(pool[k % pool.len()].as_str()));
    let ids = padding(before)
        .chain(rows.iter().map(|r| r.map(|i| pool[i].as_str())))
        .chain(padding(after));
    let array: ArrayRef = match rng.below(3) {
        0 => Arc::new(ids.collect::<StringArray>()),
        1 => Arc::new(ids.collect::<LargeStringArray>()),
        _ => Arc::new(ids.collect::<StringViewArray>()),
    };
    array.slice(before, rows.len())
}

/// The reference: first-seen numbering in a `HashMap`.
#[derive(Default)]
struct Reference {
    dense: HashMap<String, u32>,
    ids: Vec<String>,
    src: Vec<u32>,
    dst: Vec<u32>,
    /// One per edge row: whether it was kept.
    kept: Vec<bool>,
}

impl Reference {
    fn intern(&mut self, id: &str) -> u32 {
        if let Some(&i) = self.dense.get(id) {
            return i;
        }
        let i = self.ids.len() as u32;
        self.dense.insert(id.to_string(), i);
        self.ids.push(id.to_string());
        i
    }

    /// Nodes given before the edges: a null is no node.
    fn push_nodes(&mut self, pool: &[String], rows: &[Option<usize>]) {
        for i in rows.iter().flatten() {
            self.intern(&pool[*i]);
        }
    }

    /// Edges with no fixed node set: a row with a null end is dropped whole,
    /// and the others intern their source, then their destination.
    fn push_open(&mut self, pool: &[String], src: &[Option<usize>], dst: &[Option<usize>]) {
        for (s, d) in src.iter().zip(dst) {
            let (Some(s), Some(d)) = (s, d) else {
                self.kept.push(false);
                continue;
            };
            let s = self.intern(&pool[*s]);
            let d = self.intern(&pool[*d]);
            self.src.push(s);
            self.dst.push(d);
            self.kept.push(true);
        }
    }

    /// Edges with a fixed node set: only a row between two nodes is kept.
    fn push_closed(&mut self, pool: &[String], src: &[Option<usize>], dst: &[Option<usize>]) {
        for (s, d) in src.iter().zip(dst) {
            let node = |i: &Option<usize>| i.and_then(|i| self.dense.get(&pool[i]).copied());
            match (node(s), node(d)) {
                (Some(s), Some(d)) => {
                    self.src.push(s);
                    self.dst.push(d);
                    self.kept.push(true);
                }
                _ => self.kept.push(false),
            }
        }
    }
}

/// Everything the interner gives is what the reference has.
fn assert_same(mut interner: EdgeInterner, reference: &Reference, pool: &[String], what: &str) {
    let dropped = reference.kept.iter().filter(|k| !**k).count() as u64;
    assert_eq!(interner.n_dropped(), dropped, "{what}: dropped rows");
    let kept = interner
        .kept_rows()
        .map(|k| k.iter().collect::<Vec<bool>>());
    match dropped {
        0 => assert!(
            kept.is_none_or(|k| k.iter().all(|&k| k)),
            "{what}: kept rows"
        ),
        _ => assert_eq!(kept.as_deref(), Some(&reference.kept[..]), "{what}: kept"),
    }
    let (map, src, dst) = interner.finish();
    assert!(src == reference.src, "{what}: the dense sources differ");
    assert!(
        dst == reference.dst,
        "{what}: the dense destinations differ"
    );
    if reference.ids.is_empty() && map.user_type() != arrow::datatypes::DataType::Utf8 {
        // Nothing was pushed: the empty map has integer ids.
        assert!(map.is_empty());
        return;
    }
    // The id column, as its buffers.
    let column = map.user_id_array();
    let column = column
        .as_any()
        .downcast_ref::<StringArray>()
        .expect("a Utf8 id column");
    let expected: StringArray = reference.ids.iter().map(|s| Some(s.as_str())).collect();
    assert_eq!(column, &expected, "{what}: the id column");
    assert_eq!(column.value_data(), expected.value_data(), "{what}: bytes");
    assert_eq!(
        column.value_offsets(),
        expected.value_offsets(),
        "{what}: offsets"
    );
    // The lookup table a stored index would hold: that of the same ids.
    let rebuilt = IdMap::from_user_ids(&expected).expect("distinct ids");
    assert_eq!(
        map.lookup_table().expect("a table"),
        rebuilt.lookup_table().expect("a table"),
        "{what}: the lookup table"
    );
    // Every id of the pool is found where the reference has it, or not at all.
    let asked: StringViewArray = pool.iter().map(|s| Some(s.as_str())).collect();
    let found = map.dense_from_array(&asked).expect("string ids");
    let expected: Vec<Option<u32>> = pool
        .iter()
        .map(|id| reference.dense.get(id).copied())
        .collect();
    assert!(found == expected, "{what}: lookups differ");
    // And the dense ends name the ids they were given as.
    let gathered = map.gather_user(&src[..src.len().min(5000)]);
    let gathered = gathered.as_any().downcast_ref::<StringArray>().unwrap();
    for (k, &s) in src.iter().take(5000).enumerate() {
        assert_eq!(gathered.value(k), reference.ids[s as usize], "{what}");
    }
}

/// Chunk lengths around the sizes that matter: nothing, one row, the 4,096
/// rows of a parallel task, and the 32,768 from which a chunk is parallel.
const LENGTHS: &[usize] = &[
    0, 1, 2, 7, 100, 4095, 4096, 4097, 9000, 32_767, 32_768, 40_000, 70_001,
];

struct Case {
    seed: u64,
    pool: usize,
    src: Shape,
    dst: Shape,
    chunks: usize,
}

const CASES: &[Case] = &[
    // Grouped by source, as an edge list usually is.
    Case {
        seed: 1,
        pool: 3000,
        src: Shape::Runs { mean: 60 },
        dst: Shape::Fresh,
        chunks: 14,
    },
    // Very long runs: whole parallel tasks of one id.
    Case {
        seed: 2,
        pool: 500,
        src: Shape::Runs { mean: 9000 },
        dst: Shape::Runs { mean: 3 },
        chunks: 12,
    },
    // No runs, and many ids: most rows of the early chunks are new.
    Case {
        seed: 3,
        pool: 200_000,
        src: Shape::Fresh,
        dst: Shape::Fresh,
        chunks: 10,
    },
    // Few ids, so a fresh draw often repeats the last by chance.
    Case {
        seed: 4,
        pool: 3,
        src: Shape::Fresh,
        dst: Shape::Runs { mean: 2 },
        chunks: 12,
    },
    Case {
        seed: 5,
        pool: 50_000,
        src: Shape::Runs { mean: 5 },
        dst: Shape::Runs { mean: 200 },
        chunks: 16,
    },
];

/// The chunks of a case: the ids a chunk may draw from grow with the chunks,
/// so that later chunks hold both known and new ids.
fn chunks_of(case: &Case, nulls: usize, pool: &[String]) -> Vec<(Rows, Rows)> {
    let mut rng = Rng(case.seed);
    let mut src = Column {
        shape: case.src,
        current: 0,
        nulls,
    };
    let mut dst = Column {
        shape: case.dst,
        current: 0,
        nulls,
    };
    (0..case.chunks)
        .map(|c| {
            // Every length once, then at random; the long ones are the ones
            // interned in parallel.
            let len = match LENGTHS.get(c) {
                Some(&len) => len,
                None => LENGTHS[rng.below(LENGTHS.len())],
            };
            let seen = (pool.len() * (c + 1) / case.chunks).max(1);
            (
                src.chunk(&mut rng, len, seen),
                dst.chunk(&mut rng, len, seen),
            )
        })
        .collect()
}

#[test]
fn edges_are_interned_as_a_plain_map_interns_them() {
    for case in CASES {
        for partitioned in [false, true] {
            let pool = pool(case.pool);
            let chunks = chunks_of(case, 0, &pool);
            let mut rng = Rng(case.seed ^ 0xA11A);
            let mut reference = Reference::default();
            let mut interner = EdgeInterner::with_capacity(0).partitioned(partitioned);
            for (src, dst) in &chunks {
                reference.push_open(&pool, src, dst);
                let (s, d) = (array(&mut rng, &pool, src), array(&mut rng, &pool, dst));
                interner.push(s.as_ref(), d.as_ref()).expect("no nulls");
            }
            let what = format!("case {}, partitioned {partitioned}", case.seed);
            assert_same(interner, &reference, &pool, &what);
        }
    }
}

#[test]
fn each_string_layout_alone_interns_the_same() {
    let case = &CASES[0];
    let pool = pool(case.pool);
    let chunks = chunks_of(case, 0, &pool);
    let mut reference = Reference::default();
    for (src, dst) in &chunks {
        reference.push_open(&pool, src, dst);
    }
    for layout in 0..3 {
        let column = |rows: &[Option<usize>]| -> ArrayRef {
            let ids = rows.iter().map(|r| r.map(|i| pool[i].as_str()));
            match layout {
                0 => Arc::new(ids.collect::<StringArray>()),
                1 => Arc::new(ids.collect::<LargeStringArray>()),
                _ => Arc::new(ids.collect::<StringViewArray>()),
            }
        };
        for partitioned in [false, true] {
            let mut interner = EdgeInterner::with_capacity(1000).partitioned(partitioned);
            for (src, dst) in &chunks {
                interner
                    .push(column(src).as_ref(), column(dst).as_ref())
                    .expect("no nulls");
            }
            let what = format!("layout {layout}, partitioned {partitioned}");
            assert_same(interner, &reference, &pool, &what);
        }
    }
}

#[test]
fn edges_with_null_ends_are_dropped_as_a_plain_map_drops_them() {
    for case in CASES {
        for (nulls, partitioned) in [(3, false), (5000, false), (3, true), (5000, true)] {
            let pool = pool(case.pool);
            let chunks = chunks_of(case, nulls, &pool);
            let mut rng = Rng(case.seed ^ 0xD0D0);
            let mut reference = Reference::default();
            let mut interner = EdgeInterner::with_capacity(0)
                .partitioned(partitioned)
                .dropping_nulls();
            for (src, dst) in &chunks {
                reference.push_open(&pool, src, dst);
                let (s, d) = (array(&mut rng, &pool, src), array(&mut rng, &pool, dst));
                interner.push(s.as_ref(), d.as_ref()).expect("nulls drop");
            }
            let what = format!(
                "case {}, one null in {nulls}, partitioned {partitioned}",
                case.seed
            );
            assert_same(interner, &reference, &pool, &what);
        }
    }
}

#[test]
fn a_null_end_is_refused_unless_nulls_are_dropped() {
    let pool = pool(100);
    for len in [10, 50_000] {
        let mut rng = Rng(9);
        let mut rows: Vec<Option<usize>> = (0..len).map(|i| Some(i % 100)).collect();
        let full = array(&mut rng, &pool, &rows);
        rows[len - 3] = None;
        let holed = array(&mut rng, &pool, &rows);
        for (s, d) in [(&full, &holed), (&holed, &full)] {
            for partitioned in [false, true] {
                let mut interner = EdgeInterner::with_capacity(len).partitioned(partitioned);
                assert_eq!(interner.push(s.as_ref(), d.as_ref()), Err(IdError::Null));
            }
        }
    }
}

#[test]
fn edges_over_a_fixed_node_set_are_those_of_a_plain_map() {
    for case in CASES {
        for (nulls, partitioned) in [(0, false), (40, false), (0, true), (40, true)] {
            let pool = pool(case.pool);
            let chunks = chunks_of(case, nulls, &pool);
            let mut rng = Rng(case.seed ^ 0xC105);
            // The nodes: some of the pool, in a random order, some twice,
            // with a null now and then.
            let n_nodes = (pool.len() * 3 / 4).max(1);
            let nodes: Vec<Option<usize>> = (0..n_nodes + n_nodes / 10)
                .map(|_| (!rng.one_in(50)).then(|| rng.below(n_nodes)))
                .collect();
            let node_chunks: Vec<&[Option<usize>]> = nodes.chunks(33_000).collect();

            let mut reference = Reference::default();
            let mut interner = EdgeInterner::with_capacity(0).partitioned(partitioned);
            let mut provisional = EdgeInterner::provisional(0).partitioned(partitioned);
            let mut after = EdgeInterner::with_capacity(0).partitioned(partitioned);
            for rows in &node_chunks {
                reference.push_nodes(&pool, rows);
                let ids = array(&mut rng, &pool, rows);
                interner.push_nodes(ids.as_ref()).expect("nodes");
                after.push_nodes(ids.as_ref()).expect("nodes");
            }
            interner.close_nodes();
            // The same edges three ways: pushed after the nodes, and interned
            // before the nodes were known (half of them) then adopted.
            for (c, (src, dst)) in chunks.iter().enumerate() {
                reference.push_closed(&pool, src, dst);
                let (s, d) = (array(&mut rng, &pool, src), array(&mut rng, &pool, dst));
                interner.push(s.as_ref(), d.as_ref()).expect("edges");
                if c < chunks.len() / 2 {
                    provisional.push(s.as_ref(), d.as_ref()).expect("edges");
                }
            }
            after.close_nodes();
            after.adopt(provisional).expect("one id type");
            for (src, dst) in &chunks[chunks.len() / 2..] {
                let (s, d) = (array(&mut rng, &pool, src), array(&mut rng, &pool, dst));
                after.push(s.as_ref(), d.as_ref()).expect("edges");
            }
            let what = format!(
                "case {}, one null in {nulls}, partitioned {partitioned}",
                case.seed
            );
            assert_same(interner, &reference, &pool, &format!("{what}, closed"));
            assert_same(after, &reference, &pool, &format!("{what}, adopted"));
        }
    }
}

/// The same chunks through the one-table interner (the reference of
/// URSA-102) and the partitioned one give the same map and dense ends.
fn assert_alike(chunks: &[(Vec<String>, Vec<String>)], what: &str) {
    let run = |partitioned: bool| {
        let mut interner = EdgeInterner::with_capacity(0).partitioned(partitioned);
        for (src, dst) in chunks {
            let s: StringArray = src.iter().map(|s| Some(s.as_str())).collect();
            let d: StringViewArray = dst.iter().map(|s| Some(s.as_str())).collect();
            interner.push(&s, &d).expect("no nulls");
        }
        interner.finish()
    };
    let (one, one_src, one_dst) = run(false);
    let (parts, parts_src, parts_dst) = run(true);
    assert!(one_src == parts_src, "{what}: the dense sources differ");
    assert!(
        one_dst == parts_dst,
        "{what}: the dense destinations differ"
    );
    let (one, parts) = (one.user_id_array(), parts.user_id_array());
    assert_eq!(one.to_data(), parts.to_data(), "{what}: the id column");
}

#[test]
fn partitioned_interning_numbers_ids_as_one_table_does() {
    let mut rng = Rng(102);
    let name = |i: usize| match i % 5 {
        0 => format!("did:plc:{i:024x}"),
        1 if i < 5 => String::new(),
        _ => format!("{i}"),
    };
    // Every end a new id, the first chunks long enough to be partitioned.
    let distinct: Vec<(Vec<String>, Vec<String>)> = (0..3)
        .map(|c| {
            let rows = 40_000;
            let base = c * 2 * rows;
            (
                (0..rows).map(|r| name(base + 2 * r)).collect(),
                (0..rows).map(|r| name(base + 2 * r + 1)).collect(),
            )
        })
        .collect();
    assert_alike(&distinct, "all distinct");
    // Ids that turn up first as a destination, and then as a source.
    let targets_first: Vec<(Vec<String>, Vec<String>)> = (0..4)
        .map(|c| {
            let rows = 33_000 + c * 1000;
            (
                (0..rows).map(|r| name(r / 2)).collect(),
                (0..rows).map(|r| name(rows - r + c)).collect(),
            )
        })
        .collect();
    assert_alike(&targets_first, "destinations first");
    // Few ids, many times over; then a tiny chunk; then many new ones.
    let mut mixed: Vec<(Vec<String>, Vec<String>)> = Vec::new();
    for (rows, ids) in [(50_000, 3), (1, 7), (0, 1), (35_000, 200_000), (70_000, 20)] {
        let draw = |rng: &mut Rng| name(rng.below(ids));
        mixed.push((
            (0..rows).map(|_| draw(&mut rng)).collect(),
            (0..rows).map(|_| draw(&mut rng)).collect(),
        ));
    }
    assert_alike(&mixed, "mixed");
    // Skewed: most ends one of a few popular ids, the rest of many.
    let skewed: Vec<(Vec<String>, Vec<String>)> = (0..5)
        .map(|_| {
            let rows = 50_000;
            let mut draw = || match rng.below(4) {
                0 => name(rng.below(400_000)),
                _ => name(rng.below(30)),
            };
            (
                (0..rows).map(|_| draw()).collect(),
                (0..rows).map(|_| draw()).collect(),
            )
        })
        .collect();
    assert_alike(&skewed, "skewed");
}

/// Ids past the 2 GiB that `i32` offsets reach are kept under `i64` ones,
/// partitioned or not (URSA-45; `wide_ids.rs` tests that at a lower limit): 2,100 distinct ids of 1 MiB each, views into one buffer, in a chunk
/// long enough to be partitioned. Ignored by default: it peaks at about
/// 3 GB; run it with `cargo test -p ursa-core --test intern_reference -- --ignored`.
#[test]
#[ignore = "peaks at about 3 GB of memory"]
fn ids_past_two_gib_are_kept_either_way() {
    const MIB: usize = 1 << 20;
    // Random letters, so that no two of the ids are the same.
    let mut rng = Rng(2);
    let buffer: String = (0..MIB + 4096)
        .map(|_| (b'a' + rng.below(26) as u8) as char)
        .collect();
    let rows = 40_000;
    let mut builder = arrow::array::StringViewBuilder::new();
    let block = builder.append_block(arrow::buffer::Buffer::from(buffer.as_bytes()));
    for r in 0..rows {
        let at = r.min(2100) as u32;
        builder
            .try_append_view(block, at, MIB as u32)
            .expect("a view into the buffer");
    }
    let ids = builder.finish();
    let small: StringArray = (0..rows).map(|_| Some("x")).collect();
    for partitioned in [false, true] {
        let mut interner = EdgeInterner::with_capacity(0).partitioned(partitioned);
        interner.push(&ids, &small).expect("any bytes of ids");
        let (map, src, _) = interner.finish();
        let column = map.user_id_array();
        let column = column
            .as_any()
            .downcast_ref::<arrow::array::LargeStringArray>()
            .expect("ids past 2 GiB have 64-bit offsets");
        assert_eq!(map.len(), 2102, "partitioned {partitioned}");
        assert!(column.values().len() > i32::MAX as usize);
        for r in [0, 1, 2047, 2048, 2100, rows - 1] {
            assert_eq!(column.value(src[r] as usize), ids.value(r));
        }
        let found = map.dense_from_array(&ids.slice(2000, 101)).unwrap();
        assert!(found.iter().zip(&src[2000..]).all(|(f, s)| *f == Some(*s)));
    }
}
