//! Decoders for the compressed adjacency, side by side (URSA-83).
//!
//! `ursa_core::packed` stores each sorted neighbour segment as LEB128 gaps.
//! This bench times its decoders against another format's, which is not wired
//! into the topology, on the same segments:
//!
//! - `leb/bytes`: `packed::for_each`, a byte at a time: what a CPU without the
//!   instructions for the next runs.
//! - `leb/simd`: `Packed::for_each`, the topology's own: the same bytes, four
//!   gaps a step (Masked VByte) where the CPU can.
//! - `svb/scalar`, `svb/simd`: Stream VByte (Lemire, Kurz and Rupp, 2018),
//!   another format: per segment, two bits of length per gap, four gaps a
//!   control byte, then the gaps' bytes. The SIMD decoder needs SSSE3.
//! - `plain`: the uncompressed targets, the floor.
//!
//! Two sinks: `sum` adds the neighbours up (the decode alone), and `pull` adds
//! up a per-node `f64` read through each neighbour, on every thread, as an
//! iteration of a pull PageRank does.
//!
//! Two graphs, 32M edges each: `rmat`, the `scale` group's graph of the
//! `kernels` bench (numbered by in-degree), and `local`, whose neighbours are
//! mostly less than 128 apart. Their segment lengths, gap lengths and encoded
//! sizes are printed first.
//!
//! ```text
//! cargo bench -p ursa-core --bench codecs
//! ```

use std::time::Duration;

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion, SamplingMode};
use rayon::prelude::*;
use ursa_core::{packed, NodeOrder, Packed, Topology};

/// Bytes the Stream VByte decoders may read past the end of the last segment.
const SLACK: usize = 16;

/// Segments under Stream VByte: node `u`'s is `bytes[at[u]..at[u + 1]]`.
struct Coded {
    at: Vec<u64>,
    /// The segments, then [`SLACK`] zero bytes.
    bytes: Vec<u8>,
}

/// A graph: slot offsets, sorted segments and both codings of them.
struct Graph {
    offsets: Vec<u64>,
    targets: Vec<u32>,
    leb: Packed,
    svb: Coded,
}

impl Graph {
    fn n(&self) -> usize {
        self.offsets.len() - 1
    }

    fn new(offsets: Vec<u64>, targets: Vec<u32>) -> Graph {
        let code = |f: &dyn Fn(&[u32], &mut Vec<u8>)| {
            let (mut at, mut bytes) = (vec![0], Vec::new());
            for w in offsets.windows(2) {
                f(&targets[w[0] as usize..w[1] as usize], &mut bytes);
                at.push(bytes.len() as u64);
            }
            (at, bytes)
        };
        let (at, bytes) = code(&|seg, out| {
            let at = out.len();
            out.resize(at + packed::segment_len(seg), 0);
            packed::encode_segment(seg, &mut out[at..]);
        });
        let leb = Packed {
            byte_offsets: at.into(),
            bytes: bytes.into(),
        };
        let (at, mut bytes) = code(&svb_encode);
        bytes.resize(bytes.len() + SLACK, 0);
        let svb = Coded { at, bytes };
        Graph {
            offsets,
            targets,
            leb,
            svb,
        }
    }

    /// The `scale` group's graph: R-MAT, 32M edges over 4M nodes, numbered by
    /// in-degree. `incoming`: its transpose, which a pull reads.
    fn rmat(incoming: bool) -> Graph {
        let mut rng = XorShift::new(6);
        let m = 32_000_000;
        let (mut src, mut dst) = (Vec::with_capacity(m), Vec::with_capacity(m));
        for _ in 0..m {
            let (mut u, mut v) = (0u32, 0u32);
            for _ in 0..22 {
                let r = rng.unit();
                let (bu, bv) = if r < 0.57 {
                    (0, 0)
                } else if r < 0.57 + 0.19 {
                    (0, 1)
                } else if r < 0.57 + 0.19 + 0.19 {
                    (1, 0)
                } else {
                    (1, 1)
                };
                u = (u << 1) | bu;
                v = (v << 1) | bv;
            }
            src.push(u);
            dst.push(v);
        }
        let t = Topology::build_ordered(1 << 22, src, dst, NodeOrder::InDegree).compressed(None);
        let adj = if incoming { t.incoming() } else { t.out() }.unpacked();
        Graph::new(adj.offsets.to_vec(), adj.targets.to_vec())
    }

