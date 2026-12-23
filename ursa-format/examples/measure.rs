//! The measurement harness of the graph index format (URSA-136): how many
//! round trips, requests and bytes each kind of read takes, cold, on a
//! graph large enough to matter.
//!
//! ```bash
//! cargo run --release -p ursa-format --example measure -- \
//!     --nodes 2000000 --degree 32 --mu 0.4 --out results.json
//! ```
//!
//! The graph is the one `spikes/range-format/sim.py` generates (a directed
//! degree-corrected stochastic block model with heavy-tailed degrees and
//! shuffled ids), so the numbers here can be laid beside that simulation's
//! predictions. Unlike the simulation, this writes the real bytes and reads
//! them back through the real reader; only the network is simulated (the
//! file is in memory, and the session counts what would go over the wire).
//!
//! It reports, for several node orders and page sizes: file size and bytes
//! per edge, the open, and for 400 cold queries each of a key lookup, a
//! 1-hop out and in with the neighbours' keys and a score, and a 2-hop: the
//! rounds, the requests and the bytes. Then: the same reads over the
//! engine's current layout read in place (modelled), over a base with delta
//! segments, what zstd and other codecs would save, and local decode speed.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use serde_json::{json, Value};
use ursa_format::graph::{permute_keys, Csr, Order};
use ursa_format::header::{TAG_PAGE, TAG_PDIR};
use ursa_format::io::{Ctx, FileId, MemSource, Session, Stats, Step};
use ursa_format::keys::{mix64, Key, Keys};
use ursa_format::segment::{AdjKind, OpenOptions, Segment};
use ursa_format::varint::{decode_segment, encode_segment, segment_len, varint_len};
use ursa_format::view::{Direction, OneHopQuery, View};
use ursa_format::writer::{
    write_base, write_delta, BaseInput, Column, ColumnValues, DeltaEdges, DeltaInput, EdgeTable,
    NodeGroup, WriteOptions,
};
use ursa_format::Result;

macro_rules! ready {
    ($e:expr) => {
        match $e {
            Some(v) => v,
            None => return Ok(Step::Pending),
        }
    };
}

const KIB: f64 = 1024.0;
/// The link the simulated times assume: 50 ms a round trip, 100 Mbit/s.
const RTT_MS: f64 = 50.0;
const MBPS: f64 = 100.0;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        mix64(self.0)
    }
    /// Uniform in `[0, 1)`.
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn below(&mut self, n: u64) -> u64 {
        ((u128::from(self.next()) * u128::from(n)) >> 64) as u64
    }
    fn normal(&mut self) -> f64 {
        let (u, v) = (self.unit().max(1e-300), self.unit());
        (-2.0 * u.ln()).sqrt() * (2.0 * std::f64::consts::PI * v).cos()
    }
    /// NumPy's `pareto(a)`: Lomax.
    fn pareto(&mut self, a: f64) -> f64 {
        (1.0 - self.unit()).powf(-1.0 / a) - 1.0
    }
}

/// `sim.py`'s graph: returns the node count and the edges, ids shuffled.
fn gen_graph(n: u32, mean_deg: f64, mu: f64, rng: &mut Rng) -> (Vec<u32>, Vec<u32>) {
    let n_us = n as usize;
    let n_comm = (n_us / 500).max(8);
    let raw: Vec<f64> = (0..n_comm).map(|_| rng.pareto(1.5) + 1.0).collect();
    let total: f64 = raw.iter().sum();
    let mut sizes: Vec<u64> = raw
        .iter()
        .map(|s| ((s / total * n as f64).round() as u64).max(2))
        .collect();
    // Make the sizes add up to n by trimming or growing the largest.
    let sum: u64 = sizes.iter().sum();
    let big = (0..n_comm).max_by_key(|&i| sizes[i]).unwrap();
    sizes[big] = (sizes[big] as i64 + n as i64 - sum as i64).max(2) as u64;
    let mut starts = vec![0usize; n_comm + 1];
    for c in 0..n_comm {
        starts[c + 1] = starts[c] + sizes[c] as usize;
    }
    let n_us = starts[n_comm].min(n_us);
    let mut comm = vec![0u32; n_us];
    for c in 0..n_comm {
        comm[starts[c].min(n_us)..starts[c + 1].min(n_us)].fill(c as u32);
        starts[c + 1] = starts[c + 1].min(n_us);
    }
    let sigma: f64 = 1.3;
    let mu_ln = mean_deg.ln() - sigma * sigma / 2.0;
    let mut cum0 = Vec::with_capacity(n_us + 1);
    cum0.push(0.0f64);
    for v in 0..n_us {
        let pop = rng.pareto(1.1) + 1.0;
        cum0.push(cum0[v] + pop);
    }
    let total = cum0[n_us];
    // The first index whose cumulative popularity passes x.
    let pick = |x: f64| -> u32 {
        let i = cum0[1..].partition_point(|&c| c <= x);
        i.min(n_us - 1) as u32
    };
    let mut keys: Vec<u64> = Vec::with_capacity((n as f64 * mean_deg) as usize);
    for (v, &c) in comm.iter().enumerate() {
        let deg = (mu_ln + sigma * rng.normal())
            .exp()
            .round()
            .min((n / 4) as f64) as u64;
        let c = c as usize;
        let (lo, hi) = (cum0[starts[c]], cum0[starts[c + 1]]);
        for _ in 0..deg {
            let u = if rng.unit() >= mu {
                pick(lo + rng.unit() * (hi - lo))
            } else {
                pick(rng.unit() * total)
            };
            if u as usize != v {
                keys.push(v as u64 * n_us as u64 + u64::from(u));
            }
        }
    }
    keys.sort_unstable();
    keys.dedup();
    // Shuffle the ids, so that the given order carries no locality.
    let mut perm: Vec<u32> = (0..n_us as u32).collect();
    for i in (1..n_us).rev() {
        perm.swap(i, rng.below(i as u64 + 1) as usize);
    }
    let src = keys
        .iter()
        .map(|k| perm[(k / n_us as u64) as usize])
        .collect();
    let dst = keys
        .iter()
        .map(|k| perm[(k % n_us as u64) as usize])
        .collect();
    (src, dst)
}

