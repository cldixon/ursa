//! How long interning string node ids takes (URSA-71): a synthetic edge list
//! over 32-byte ids (`did:plc:` and 24 characters, as an AT Protocol DID is),
//! pushed to an [`EdgeInterner`] in chunks of 131,072 rows as a scan would.
//!
//! Two orders of the same edges are timed: `grouped`, the rows of a source
//! together (its out-degree skewed: most sources have a few edges, a few have
//! many), and `shuffled`, the same rows in random order, where no two
//! consecutive rows share an id. Then the id column is read back for every
//! edge end (`gather`), as a result that names nodes does.
//!
//! Prints the best and the median wall time of `--reps` runs of each, the
//! least CPU time of one (every thread's, from `/proc/self/task`; it moves
//! less than the wall time when the machine is shared), and a hash of the
//! dense endpoints and of the id column, which must not change with the
//! code:
//!
//! ```text
//! cargo run --release -p ursa-core --example intern_strings -- \
//!     --edges 20000000 --nodes 2000000 --reps 3 --layout utf8
//! ```
//!
//! `--layout` is `utf8`, `large` or `view` (the Arrow string type of the
//! chunks); `--order grouped` or `--order shuffled` times that order alone,
//! and `--gather no` leaves the reading back out.
//!
//! URSA-102 added: `--skew k` draws targets as `nodes * u^k` (popular ones
//! far more often; 1, the default, is uniform); `--stream yes` makes each
//! chunk's strings just before it is pushed, so that an edge list larger
//! than memory as strings can be timed (only the pushes and the finish
//! are); and `--engine partitioned` interns with
//! [`EdgeInterner::partitioned`] rather than the one table (`current`).
//! Both give the same hash. A Bluesky-like run (out-degree about 60):
//!
//! ```text
//! RAYON_NUM_THREADS=4 cargo run --release -p ursa-core --example intern_strings -- \
//!     --edges 120000000 --nodes 2000000 --skew 3 --stream yes --order grouped \
//!     --reps 1 --engine partitioned
//! ```

use std::sync::Arc;
use std::time::Instant;

use arrow::array::{Array, ArrayRef, LargeStringArray, StringArray, StringViewArray};
use ursa_core::{EdgeInterner, IdMap};

const CHUNK: usize = 1 << 17;