    /// 1M nodes of 32 neighbours on average, their degrees skewed, each
    /// segment a run of nearby nodes: 15 gaps in 16 are below 64, the others
    /// below 4096.
    fn local() -> Graph {
        let mut rng = XorShift::new(9);
        let n = 1_000_000u32;
        let (mut offsets, mut targets) = (vec![0u64], Vec::new());
        for u in 0..n {
            // Mean 32: a power law cut at both ends.
            let degree = ((10.3 / (1.0 - rng.unit()).powf(0.7)) as usize).min(20_000);
            let mut v = u.saturating_sub(degree as u32 * 16);
            for _ in 0..degree {
                v += if rng.below(16) == 0 {
                    rng.below(4096)
                } else {
                    rng.below(64)
                };
                if v >= n {
                    break;
                }
                targets.push(v);
            }
            offsets.push(targets.len() as u64);
        }
        Graph::new(offsets, targets)
    }

    /// Print the segment lengths, gap lengths and encoded sizes.
    fn describe(&self, name: &str) {
        let (n, m) = (self.n(), self.targets.len());
        let mut gap_bytes = [0usize; 5];
        // Slots by their segment's length, and gaps whose length in bytes is
        // not that of the gap before: what a branch on it mispredicts.
        let classes = [4usize, 16, 64, 256, 4096, usize::MAX];
        let (mut nodes, mut slots) = ([0usize; 6], [0usize; 6]);
        let (mut empty, mut changes) = (0, 0);
        let mut last = 0;
        for w in self.offsets.windows(2) {
            let seg = &self.targets[w[0] as usize..w[1] as usize];
            if seg.is_empty() {
                empty += 1;
                continue;
            }
            let k = classes.iter().position(|&c| seg.len() <= c).unwrap();
            nodes[k] += 1;
            slots[k] += seg.len();
            let mut prev = 0;
            for &v in seg {
                let len = packed::varint_len(v - prev);
                gap_bytes[len - 1] += 1;
                changes += usize::from(len != last);
                (last, prev) = (len, v);
            }
        }
        let pct = |x: usize, of: usize| 100.0 * x as f64 / of as f64;
        let (leb, svb) = (self.leb.bytes.len(), self.svb.bytes.len() - SLACK);
        println!("{name}: {n} nodes ({empty} with no neighbour), {m} slots");
        println!(
            "  LEB128 bytes per gap: 1..5 = {:.1?} %; length differs from the gap before: {:.1} %",
            gap_bytes.map(|g| pct(g, m)),
            pct(changes, m)
        );
        println!(
            "  segments of 1-4, -16, -64, -256, -4096, more: {:.1?} % of the slots, {:.1?} % of the non-empty nodes",
            slots.map(|s| pct(s, m)),
            nodes.map(|s| pct(s, n - empty)),
        );
        println!(
            "  bytes per slot: LEB128 {:.3}, Stream VByte {:.3} ({:+.1} %)",
            leb as f64 / m as f64,
            svb as f64 / m as f64,
            100.0 * (svb as f64 / leb as f64 - 1.0)
        );
    }
}

/// xorshift64*, as in the `kernels` bench.
struct XorShift(u64);

impl XorShift {
    fn new(seed: u64) -> Self {
        XorShift(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: u32) -> u32 {
        (((self.next_u64() >> 32) * u64::from(n)) >> 32) as u32
    }
    fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }
}

// ---------------------------------------------------------------------------
// The decoders. Each calls `f` with node `u`'s neighbours, in order.
// ---------------------------------------------------------------------------

trait Decoder: Sync {
    fn for_each(&self, g: &Graph, u: usize, f: impl FnMut(u32));
}

struct Plain;
impl Decoder for Plain {
    #[inline(always)]
    fn for_each(&self, g: &Graph, u: usize, f: impl FnMut(u32)) {
        let (s, e) = (g.offsets[u] as usize, g.offsets[u + 1] as usize);
        g.targets[s..e].iter().copied().for_each(f)
    }
}

struct LebBytes;
impl Decoder for LebBytes {
    #[inline(always)]
    fn for_each(&self, g: &Graph, u: usize, f: impl FnMut(u32)) {
        packed::for_each(g.leb.segment(u as u32), f)
    }
}