/// A real graph from a file of `source,destination` lines (a header line
/// is skipped if its first field is `src` or `source`). Nodes are numbered
/// in order of first appearance and keep their names as string keys.
fn read_edges(path: &str) -> (Vec<u32>, Vec<u32>) {
    let text = std::fs::read_to_string(path).expect("the edge file is readable");
    let mut ids: HashMap<String, u32> = HashMap::new();
    let mut names: Vec<String> = Vec::new();
    let (mut src, mut dst) = (Vec::new(), Vec::new());
    for (i, line) in text.lines().enumerate() {
        let mut parts = line.split([',', '\t', ' ']).filter(|p| !p.is_empty());
        let (Some(a), Some(b)) = (parts.next(), parts.next()) else {
            continue;
        };
        if i == 0 && matches!(a.to_ascii_lowercase().as_str(), "src" | "source" | "from") {
            continue;
        }
        let mut id = |name: &str| -> u32 {
            *ids.entry(name.to_string()).or_insert_with(|| {
                names.push(name.to_string());
                names.len() as u32 - 1
            })
        };
        let (a, b) = (id(a), id(b));
        src.push(a);
        dst.push(b);
    }
    NAMES.set(names).expect("one graph a run");
    (src, dst)
}

fn pct(v: &mut [f64], q: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(f64::total_cmp);
    v[((v.len() - 1) as f64 * q / 100.0).round() as usize]
}

/// The real keys of a graph read with `--edges`, by original id.
static NAMES: OnceLock<Vec<String>> = OnceLock::new();

/// The real integer keys of a graph read with `--edges-bin`, by original id.
static INT_KEYS: OnceLock<Vec<i64>> = OnceLock::new();

/// A real graph from a file of little-endian `(i64 source, i64
/// destination)` pairs, as `remote.rs`'s notes fetch the Bluesky follows.
/// Nodes are numbered in order of first appearance and keep their ids as
/// integer keys.
fn read_edges_bin(path: &str) -> (Vec<u32>, Vec<u32>) {
    let bytes = std::fs::read(path).expect("the edge file is readable");
    let m = bytes.len() / 16;
    let mut ids: HashMap<i64, u32> = HashMap::with_capacity(m / 8);
    let mut keys: Vec<i64> = Vec::new();
    let (mut src, mut dst) = (Vec::with_capacity(m), Vec::with_capacity(m));
    for pair in bytes.chunks_exact(16) {
        let a = i64::from_le_bytes(pair[..8].try_into().unwrap());
        let b = i64::from_le_bytes(pair[8..].try_into().unwrap());
        let mut id = |k: i64| -> u32 {
            *ids.entry(k).or_insert_with(|| {
                keys.push(k);
                keys.len() as u32 - 1
            })
        };
        let (a, b) = (id(a), id(b));
        src.push(a);
        dst.push(b);
    }
    INT_KEYS.set(keys).expect("one graph a run");
    (src, dst)
}

/// The key of original node `i`: an integer, or a string: the node's real
/// name for a graph read from a file, else one shaped like a Bluesky DID
/// (32 bytes).
fn key_of(i: u32, strings: bool) -> Key {
    if strings {
        if let Some(names) = NAMES.get() {
            return Key::Bytes(names[i as usize].clone().into_bytes());
        }
        let h = mix64(u64::from(i) ^ 0xabcd);
        let mut s = String::from("did:plc:");
        for j in 0..24 {
            let x = (mix64(h.wrapping_add(j)) % 32) as u8;
            s.push(if x < 26 {
                (b'a' + x) as char
            } else {
                (b'2' + x - 26) as char
            });
        }
        Key::Bytes(s.into_bytes())
    } else if let Some(keys) = INT_KEYS.get() {
        Key::Int(keys[i as usize])
    } else {
        Key::Int(i64::from(i) * 7 + 1_000_000)
    }
}

/// The rounds, requests and bytes of `queries` cold reads, as percentiles.
fn measure(session: &Session, seeds: &[u32], mut read: impl FnMut(u32) -> Result<()>) -> Value {
    let (mut rounds, mut requests, mut kib, mut ms) = (vec![], vec![], vec![], vec![]);
    for &s in seeds {
        session.drop_cache();
        let before = session.stats();
        read(s).expect("a read failed");
        let d: Stats = session.stats().since(&before);
        rounds.push(d.rounds as f64);
        requests.push(d.requests as f64);
        kib.push(d.bytes as f64 / KIB);
        ms.push(d.rounds as f64 * RTT_MS + d.bytes as f64 * 8.0 / (MBPS * 1e6) * 1e3);
    }
    json!({
        "rounds_p50": pct(&mut rounds, 50.0), "rounds_max": pct(&mut rounds, 100.0),
        "requests_p50": pct(&mut requests, 50.0), "requests_p90": pct(&mut requests, 90.0),
        "kib_p50": pct(&mut kib, 50.0), "kib_p90": pct(&mut kib, 90.0),
        "ms_p50": pct(&mut ms, 50.0), "ms_p90": pct(&mut ms, 90.0),
    })
}

struct Built {
    bytes: Arc<Vec<u8>>,
    out: Csr,
    /// `new_of_old`: the node of each original id.
    perm: Vec<u32>,
}