/// splitmix64.
fn next(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// The 32-byte id of node `i`.
fn id_of(i: u32, out: &mut String) {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    out.clear();
    out.push_str("did:plc:");
    let mut st = u64::from(i) ^ 0x5EED_0000_0000;
    let mut bits = 0u64;
    for k in 0..24 {
        if k % 12 == 0 {
            bits = next(&mut st);
        }
        out.push(ALPHABET[(bits & 31) as usize] as char);
        bits >>= 5;
    }
}

/// `edges` edges over `nodes` nodes, grouped by source: the sources in a
/// random order, each with a Pareto out-degree, its targets uniform.
fn grouped(edges: usize, nodes: u32, skew: f64) -> (Vec<u32>, Vec<u32>) {
    let mut st = 42u64;
    let mean = edges as f64 / f64::from(nodes);
    let (mut src, mut dst) = (Vec::with_capacity(edges), Vec::with_capacity(edges));
    while src.len() < edges {
        let s = (next(&mut st) % u64::from(nodes)) as u32;
        let u = ((next(&mut st) >> 11) as f64 + 1.0) / (1u64 << 53) as f64;
        // Pareto with shape 1.5, whose mean is three times its scale.
        let degree = ((mean / 3.0) * u.powf(-1.0 / 1.5)).ceil() as usize;
        for _ in 0..degree.min(edges - src.len()) {
            src.push(s);
            dst.push(target(&mut st, nodes, skew));
        }
    }
    (src, dst)
}

/// A target: uniform for `skew` 1, otherwise `nodes * u^skew` (small ranks
/// far more often), scattered over the node slots so that the popular
/// targets are not the low ones.
fn target(st: &mut u64, nodes: u32, skew: f64) -> u32 {
    if skew == 1.0 {
        return (next(st) % u64::from(nodes)) as u32;
    }
    let u = (next(st) >> 11) as f64 / (1u64 << 53) as f64;
    let rank = ((f64::from(nodes) * u.powf(skew)) as u64).min(u64::from(nodes) - 1);
    // An odd multiplier modulo a power of two, and an xor with the value
    // shifted down, are each a bijection of `0..2^bits`; walking the cycle
    // until it is back in range keeps it one of `0..nodes`.
    let bits = 64 - u64::from(nodes.max(2) - 1).leading_zeros();
    let mask = (1u64 << bits) - 1;
    let mut r = rank;
    loop {
        r = r.wrapping_mul(0x9E37_79B9_7F4A_7C15) & mask;
        r ^= r >> (bits / 2 + 1);
        if r < u64::from(nodes) {
            return r as u32;
        }
    }
}

/// The rows in a random order (Fisher-Yates).
fn shuffled(src: &[u32], dst: &[u32]) -> (Vec<u32>, Vec<u32>) {
    let (mut src, mut dst) = (src.to_vec(), dst.to_vec());
    let mut st = 7u64;
    for i in (1..src.len()).rev() {
        let j = (next(&mut st) % (i as u64 + 1)) as usize;
        src.swap(i, j);
        dst.swap(i, j);
    }
    (src, dst)
}

/// The ids of `rows` as one chunk of the Arrow string type `layout`.
fn chunk(rows: &[u32], layout: &str) -> ArrayRef {
    let mut id = String::new();
    let ids = rows.iter().map(|&i| {
        id_of(i, &mut id);
        Some(id.clone())
    });
    match layout {
        "utf8" => Arc::new(ids.collect::<StringArray>()) as ArrayRef,
        "large" => Arc::new(ids.collect::<LargeStringArray>()),
        "view" => Arc::new(ids.collect::<StringViewArray>()),
        other => panic!("--layout is utf8, large or view; got {other}"),
    }
}

/// The ids of `nodes` as chunks of the Arrow string type `layout`.
fn chunks(nodes: &[u32], layout: &str) -> Vec<ArrayRef> {
    nodes
        .chunks(CHUNK)
        .map(|rows| chunk(rows, layout))
        .collect()
}

/// The id map and the dense ends.
type Interned = (IdMap, Vec<u32>, Vec<u32>);

/// `--stream yes`: each chunk's strings are made just before it is pushed,
/// so that an edge list larger than memory as strings can be timed; only
/// the pushes and the finish are. Returns the result and the wall and CPU
/// seconds spent in them.
fn intern_streamed(
    src: &[u32],
    dst: &[u32],
    layout: &str,
    partitioned: bool,
) -> (Interned, (f64, f64)) {
    let mut interner = EdgeInterner::with_capacity(src.len()).partitioned(partitioned);
    let (mut wall, mut cpu) = (0.0, 0.0);
    for (s, d) in src.chunks(CHUNK).zip(dst.chunks(CHUNK)) {
        let (s, d) = rayon::join(|| chunk(s, layout), || chunk(d, layout));
        let (w, c) = (Instant::now(), cpu_seconds());
        interner.push(s.as_ref(), d.as_ref()).expect("string ids");
        wall += w.elapsed().as_secs_f64();
        cpu += cpu_seconds() - c;
    }
    let (w, c) = (Instant::now(), cpu_seconds());
    let out = interner.finish();
    wall += w.elapsed().as_secs_f64();
    cpu += cpu_seconds() - c;
    (out, (wall, cpu))
}

/// FNV-1a over `bytes`, continued from `h`.
fn fnv(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3);
    }
    h
}

fn hash_u32s(h: u64, values: &[u32]) -> u64 {
    values.iter().fold(h, |h, v| fnv(h, &v.to_le_bytes()))
}

fn hash_strings(h: u64, array: &ArrayRef) -> u64 {
    let array = array
        .as_any()
        .downcast_ref::<StringArray>()
        .expect("a string id column");
    let h = fnv(h, array.value_data());
    array
        .value_offsets()
        .iter()
        .fold(h, |h, o| fnv(h, &o.to_le_bytes()))
}

/// What is timed. Kept a function of its own so that a profiler can count
/// it alone (`valgrind --tool=callgrind --toggle-collect='intern_strings::intern'`
/// counts its instructions, which no other load on the machine changes).
#[inline(never)]
fn intern(
    src: &[ArrayRef],
    dst: &[ArrayRef],
    edges: usize,
    partitioned: bool,
) -> (IdMap, Vec<u32>, Vec<u32>) {
    let mut interner = EdgeInterner::with_capacity(edges).partitioned(partitioned);
    for (s, d) in src.iter().zip(dst) {
        interner.push(s.as_ref(), d.as_ref()).expect("string ids");
    }
    interner.finish()
}