struct LebSimd;
impl Decoder for LebSimd {
    #[inline(always)]
    fn for_each(&self, g: &Graph, u: usize, f: impl FnMut(u32)) {
        g.leb.for_each(u as u32, f)
    }
}

/// Encode `seg` as Stream VByte: the control bytes, then the gaps' bytes.
fn svb_encode(seg: &[u32], out: &mut Vec<u8>) {
    let ctrl = out.len();
    out.resize(ctrl + seg.len().div_ceil(4), 0);
    let mut prev = 0;
    for (k, &v) in seg.iter().enumerate() {
        let gap = v - prev;
        prev = v;
        let len = (4 - (gap | 1).leading_zeros() as usize / 8).max(1);
        out[ctrl + k / 4] |= ((len - 1) as u8) << (2 * (k % 4));
        out.extend_from_slice(&gap.to_le_bytes()[..len]);
    }
}

struct SvbScalar;
impl Decoder for SvbScalar {
    #[inline(always)]
    fn for_each(&self, g: &Graph, u: usize, mut f: impl FnMut(u32)) {
        const MASK: [u32; 4] = [0xff, 0xffff, 0xff_ffff, u32::MAX];
        let degree = (g.offsets[u + 1] - g.offsets[u]) as usize;
        let (all, start) = (&g.svb.bytes[..], g.svb.at[u] as usize);
        let mut at = start + degree.div_ceil(4);
        assert!(g.svb.at[u + 1] as usize + SLACK <= all.len());
        let mut prev = 0u32;
        for k in 0..degree {
            let code = (all[start + k / 4] >> (2 * (k % 4)) & 3) as usize;
            // SAFETY: `at` is inside the segment, and `SLACK` bytes follow.
            let w = u32::from_le(unsafe { all.as_ptr().add(at).cast::<u32>().read_unaligned() });
            prev = prev.wrapping_add(w & MASK[code]);
            f(prev);
            at += code + 1;
        }
    }
}

#[cfg(target_arch = "x86_64")]
mod x86 {
    use std::arch::x86_64::*;

    use super::{Decoder, Graph, SLACK};

    pub struct SvbSimd;
    impl Decoder for SvbSimd {
        #[inline(always)]
        fn for_each(&self, g: &Graph, u: usize, f: impl FnMut(u32)) {
            let degree = (g.offsets[u + 1] - g.offsets[u]) as usize;
            assert!(g.svb.at[u + 1] as usize + SLACK <= g.svb.bytes.len());
            // SAFETY: SSSE3 was checked before the bench began, and `SLACK`
            // bytes follow the segment.
            unsafe { svb(&g.svb.bytes, g.svb.at[u] as usize, degree, f) }
        }
    }

    /// The running sums of four gaps after `prev` (in every lane).
    #[inline]
    #[target_feature(enable = "ssse3")]
    fn sums(gaps: __m128i, prev: __m128i) -> __m128i {
        let x = _mm_add_epi32(gaps, _mm_slli_si128::<4>(gaps));
        let x = _mm_add_epi32(x, _mm_slli_si128::<8>(x));
        _mm_add_epi32(x, prev)
    }

    /// A control byte's shuffle and the bytes of its four gaps.
    static SVB: ([[u8; 16]; 256], [u8; 256]) = svb_table();

    const fn svb_table() -> ([[u8; 16]; 256], [u8; 256]) {
        let mut shuffles = [[0xff; 16]; 256];
        let mut lens = [0; 256];
        let mut c = 0;
        while c < 256 {
            let (mut at, mut k) = (0, 0);
            while k < 4 {
                let len = (c >> (2 * k) & 3) + 1;
                let mut b = 0;
                while b < len {
                    shuffles[c][4 * k + b] = at as u8;
                    at += 1;
                    b += 1;
                }
                k += 1;
            }
            lens[c] = at as u8;
            c += 1;
        }
        (shuffles, lens)
    }