#[allow(clippy::too_many_arguments)]
fn build(
    given: &Csr,
    given_in: &Csr,
    order: Order,
    page_size: u32,
    prelude_budget: u32,
    strings: bool,
    key_page: u32,
) -> Built {
    let with_in = true;
    let n = given.n();
    let perm = order.permutation(given, given_in);
    let out = given.permuted(&perm);
    let inc = out.transpose();
    let mut keys = Keys::empty(if strings {
        ursa_format::keys::KeyType::Bytes
    } else {
        ursa_format::keys::KeyType::Int64
    });
    for i in 0..n {
        keys.push(key_of(i, strings).as_ref()).unwrap();
    }
    let keys = permute_keys(&keys, &perm);
    let max_in = (0..n).map(|v| inc.degree(v)).max().unwrap_or(1).max(1) as f32;
    let score: Vec<f32> = (0..n).map(|v| inc.degree(v) as f32 / max_in).collect();
    let degree: Vec<u32> = (0..n).map(|v| out.degree(v) as u32).collect();
    let opts = WriteOptions {
        page_size,
        key_page_size: key_page,
        prelude_budget,
        order: order.name().into(),
        hot_nodes: order.hot(n),
        ..WriteOptions::default()
    };
    let bytes = write_base(
        &BaseInput {
            groups: vec![NodeGroup {
                table: "account".into(),
                keys,
            }],
            dead: vec![],
            edge_tables: vec![EdgeTable {
                name: "follows".into(),
                source: "account".into(),
                destination: "account".into(),
                out: &out,
                in_: with_in.then_some(&inc as &dyn ursa_format::graph::Neighbors),
                columns: vec![],
            }],
            columns: vec![
                Column {
                    name: "score".into(),
                    values: ColumnValues::F32(score),
                    topk: 1000,
                },
                Column {
                    name: "degree".into(),
                    values: ColumnValues::U32(degree),
                    topk: 0,
                },
            ],
        },
        &opts,
    )
    .unwrap();
    Built {
        bytes: Arc::new(bytes),
        out,
        perm,
    }
}

/// Open a built file as a remote reader would, and measure the reads.
#[allow(clippy::too_many_arguments)]
fn run_config(
    b: &Built,
    label: &str,
    page_kib: u32,
    full: bool,
    strings: bool,
    seeds: &[u32],
    seeds_in: &[u32],
    with_in: bool,
) -> Value {
    let mut session = Session::new();
    let file = session.add_file(MemSource(Arc::clone(&b.bytes)));
    let opts = OpenOptions {
        full,
        ..OpenOptions::default()
    };
    let seg = session.run(|ctx| Segment::open(ctx, file, &opts)).unwrap();
    let opened = session.stats();
    session.run(|ctx| seg.prefetch_hot(ctx)).unwrap();
    session.pin_cached();
    let hot = session.stats().since(&opened);
    let h = seg.header().clone();
    let t = seg.edge_table("follows").unwrap();
    let pages = |tag| -> (u64, u64) {
        seg.sections()
            .iter()
            .filter(|s| s.tag == tag)
            .fold((0, 0), |a, s| (a.0 + s.len, a.1 + s.count))
    };
    let out_meta = seg.meta().edge_tables[0].out.unwrap();
    let out_pages = seg.sections()[out_meta.paged.pages as usize];
    let view = View::single(seg.clone()).unwrap();
    let score = seg.column("score").unwrap();
    let degree = seg.column("degree").unwrap();
    let key = |orig: u32| key_of(orig, strings);

    // A lookup reads two columns of the node. With a string key the index
    // gives candidates; their columns are read in the same round as the
    // check of their key, so it stays two rounds.
    let lookup = measure(&session, seeds, |s| {
        let k = key(s);
        session.run(|ctx| {
            let cands = ready!(match view.candidates(ctx, "account", k.as_ref())? {
                Step::Ready(c) => Some(c),
                Step::Pending => None,
            });
            let mut pending = false;
            let mut found = false;
            for c in cands {
                let is = if strings {
                    view.key_is(ctx, c, k.as_ref())?
                } else {
                    Step::Ready(true)
                };
                let a = seg.value(ctx, score, c)?;
                let d = seg.value(ctx, degree, c)?;
                pending |= is == Step::Pending || a == Step::Pending || d == Step::Pending;
                found |= is == Step::Ready(true);
            }
            assert!(pending || found, "the key is there");
            Ok(if pending {
                Step::Pending
            } else {
                Step::Ready(())
            })
        })
    });
    let hop = |dir: Direction, with_keys: bool, seeds: &[u32]| {
        measure(&session, seeds, |s| {
            let k = key(s);
            let q = OneHopQuery {
                vertex_table: "account",
                key: k.as_ref(),
                edge_table: t,
                dir,
                with_keys,
                column: with_keys.then_some(score),
                edge_column: None,
            };
            session.run(|ctx| view.one_hop(ctx, &q)).map(|_| ())
        })
    };
    let hop1_out = hop(Direction::Out, true, seeds);
    let hop1_ids = hop(Direction::Out, false, seeds);
    let hop1_in = if with_in {
        hop(Direction::In, true, seeds_in)
    } else {
        Value::Null
    };
    let hop2 = measure(&session, &seeds[..seeds.len() / 4], |s| {
        let k = key(s);
        session.run(|ctx| {
            let v = ready!(match view.lookup(ctx, "account", k.as_ref())? {
                Step::Ready(v) => Some(v),
                Step::Pending => None,
            })
            .expect("the key is there");
            Ok(
                match view.k_hop(ctx, t, Direction::Out, &[v], 2, usize::MAX)? {
                    Step::Ready(_) => Step::Ready(()),
                    Step::Pending => Step::Pending,
                },
            )
        })
    });
    let before = session.stats();
    let top = seg.topk(score).unwrap();
    let _ = top[..top.len().min(100)].len();
    let topk_requests = session.stats().since(&before).requests;

    let (page_bytes, n_pages) = pages(TAG_PAGE);
    let (dir_bytes, _) = pages(TAG_PDIR);
    json!({
        "label": label, "page_kib": page_kib, "open_full": full,
        "file_mib": h.file_len as f64 / KIB / KIB,
        "prelude_kib": f64::from(h.prelude_len) / KIB,
        "open_len_kib": f64::from(h.open_len) / KIB,
        "open": {"rounds": opened.rounds, "requests": opened.requests, "kib": opened.bytes as f64 / KIB},
        "hot_prefetch_kib": hot.bytes as f64 / KIB,
        "out_bytes_per_edge": out_pages.len as f64 / b.out.n_edges() as f64,
        "out_pages": out_pages.count,
        "all_pages": n_pages, "all_page_mib": page_bytes as f64 / KIB / KIB,
        "page_dir_kib": dir_bytes as f64 / KIB,
        "lookup": lookup, "hop1_out": hop1_out, "hop1_out_ids": hop1_ids, "hop1_in": hop1_in,
        "hop2": hop2, "topk_requests": topk_requests,
    })
}