/// The CPU time of every thread of this process so far, in seconds; 0 where
/// `/proc` does not say.
fn cpu_seconds() -> f64 {
    let Ok(tasks) = std::fs::read_dir("/proc/self/task") else {
        return 0.0;
    };
    tasks
        .flatten()
        .filter_map(|task| std::fs::read_to_string(task.path().join("schedstat")).ok())
        .filter_map(|stat| stat.split_whitespace().next()?.parse::<f64>().ok())
        .sum::<f64>()
        / 1e9
}

/// The wall and CPU time of `run`.
fn timed<T>(times: &mut Vec<(f64, f64)>, run: impl FnOnce() -> T) -> T {
    let (wall, cpu) = (Instant::now(), cpu_seconds());
    let out = run();
    times.push((wall.elapsed().as_secs_f64(), cpu_seconds() - cpu));
    out
}

/// Best and median wall time and least CPU time of `times`, in seconds.
fn summary(times: &[(f64, f64)]) -> String {
    let mut wall: Vec<f64> = times.iter().map(|t| t.0).collect();
    wall.sort_by(f64::total_cmp);
    let cpu = times.iter().map(|t| t.1).fold(f64::INFINITY, f64::min);
    format!(
        "best {:.3} s, median {:.3} s, CPU {:.2} s",
        wall[0],
        wall[wall.len() / 2],
        cpu
    )
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let arg = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let edges: usize = arg("--edges").map_or(20_000_000, |v| v.parse().expect("--edges"));
    let nodes: u32 = arg("--nodes").map_or(2_000_000, |v| v.parse().expect("--nodes"));
    let reps: usize = arg("--reps").map_or(3, |v| v.parse().expect("--reps"));
    let layout = arg("--layout").unwrap_or_else(|| "utf8".to_string());
    let only = arg("--order");
    let gather = arg("--gather").is_none_or(|v| v != "no");
    let skew: f64 = arg("--skew").map_or(1.0, |v| v.parse().expect("--skew"));
    let stream = arg("--stream").is_some_and(|v| v == "yes");
    let engine = arg("--engine").unwrap_or_else(|| "current".to_string());

    let (src, dst) = grouped(edges, nodes, skew);
    let runs = 1 + src.windows(2).filter(|w| w[0] != w[1]).count();
    println!(
        "{edges} edges, {nodes} node slots, {layout} chunks of {CHUNK} rows, {} threads, \
         {engine} interner, target skew {skew}; {runs} runs of a source (mean {:.1} rows)",
        rayon::current_num_threads(),
        edges as f64 / runs as f64
    );
    for order in ["grouped", "shuffled"] {
        if only.as_deref().is_some_and(|only| only != order) {
            continue;
        }
        let (src, dst) = match order {
            "grouped" => (src.clone(), dst.clone()),
            _ => shuffled(&src, &dst),
        };
        if stream {
            let mut times = Vec::new();
            let mut built = None;
            for _ in 0..reps {
                let (out, time) = intern_streamed(&src, &dst, &layout, engine == "partitioned");
                times.push(time);
                built = Some(out);
            }
            let (map, sd, dd) = built.expect("at least one rep");
            let hash = hash_strings(hash_u32s(hash_u32s(0, &sd), &dd), &map.user_id_array());
            println!(
                "{order:8} intern: {}; {:.1} M lookups/s; {} ids, hash {hash:016x}",
                summary(&times),
                2.0 * edges as f64 / times.iter().map(|t| t.0).fold(f64::INFINITY, f64::min) / 1e6,
                map.len()
            );
            continue;
        }
        let (src, dst) = (chunks(&src, &layout), chunks(&dst, &layout));
        let mut times = Vec::new();
        let mut built = None;
        for _ in 0..reps {
            built = Some(timed(&mut times, || {
                intern(&src, &dst, edges, engine == "partitioned")
            }));
        }
        let (map, sd, dd) = built.expect("at least one rep");
        let hash = hash_strings(hash_u32s(hash_u32s(0, &sd), &dd), &map.user_id_array());
        println!(
            "{order:8} intern: {}; {} ids, hash {hash:016x}",
            summary(&times),
            map.len()
        );
        drop((src, dst));
        if !gather {
            continue;
        }

        let mut times = Vec::new();
        let mut hash = 0;
        for _ in 0..reps {
            let (s, d) = timed(&mut times, || (map.gather_user(&sd), map.gather_user(&dd)));
            hash = hash_strings(hash_strings(0, &s), &d);
        }
        println!("{order:8} gather: {}; hash {hash:016x}", summary(&times));
    }
}