    /// # Safety
    ///
    /// The CPU has SSSE3, the segment of `degree` gaps starts at `ctrl`, and
    /// `SLACK` bytes follow it.
    #[target_feature(enable = "ssse3")]
    unsafe fn svb(all: &[u8], ctrl: usize, degree: usize, mut f: impl FnMut(u32)) {
        let mut at = ctrl + degree.div_ceil(4);
        let mut prev = _mm_setzero_si128();
        let mut out = [0u32; 4];
        let mut four = |c: usize, at: &mut usize, out: &mut [u32; 4]| {
            let c = *all.get_unchecked(c) as usize;
            let raw = _mm_loadu_si128(all.as_ptr().add(*at).cast());
            let gaps = _mm_shuffle_epi8(raw, _mm_loadu_si128(SVB.0[c].as_ptr().cast()));
            let x = sums(gaps, prev);
            _mm_storeu_si128(out.as_mut_ptr().cast(), x);
            prev = _mm_shuffle_epi32::<0xff>(x);
            *at += SVB.1[c] as usize;
        };
        for k in 0..degree / 4 {
            four(ctrl + k, &mut at, &mut out);
            f(out[0]);
            f(out[1]);
            f(out[2]);
            f(out[3]);
        }
        if !degree.is_multiple_of(4) {
            four(ctrl + degree / 4, &mut at, &mut out);
            for &v in &out[..degree % 4] {
                f(v);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The benchmarks.
// ---------------------------------------------------------------------------

#[inline(never)]
fn sum<D: Decoder>(d: &D, g: &Graph) -> u64 {
    let mut sum = 0u64;
    for u in 0..g.n() {
        d.for_each(g, u, |v| sum += u64::from(v));
    }
    sum
}

/// Each node's sum of `share` over its neighbours, on every thread.
#[inline(never)]
fn pull<D: Decoder>(d: &D, g: &Graph, share: &[f64], out: &mut [f64], cuts: &[usize]) {
    let mut pieces = Vec::new();
    let mut rest = out;
    for w in cuts.windows(2) {
        let (piece, tail) = rest.split_at_mut(w[1] - w[0]);
        pieces.push((w[0], piece));
        rest = tail;
    }
    pieces.into_par_iter().for_each(|(lo, piece)| {
        for (k, x) in piece.iter_mut().enumerate() {
            let mut acc = 0.0;
            d.for_each(g, lo + k, |v| acc += share[v as usize]);
            *x = acc;
        }
    });
}

fn bench_decoder<D: Decoder>(c: &mut Criterion, graph: &str, name: &str, d: &D, g: &Graph) {
    // Every decoder gives the plain segments.
    let mut k = 0;
    for u in 0..g.n() {
        d.for_each(g, u, |v| {
            assert_eq!(v, g.targets[k]);
            k += 1;
        });
        assert_eq!(k as u64, g.offsets[u + 1], "{name}: node {u}'s degree");
    }

    let share: Vec<f64> = (0..g.n()).map(|v| 1.0 / (v + 1) as f64).collect();
    let mut out = vec![0.0; g.n()];
    let m = g.targets.len() as u64;
    let cuts: Vec<usize> = (0..=256)
        .map(|p| g.offsets.partition_point(|&o| o < m * p / 256))
        .chain([g.n()])
        .collect();
    let cuts: Vec<usize> = [0].into_iter().chain(cuts).collect();

    let mut group = c.benchmark_group(format!("codec/{graph}"));
    group.sampling_mode(SamplingMode::Flat);
    group.bench_function(BenchmarkId::new("sum", name), |b| b.iter(|| sum(d, g)));
    group.bench_function(BenchmarkId::new("pull", name), |b| {
        b.iter(|| pull(d, g, &share, &mut out, &cuts))
    });
    group.finish();
}

fn bench_graph(c: &mut Criterion, name: &str, g: &Graph) {
    g.describe(name);
    bench_decoder(c, name, "plain", &Plain, g);
    bench_decoder(c, name, "leb/bytes", &LebBytes, g);
    bench_decoder(c, name, "leb/simd", &LebSimd, g);
    bench_decoder(c, name, "svb/scalar", &SvbScalar, g);
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("ssse3") {
        bench_decoder(c, name, "svb/simd", &x86::SvbSimd, g);
    }
}

fn bench_codecs(c: &mut Criterion) {
    bench_graph(c, "rmat-out", &Graph::rmat(false));
    bench_graph(c, "rmat-in", &Graph::rmat(true));
    bench_graph(c, "local", &Graph::local());
}

criterion_group! {
    name = benches;
    config = Criterion::default()
        .warm_up_time(Duration::from_millis(500))
        .measurement_time(Duration::from_secs(3))
        .sample_size(15);
    targets = bench_codecs
}
criterion_main!(benches);