/// The engine's current index layout (version 7's sections: offsets `u64`,
/// targets `u32`, ids `i64`, an open-addressing lookup table of `u32`
/// slots, a score column), read in place through the same session. This
/// models the layout; it is not the engine's file.
struct Flat {
    file: FileId,
    n: u64,
    offsets: u64,
    targets: u64,
    ids: u64,
    table: u64,
    slots: u64,
    score: u64,
}

const BLOCK: u64 = 4 << 10;

impl Flat {
    fn build(b: &Built, session: &mut Session) -> Flat {
        let n = u64::from(b.out.n());
        let slots = n + n / 2 + 1;
        let mut orig_of = vec![0u32; n as usize];
        for (orig, &v) in b.perm.iter().enumerate() {
            orig_of[v as usize] = orig as u32;
        }
        let key = |v: u32| i64::from(orig_of[v as usize]) * 7 + 1_000_000;
        let mut table = vec![u32::MAX; slots as usize];
        for v in 0..n as u32 {
            let mut s = mix64(key(v) as u64) % slots;
            while table[s as usize] != u32::MAX {
                s = (s + 1) % slots;
            }
            table[s as usize] = v;
        }
        let mut bytes: Vec<u8> = Vec::new();
        let offsets = 0u64;
        bytes.extend(b.out.offsets.iter().flat_map(|x| x.to_le_bytes()));
        let targets = bytes.len() as u64;
        bytes.extend(b.out.targets.iter().flat_map(|x| x.to_le_bytes()));
        let ids = bytes.len() as u64;
        bytes.extend((0..n as u32).flat_map(|v| key(v).to_le_bytes()));
        let table_at = bytes.len() as u64;
        bytes.extend(table.iter().flat_map(|x| x.to_le_bytes()));
        let score = bytes.len() as u64;
        bytes.extend((0..n as u32).flat_map(|v| (v as f32).to_le_bytes()));
        let file = session.add_file(MemSource::new(bytes));
        Flat {
            file,
            n,
            offsets,
            targets,
            ids,
            table: table_at,
            slots,
            score,
        }
    }

    /// `width` bytes at `at`, fetched as the aligned block around them.
    fn slot(&self, ctx: &Ctx<'_>, at: u64, width: u64) -> Result<Option<Vec<u8>>> {
        if let Some(b) = ctx.peek(self.file, at..at + width)? {
            return Ok(Some(b.to_vec()));
        }
        let start = at / BLOCK * BLOCK;
        let end = (at + width).div_ceil(BLOCK) * BLOCK;
        Ok(ctx
            .get(self.file, start..end.min(self.score + 4 * self.n))?
            .map(|b| b[(at - start) as usize..(at - start + width) as usize].to_vec()))
    }

    fn u32s(b: &[u8]) -> Vec<u32> {
        b.chunks_exact(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect()
    }

    fn u64_of(b: &[u8]) -> u64 {
        u64::from_le_bytes(b[..8].try_into().unwrap())
    }

    /// The node of `key`: a window of table slots, then the candidate's id.
    fn lookup(&self, ctx: &Ctx<'_>, key: i64) -> Result<Step<u32>> {
        let mut s = mix64(key as u64) % self.slots;
        loop {
            let take = 16.min(self.slots - s);
            let window = ready!(self.slot(ctx, self.table + 4 * s, 4 * take)?);
            // Every candidate of the window goes out in one round, as a
            // careful remote reader of this layout would do it.
            let mut pending = false;
            for v in Self::u32s(&window) {
                if v == u32::MAX {
                    assert!(pending, "the key is in the table");
                    break;
                }
                match self.slot(ctx, self.ids + 8 * u64::from(v), 8)? {
                    Some(id) if Self::u64_of(&id) as i64 == key => return Ok(Step::Ready(v)),
                    Some(_) => {}
                    None => pending = true,
                }
            }
            if pending {
                return Ok(Step::Pending);
            }
            s = (s + take) % self.slots;
        }
    }

    /// A node's neighbours: its two offsets, then its targets.
    fn neighbors(&self, ctx: &Ctx<'_>, v: u32) -> Result<Step<Vec<u32>>> {
        let o = ready!(self.slot(ctx, self.offsets + 8 * u64::from(v), 16)?);
        let (s, e) = (Self::u64_of(&o), Self::u64_of(&o[8..]));
        if s == e {
            return Ok(Step::Ready(Vec::new()));
        }
        let t = ready!(ctx.get(self.file, self.targets + 4 * s..self.targets + 4 * e)?);
        Ok(Step::Ready(Self::u32s(&t)))
    }

    fn one_hop(&self, ctx: &Ctx<'_>, key: i64, with_keys: bool) -> Result<Step<()>> {
        let v = match self.lookup(ctx, key)? {
            Step::Ready(v) => v,
            Step::Pending => return Ok(Step::Pending),
        };
        let ns = match self.neighbors(ctx, v)? {
            Step::Ready(ns) => ns,
            Step::Pending => return Ok(Step::Pending),
        };
        let mut pending = false;
        if with_keys {
            for u in ns {
                pending |= self.slot(ctx, self.ids + 8 * u64::from(u), 8)?.is_none();
                pending |= self.slot(ctx, self.score + 4 * u64::from(u), 4)?.is_none();
            }
        }
        Ok(if pending {
            Step::Pending
        } else {
            Step::Ready(())
        })
    }

    fn two_hop(&self, ctx: &Ctx<'_>, key: i64) -> Result<Step<()>> {
        let v = match self.lookup(ctx, key)? {
            Step::Ready(v) => v,
            Step::Pending => return Ok(Step::Pending),
        };
        let ns = match self.neighbors(ctx, v)? {
            Step::Ready(ns) => ns,
            Step::Pending => return Ok(Step::Pending),
        };
        let mut pending = false;
        for u in ns {
            pending |= self.neighbors(ctx, u)? == Step::Pending;
        }
        Ok(if pending {
            Step::Pending
        } else {
            Step::Ready(())
        })
    }
}

fn run_flat(b: &Built, seeds: &[u32]) -> Value {
    let mut session = Session::new();
    let flat = Flat::build(b, &mut session);
    let key = |orig: u32| i64::from(orig) * 7 + 1_000_000;
    let lookup = measure(&session, seeds, |s| {
        session.run(|ctx| {
            let v = match flat.lookup(ctx, key(s))? {
                Step::Ready(v) => v,
                Step::Pending => return Ok(Step::Pending),
            };
            Ok(match flat.slot(ctx, flat.score + 4 * u64::from(v), 4)? {
                Some(_) => Step::Ready(()),
                None => Step::Pending,
            })
        })
    });
    let hop1_out = measure(&session, seeds, |s| {
        session.run(|ctx| flat.one_hop(ctx, key(s), true))
    });
    let hop1_ids = measure(&session, seeds, |s| {
        session.run(|ctx| flat.one_hop(ctx, key(s), false))
    });
    let hop2 = measure(&session, &seeds[..seeds.len() / 4], |s| {
        session.run(|ctx| flat.two_hop(ctx, key(s)))
    });
    let n = flat.n as f64;
    let m = b.out.n_edges() as f64;
    json!({
        "label": "engine layout read in place (modelled)",
        "file_mib": (8.0 * (n + 1.0) + 4.0 * m + 8.0 * n + 4.0 * flat.slots as f64 + 4.0 * n) / KIB / KIB,
        "out_bytes_per_edge": 4.0 + 8.0 * n / m,
        "lookup": lookup, "hop1_out": hop1_out, "hop1_out_ids": hop1_ids, "hop2": hop2,
    })
}

/// Eight delta segments over `b`, each adding 0.2% of its edges at random
/// and deleting a quarter as many.
fn make_deltas(b: &Built, rng: &mut Rng) -> Vec<Arc<Vec<u8>>> {
    let n = b.out.n();
    let m = b.out.n_edges();
    let per_delta = (m / 500).max(1); // 0.2% of the edges added a delta
    let mut deltas = Vec::new();
    for _ in 0..8 {
        let add: Vec<(u32, u32)> = (0..per_delta)
            .map(|_| {
                (
                    rng.below(u64::from(n)) as u32,
                    rng.below(u64::from(n)) as u32,
                )
            })
            .collect();
        // A quarter as many deletes, of edges that exist.
        let del: Vec<(u32, u32)> = (0..per_delta / 4)
            .filter_map(|_| {
                let v = rng.below(u64::from(n)) as u32;
                let ns = b.out.of(v);
                (!ns.is_empty()).then(|| (v, ns[rng.below(ns.len() as u64) as usize]))
            })
            .collect();
        let bytes = write_delta(
            &DeltaInput {
                node_start: n,
                groups: vec![],
                dead: vec![],
                edge_tables: vec![DeltaEdges {
                    name: "follows".into(),
                    source: "account".into(),
                    destination: "account".into(),
                    add,
                    del,
                }],
            },
            &WriteOptions::default(),
        )
        .unwrap();
        deltas.push(Arc::new(bytes));
    }
    deltas
}

/// A base with `d` deltas on top: what merge-on-read costs a 1-hop.
fn run_deltas(b: &Built, deltas: &[Arc<Vec<u8>>], seeds: &[u32]) -> Value {
    let n = b.out.n();
    let mut rows = Vec::new();
    for d in [0usize, 1, 2, 4, 8] {
        let mut session = Session::new();
        let open = |session: &mut Session, bytes: &Arc<Vec<u8>>| {
            let f = session.add_file(MemSource(Arc::clone(bytes)));
            let opts = OpenOptions {
                full: true,
                ..OpenOptions::default()
            };
            session.run(|ctx| Segment::open(ctx, f, &opts)).unwrap()
        };
        let base = open(&mut session, &b.bytes);
        let segs: Vec<Segment> = deltas[..d].iter().map(|x| open(&mut session, x)).collect();
        let delta_mib: f64 = deltas[..d].iter().map(|x| x.len() as f64).sum::<f64>() / KIB / KIB;
        let view = View::new(base, segs).unwrap();
        let t = view.edge_table("follows").unwrap();
        let mut orig_of = vec![0u32; n as usize];
        for (orig, &v) in b.perm.iter().enumerate() {
            orig_of[v as usize] = orig as u32;
        }
        let q = measure(&session, seeds, |s| {
            let v = b.perm[s as usize];
            let mut out = Vec::new();
            session.run(|ctx| view.neighbors(ctx, t, Direction::Out, v, &mut out))
        });
        rows.push(json!({"deltas": d, "delta_mib": delta_mib, "neighbors": q}));
    }
    Value::Array(rows)
}

/// What other encodings of the out-adjacency would take, in bytes an edge.
fn codecs(b: &Built) -> Value {
    let g = &b.out;
    let n = g.n();
    let m = g.n_edges() as f64;
    let (mut varint, mut rel, mut ef_bits) = (0u64, 0u64, 0f64);
    for v in 0..n {
        let ns = g.of(v);
        varint += segment_len(ns) as u64;
        if let Some(&first) = ns.first() {
            // The first neighbour as a signed distance from the node itself.
            let d = i64::from(first) - i64::from(v);
            let zig = ((d << 1) ^ (d >> 63)) as u64;
            rel += segment_len(ns) as u64 - varint_len(first) as u64
                + varint_len(zig.min(u64::from(u32::MAX)) as u32) as u64;
            // Elias-Fano of the list in a universe of n: 2 + log2(n / d) bits a neighbour.
            let d = ns.len() as f64;
            ef_bits += d * (2.0 + (f64::from(n) / d).log2().max(0.0).ceil());
        }
    }
    // zstd on the pages as they are: each 32 KiB of the pages section alone.
    let mut session = Session::new();
    let file = session.add_whole(Arc::clone(&b.bytes) as Arc<dyn AsRef<[u8]> + Send + Sync>);
    let seg = session
        .run(|ctx| Segment::open(ctx, file, &OpenOptions::default()))
        .unwrap();
    let s = seg.sections()[seg.meta().edge_tables[0].out.unwrap().paged.pages as usize];
    let pages = &b.bytes[s.offset as usize..(s.offset + s.len) as usize];
    let sample = &pages[..pages.len().min(64 << 20)];
    let zstd_at = |level: i32| -> (f64, f64) {
        let t = Instant::now();
        let total: usize = sample
            .chunks(32 << 10)
            .map(|c| zstd::bulk::compress(c, level).unwrap().len())
            .sum();
        (
            total as f64 / sample.len() as f64,
            t.elapsed().as_secs_f64(),
        )
    };
    let (z3, _) = zstd_at(3);
    let (z19, _) = zstd_at(19);
    // Decode speed of zstd -3 pages, for the cost side.
    let compressed: Vec<Vec<u8>> = sample
        .chunks(32 << 10)
        .take(512)
        .map(|c| zstd::bulk::compress(c, 3).unwrap())
        .collect();
    let t = Instant::now();
    let mut raw = 0usize;
    for c in &compressed {
        raw += zstd::bulk::decompress(c, 64 << 10).unwrap().len();
    }
    let zstd_decode_mibs = raw as f64 / KIB / KIB / t.elapsed().as_secs_f64();
    json!({
        "pages_bytes_per_edge": s.len as f64 / m,
        "varint_gap": varint as f64 / m,
        "varint_gap_first_relative": rel as f64 / m,
        "elias_fano_estimate": ef_bits / 8.0 / m,
        "raw_u32": 4.0,
        "zstd3_ratio_on_pages": z3, "zstd19_ratio_on_pages": z19,
        "zstd3_decode_mib_s": zstd_decode_mibs,
    })
}

/// Local speed: the file held whole (as a memory map is), no network.
fn local_speed(b: &Built, rng: &mut Rng) -> Value {
    let g = &b.out;
    let n = g.n();
    let mut session = Session::new();
    let t0 = Instant::now();
    let file = session.add_whole(Arc::clone(&b.bytes) as Arc<dyn AsRef<[u8]> + Send + Sync>);
    let seg = session
        .run(|ctx| {
            Segment::open(
                ctx,
                file,
                &OpenOptions {
                    full: true,
                    ..OpenOptions::default()
                },
            )
        })
        .unwrap();
    let open_ms = t0.elapsed().as_secs_f64() * 1e3;
    let t = seg.edge_table("follows").unwrap();
    let nodes: Vec<u32> = (0..200_000)
        .map(|_| rng.below(u64::from(n)) as u32)
        .collect();

    let time = |session: &Session| {
        let t0 = Instant::now();
        let mut out = Vec::new();
        let mut edges = 0u64;
        for &v in &nodes {
            out.clear();
            session
                .run(|ctx| seg.neighbors(ctx, t, AdjKind::Out, v, &mut out))
                .unwrap();
            edges += out.len() as u64;
        }
        (t0.elapsed().as_secs_f64(), edges)
    };
    let (first, edges) = time(&session); // checks each page's CRC once
    let (again, _) = time(&session);
    let t0 = Instant::now();
    let mut sum = 0u64;
    for &v in &nodes {
        sum += g.of(v).iter().map(|&u| u64::from(u)).sum::<u64>();
    }
    let csr = t0.elapsed().as_secs_f64();
    std::hint::black_box(sum);

    let scan = |verify: bool| {
        let mut s = Session::new();
        s.policy.verify = verify;
        let f = s.add_file(MemSource(Arc::clone(&b.bytes)));
        let seg = s
            .run(|ctx| Segment::open(ctx, f, &OpenOptions::default()))
            .unwrap();
        let before = s.stats();
        let t0 = Instant::now();
        let mut edges = 0u64;
        seg.scan(&s, t, AdjKind::Out, 8 << 20, |_, ns| {
            edges += ns.len() as u64;
            Ok(())
        })
        .unwrap();
        let d = s.stats().since(&before);
        (
            edges as f64 / t0.elapsed().as_secs_f64() / 1e6,
            d.requests,
            d.bytes as f64 / KIB / KIB,
        )
    };
    let (scan_checked, scan_requests, scan_mib) = scan(true);
    let (scan_unchecked, _, _) = scan(false);

    // The same scan over the file held whole, as a memory map is: pages are
    // views of the file, nothing is copied.
    let scan_whole = |verify: bool| {
        let mut s = Session::new();
        s.policy.verify = verify;
        let f = s.add_whole(Arc::clone(&b.bytes) as Arc<dyn AsRef<[u8]> + Send + Sync>);
        let seg = s
            .run(|ctx| Segment::open(ctx, f, &OpenOptions::default()))
            .unwrap();
        let t0 = Instant::now();
        let (mut edges, mut sum) = (0u64, 0u64);
        seg.scan(&s, t, AdjKind::Out, 8 << 20, |_, ns| {
            edges += ns.len() as u64;
            sum += ns.iter().map(|&u| u64::from(u)).sum::<u64>();
            Ok(())
        })
        .unwrap();
        std::hint::black_box(sum);
        edges as f64 / t0.elapsed().as_secs_f64() / 1e6
    };
    let whole_checked = scan_whole(true);
    let whole_unchecked = scan_whole(false);

    // Baselines for a full scan, the read a whole-graph algorithm does.
    // (a) The engine's plain layout: `u64` offsets and `u32` targets, read
    // as slices (index version 7's main sections).
    let t0 = Instant::now();
    let (mut scanned, mut sum) = (0u64, 0u64);
    for v in 0..n {
        let ns = g.of(v);
        scanned += ns.len() as u64;
        sum += ns.iter().map(|&u| u64::from(u)).sum::<u64>();
    }
    std::hint::black_box(sum);
    let csr_scan = scanned as f64 / t0.elapsed().as_secs_f64() / 1e6;
    // (b) The engine's compressed layout (#173): one buffer of varint-gap
    // segments and `u64` byte offsets, decoded a node at a time with this
    // crate's checking decoder. No pages, no checksums.
    let mut packed: Vec<u8> = Vec::new();
    let mut byte_offsets: Vec<u64> = Vec::with_capacity(n as usize + 1);
    byte_offsets.push(0);
    for v in 0..n {
        encode_segment(g.of(v), &mut packed);
        byte_offsets.push(packed.len() as u64);
    }
    let t0 = Instant::now();
    let (mut scanned, mut sum) = (0u64, 0u64);
    let mut buf = Vec::new();
    for v in 0..n as usize {
        buf.clear();
        decode_segment(
            &packed[byte_offsets[v] as usize..byte_offsets[v + 1] as usize],
            u64::from(n),
            &mut buf,
        )
        .unwrap();
        scanned += buf.len() as u64;
        sum += buf.iter().map(|&u| u64::from(u)).sum::<u64>();
    }
    std::hint::black_box(sum);
    let packed_scan = scanned as f64 / t0.elapsed().as_secs_f64() / 1e6;
    json!({
        "scan_whole_medges_per_s_checked": whole_checked,
        "scan_whole_medges_per_s_unchecked": whole_unchecked,
        "csr_u32_scan_medges_per_s": csr_scan,
        "flat_varint_scan_medges_per_s": packed_scan,
        "flat_varint_bytes_per_edge": (packed.len() as f64 + 8.0 * f64::from(n)) / g.n_edges() as f64,
        "open_ms": open_ms,
        "random_neighbors_per_s_first": nodes.len() as f64 / first,
        "random_neighbors_per_s": nodes.len() as f64 / again,
        "random_edges_per_s": edges as f64 / again,
        "csr_slice_neighbors_per_s": nodes.len() as f64 / csr,
        "scan_medges_per_s_checked": scan_checked,
        "scan_medges_per_s_unchecked": scan_unchecked,
        "scan_requests": scan_requests, "scan_mib": scan_mib,
    })
}

fn row(c: &Value) -> String {
    let q = |name: &str, f: &str| c[name][f].as_f64().unwrap_or(f64::NAN);
    format!(
        "| {} | {} | {:.0} | {:.0} | {:.2} | {:.0} | {:.0} | {:.0} | {:.0} / {:.0} | {:.0} / {:.0} | {:.0} / {:.0} | {:.0} | {:.0} / {:.0} | {:.0} / {:.0} |",
        c["label"].as_str().unwrap_or(""),
        c["page_kib"].as_u64().map_or("none".into(), |p| format!("{p} KiB")),
        c["file_mib"].as_f64().unwrap_or(0.0),
        c["open"]["kib"].as_f64().unwrap_or(0.0),
        c["out_bytes_per_edge"].as_f64().unwrap_or(0.0),
        q("lookup", "rounds_p50"),
        q("lookup", "kib_p50"),
        q("hop1_out", "rounds_p50"),
        q("hop1_out", "requests_p50"),
        q("hop1_out", "requests_p90"),
        q("hop1_out", "kib_p50"),
        q("hop1_out", "kib_p90"),
        q("hop1_out", "ms_p50"),
        q("hop1_out", "ms_p90"),
        q("hop2", "rounds_p50"),
        q("hop2", "requests_p50"),
        q("hop2", "requests_p90"),
        q("hop2", "kib_p50"),
        q("hop2", "kib_p90"),
    )
}

/// Write the default configuration's base and deltas, and the seeds: the
/// keys `remote.rs` looks up and the nodes it reads the deltas' 1-hop of.
fn write_files(dir: &str, b: &Built, deltas: &[Arc<Vec<u8>>], seeds: &[u32], seeds_in: &[u32]) {
    let dir = std::path::Path::new(dir);
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("base.ugi"), b.bytes.as_slice()).unwrap();
    for (i, d) in deltas.iter().enumerate() {
        std::fs::write(dir.join(format!("delta-{}.ugi", i + 1)), d.as_slice()).unwrap();
    }
    let key = |s: &u32| match key_of(*s, false) {
        Key::Int(k) => k,
        Key::Bytes(_) => unreachable!("integer keys"),
    };
    let seeds_json = json!({
        "keys": seeds.iter().map(key).collect::<Vec<_>>(),
        "keys_in": seeds_in.iter().map(key).collect::<Vec<_>>(),
        "nodes": seeds.iter().map(|&s| b.perm[s as usize]).collect::<Vec<_>>(),
    });
    std::fs::write(dir.join("seeds.json"), seeds_json.to_string()).unwrap();
    eprintln!(
        "wrote the base, {} deltas and the seeds to {}",
        deltas.len(),
        dir.display()
    );
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let arg = |name: &str, default: &str| -> String {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1).cloned())
            .unwrap_or_else(|| default.to_string())
    };
    let n: u32 = arg("--nodes", "200000").parse().unwrap();
    let degree: f64 = arg("--degree", "32").parse().unwrap();
    let mu: f64 = arg("--mu", "0.4").parse().unwrap();
    let seed: u64 = arg("--seed", "7").parse().unwrap();
    let queries: usize = arg("--queries", "400").parse().unwrap();
    let hot: u32 = arg("--hot", "16384").parse().unwrap();
    let sweeps: u32 = arg("--sweeps", "5").parse().unwrap();
    let quick = args.iter().any(|a| a == "--quick");
    // Only the given order and the default one: for a large real graph.
    let main_only = args.iter().any(|a| a == "--main-only");
    let out_path = arg("--out", "");
    // Write the default configuration's base, its deltas and the seeds'
    // keys here, for `remote.rs` to read over a network.
    let write_dir = arg("--write-dir", "");

    let edges_path = arg("--edges", "");
    let edges_bin = arg("--edges-bin", "");
    let mut rng = Rng(seed);
    let t0 = Instant::now();
    let (src, dst) = if !edges_bin.is_empty() {
        read_edges_bin(&edges_bin)
    } else if edges_path.is_empty() {
        gen_graph(n, degree, mu, &mut rng)
    } else {
        read_edges(&edges_path)
    };
    let edges_path = if edges_bin.is_empty() {
        edges_path
    } else {
        edges_bin
    };
    let n = src
        .iter()
        .chain(&dst)
        .max()
        .map_or(0, |m| m + 1)
        .max(n.min(1));
    let n = NAMES.get().map_or(n, |names| names.len() as u32);
    let n = INT_KEYS.get().map_or(n, |keys| keys.len() as u32);
    let real = NAMES.get().is_some() || INT_KEYS.get().is_some();
    let given = Csr::from_pairs(n, &src, &dst).unwrap();
    drop((src, dst));
    let given_in = given.transpose();
    let m = given.n_edges();
    eprintln!(
        "graph: {n} nodes, {m} edges, {} ({:.1}s)",
        if real {
            format!("from {edges_path}")
        } else {
            format!("mu = {mu}")
        },
        t0.elapsed().as_secs_f64()
    );
    // Seeds: original ids with out-edges (1-hop out, 2-hop) and with
    // in-edges (1-hop in), uniform.
    let pick = |rng: &mut Rng, g: &Csr| -> Vec<u32> {
        let mut v = Vec::new();
        while v.len() < queries {
            let s = rng.below(u64::from(n)) as u32;
            if g.degree(s) > 0 {
                v.push(s);
            }
        }
        v
    };
    let seeds = pick(&mut rng, &given);
    let seeds_in = pick(&mut rng, &given_in);

    let community = Order::HotCommunity { hot, sweeps };
    {
        let label = ursa_format::graph::label_propagation(&given, &given_in, sweeps);
        let mut size: HashMap<u32, u32> = HashMap::new();
        for &l in &label {
            *size.entry(l).or_default() += 1;
        }
        let largest = size.values().copied().max().unwrap_or(0);
        eprintln!(
            "label propagation: {} communities, the largest {:.1}% of the nodes",
            size.len(),
            100.0 * f64::from(largest) / f64::from(n.max(1))
        );
    }
    let mut configs: Vec<Value> = Vec::new();
    let mut main: Option<Built> = None;
    let b512 = 512 << 10;
    let mut plan: Vec<(&str, Order, u32, u32, bool, bool, u32)> = vec![
        // label, order, page KiB, prelude budget, full open, string keys,
        // key page size
        ("given", Order::Given, 32, b512, true, false, 0),
        ("in-degree", Order::InDegree, 32, b512, true, false, 0),
        ("bfs", Order::Bfs, 32, b512, true, false, 0),
        ("hot-community", community, 32, b512, true, false, 0),
        ("hot-community", community, 16, b512, true, false, 0),
        ("hot-community", community, 64, b512, true, false, 0),
        ("hot-community", community, 256, b512, true, false, 0),
        (
            "hot-community, string keys in 32 KiB pages",
            community,
            32,
            b512,
            true,
            true,
            32 << 10,
        ),
        (
            "hot-community, string keys in 8 KiB pages",
            community,
            32,
            b512,
            true,
            true,
            8 << 10,
        ),
        (
            "hot-community, string keys in 4 KiB pages",
            community,
            32,
            b512,
            true,
            true,
            4 << 10,
        ),
        (
            "hot-community, small open",
            community,
            32,
            0,
            false,
            false,
            0,
        ),
    ];
    if quick {
        plan.truncate(4);
    }
    if main_only {
        plan.retain(|p| p.0 == "given" || (p.0 == "hot-community" && p.2 == 32));
    }
    let mut perms: HashMap<&'static str, ()> = HashMap::new();
    for (label, order, page_kib, budget, full, strings, key_page) in plan {
        let t0 = Instant::now();
        let b = build(
            &given,
            &given_in,
            order,
            page_kib << 10,
            budget,
            strings,
            if key_page == 0 { 8 << 10 } else { key_page },
        );
        let built = t0.elapsed().as_secs_f64();
        let t0 = Instant::now();
        let mut c = run_config(&b, label, page_kib, full, strings, &seeds, &seeds_in, true);
        c["build_s"] = json!(built);
        eprintln!(
            "{} ({built:.1}s build, {:.1}s queries)",
            row(&c),
            t0.elapsed().as_secs_f64()
        );
        configs.push(c);
        perms.insert(order.name(), ());
        if label == "hot-community" && page_kib == 32 {
            main = Some(b);
        }
    }
    let main = main.expect("the main configuration ran");
    let flat = run_flat(&main, &seeds);
    eprintln!("{}", row(&flat));
    let delta_files = make_deltas(&main, &mut rng);
    let deltas = run_deltas(&main, &delta_files, &seeds);
    if !write_dir.is_empty() {
        write_files(&write_dir, &main, &delta_files, &seeds, &seeds_in);
    }
    let codecs = codecs(&main);
    let local = local_speed(&main, &mut rng);

    println!("| Order | Page | File MiB | Open KiB | Out B/edge | Lookup rounds | Lookup KiB p50 | 1-hop rounds | 1-hop requests p50 / p90 | 1-hop KiB p50 / p90 | 1-hop ms p50 / p90 | 2-hop rounds | 2-hop requests p50 / p90 | 2-hop KiB p50 / p90 |");
    println!("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|");
    for c in &configs {
        println!("{}", row(c));
    }
    println!("{}", row(&flat));
    let all = json!({
        "graph": if real {
            json!({"nodes": n, "edges": m, "source": edges_path, "seed": seed})
        } else {
            json!({"nodes": n, "edges": m, "mu": mu, "degree": degree, "seed": seed})
        },
        "link": {"rtt_ms": RTT_MS, "mbps": MBPS},
        "configs": configs, "flat": flat, "deltas": deltas, "codecs": codecs, "local": local,
    });
    println!(
        "\ndeltas: {}",
        serde_json::to_string_pretty(&all["deltas"]).unwrap()
    );
    println!(
        "codecs: {}",
        serde_json::to_string_pretty(&all["codecs"]).unwrap()
    );
    println!(
        "local: {}",
        serde_json::to_string_pretty(&all["local"]).unwrap()
    );
    if !out_path.is_empty() {
        std::fs::write(&out_path, serde_json::to_string_pretty(&all).unwrap()).unwrap();
    }
}
