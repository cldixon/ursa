//! Neighbour aggregation — a per-node segmented reduction over the CSR.
//!
//! `ur.neighbors(edges, direction).agg(ur.col("capacity").mean())` computes, for
//! each node `u`, an aggregate of an attribute over `u`'s neighbours. The
//! attribute arrives already aligned to dense node index (`attr[v]` is node `v`'s
//! value, or `None` if it has no attribute row); the reduction walks each node's
//! adjacency and folds the present neighbour values. No neighbour list is ever
//! materialized — this is a segmented reduction straight over the adjacency.

use crate::blocks::Blocks;

use crate::topology::{Adjacency, Direction, EdgeMask, Topology};

/// The supported neighbour aggregations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AggKind {
    Mean,
    Sum,
    Min,
    Max,
    Count,
    NUnique,
}

/// For each node, aggregate `attr` over its neighbours in `direction`.
///
/// `result[u]` is `None` where the aggregate is undefined (mean/min/max over a
/// node with no attributed neighbours); `sum`/`count`/`n_unique` return `0` in
/// that case. `Both` unions out- and in-neighbours (a neighbour reachable via
/// both directions is folded twice, matching multiplicity-is-rows).
///
/// Each node's reduction is independent, so the outer loop runs in parallel
/// (rayon); results collect positionally, so the output order is identical to a
/// serial run. `n_unique` sorts the gathered values (O(d log d)) instead of the
/// former O(d²) linear-scan dedup — decisive on the power-law hubs that are the
/// target workload. The sort scratch buffer is reused per worker via `map_init`.
pub fn neighbor_aggregate(
    topo: &Topology,
    attr: &[Option<f64>],
    mask: Option<&EdgeMask>,
    direction: Direction,
    agg: AggKind,
) -> Vec<Option<f64>> {
    assert_eq!(
        attr.len(),
        topo.n_nodes(),
        "attr length must equal the node count"
    );
    let n = topo.n_nodes();
    // Resolve the transpose before the parallel loop, so it is built (in parallel)
    // here rather than lazily by the first worker that needs it.
    if direction != Direction::Out {
        topo.incoming();
    }
    // Blocks of about equal degree in `direction`: after the in-degree
    // relabel the heavy nodes are contiguous.
    let out = topo.out();
    let inc = (direction != Direction::Out).then(|| topo.incoming());
    let blocks = Blocks::new(n, |u| {
        let o = if direction == Direction::In {
            0
        } else {
            out.offsets[u]
        };
        o + inc.map_or(0, |i| i.offsets[u])
    });
    let mut values = vec![None; n];
    blocks.for_each_mut(&mut values, |nodes, slots| {
        let mut scratch = Scratch::default();
        for (u, slot) in nodes.zip(slots) {
            *slot = aggregate_node(topo, attr, mask, direction, agg, u as u32, &mut scratch);
        }
    });
    values
}

/// Aggregate one node's neighbour attribute values. `scratch` is a reusable
/// buffer (only `NUnique` fills it) so the hot path allocates nothing per node.
/// Iterates `(neighbour, edge_row)` pairs so a subgraph `mask` can drop masked-out
/// incident edges.
fn aggregate_node(
    topo: &Topology,
    attr: &[Option<f64>],
    mask: Option<&EdgeMask>,
    direction: Direction,
    agg: AggKind,
    u: u32,
    scratch: &mut Scratch,
) -> Option<f64> {
    let out = topo.out();
    let masked = mask.is_some();
    let Scratch {
        values,
        out_buf,
        in_buf,
    } = scratch;
    match direction {
        Direction::Out => fold_neighbors(pairs(out, u, masked, out_buf), attr, mask, agg, values),
        Direction::In => {
            let inc = topo.incoming();
            fold_neighbors(pairs(inc, u, masked, in_buf), attr, mask, agg, values)
        }
        Direction::Both => {
            let inc = topo.incoming();
            fold_neighbors(
                pairs(out, u, masked, out_buf).chain(pairs(inc, u, masked, in_buf)),
                attr,
                mask,
                agg,
                values,
            )
        }
    }
}

/// The `(neighbour, edge row)` pairs of `u` in `adj`. The rows are read only
/// when `masked` (a mask is what reads them): otherwise each reads as 0,
/// and the adjacency's edge ids are never built (#170).
///
/// A compressed adjacency's neighbours are decoded into `buf`.
fn pairs<'a>(
    adj: &'a Adjacency,
    u: u32,
    masked: bool,
    buf: &'a mut Vec<u32>,
) -> impl Iterator<Item = (&'a u32, &'a u32)> {
    const NO_ROW: u32 = 0;
    let ids = masked.then(|| adj.edge_ids(u));
    adj.neighbors_in(u, buf)
        .iter()
        .enumerate()
        .map(move |(i, v)| (v, ids.map_or(&NO_ROW, |ids| &ids[i])))
}

/// A worker's buffers: the values `NUnique` counts, and each direction's
/// decoded neighbours (a compressed adjacency's).
#[derive(Default)]
struct Scratch {
    values: Vec<f64>,
    out_buf: Vec<u32>,
    in_buf: Vec<u32>,
}

/// Fold the present attribute values of a `(neighbour, edge_row)` iterator into one
/// aggregate. Generic over the iterator so `Out`/`In` (a slice zip) and `Both`
/// (a chained zip) monomorphize without boxing. A masked-out edge row is skipped.
///
/// The kind is matched once, outside the loop over the edges, so each kind's
/// loop does only its own work: a count adds no floats, a sum compares none.
/// (One loop used to keep the count, the sum, the minimum and the maximum,
/// and test the kind per edge, whatever was asked.) Each loop reads the values
/// in adjacency order, as that one did, so a sum adds in the same order and a
/// minimum or maximum over NaNs or signed zeros keeps the same value. The
/// loops are `for_each` calls, not `for` loops, so that `Both`'s chain runs
/// as its two halves one after the other, not a test of which half per edge.
fn fold_neighbors<'a, I: Iterator<Item = (&'a u32, &'a u32)>>(
    neighbors: I,
    attr: &[Option<f64>],
    mask: Option<&EdgeMask>,
    agg: AggKind,
    scratch: &mut Vec<f64>,
) -> Option<f64> {
    // The values present on the kept edges' neighbours, in adjacency order.
    let present = neighbors.filter_map(|(&v, &e)| {
        if mask.is_none_or(|m| m.keep(e)) {
            attr[v as usize]
        } else {
            None
        }
    });
    match agg {
        AggKind::Count => Some(present.count() as f64),
        AggKind::NUnique => {
            scratch.clear();
            scratch.extend(present);
            Some(count_distinct(scratch) as f64)
        }
        AggKind::Sum => {
            let mut sum = 0.0;
            present.for_each(|x| sum += x);
            Some(sum)
        }
        AggKind::Mean => {
            let mut count: u64 = 0;
            let mut sum = 0.0;
            present.for_each(|x| {
                count += 1;
                sum += x;
            });
            (count > 0).then(|| sum / count as f64)
        }
        // A minimum starts at +inf and takes a value only if it is less, so
        // a NaN never replaces it; the count tells no value from all-infinite.
        AggKind::Min => {
            let mut count: u64 = 0;
            let mut min = f64::INFINITY;
            present.for_each(|x| {
                count += 1;
                if x < min {
                    min = x;
                }
            });
            (count > 0).then_some(min)
        }
        AggKind::Max => {
            let mut count: u64 = 0;
            let mut max = f64::NEG_INFINITY;
            present.for_each(|x| {
                count += 1;
                if x > max {
                    max = x;
                }
            });
            (count > 0).then_some(max)
        }
    }
}

/// Count distinct values by sorting and counting runs — O(d log d) and cache
/// friendly, replacing the former O(d²) `Vec::contains` scan.
///
/// Values are canonicalized first so `-0.0` counts as `0.0` and every NaN
/// collapses to one, matching SQL `COUNT(DISTINCT)` (and fixing the old
/// `==`-dedup, which — since `NaN != NaN` — counted each NaN separately). After
/// canonicalization, bit-equality on the `total_cmp`-sorted values is exact.
fn count_distinct(values: &mut [f64]) -> u64 {
    for x in values.iter_mut() {
        if x.is_nan() {
            *x = f64::NAN;
        } else if *x == 0.0 {
            *x = 0.0; // normalize -0.0 to +0.0
        }
    }
    values.sort_unstable_by(f64::total_cmp);
    let mut distinct: u64 = 0;
    let mut prev_bits: Option<u64> = None;
    for &x in values.iter() {
        let bits = x.to_bits();
        if prev_bits != Some(bits) {
            distinct += 1;
            prev_bits = Some(bits);
        }
    }
    distinct
}

#[cfg(test)]
mod tests {
    use super::*;

    // hub graph: 1->0, 2->0, 3->0  (node 0's in-neighbours are 1,2,3)
    fn hub() -> Topology {
        Topology::build(4, vec![1, 2, 3], vec![0, 0, 0])
    }

    #[test]
    fn mean_over_in_neighbours() {
        let t = hub();
        let attr = vec![Some(0.0), Some(10.0), Some(20.0), Some(30.0)];
        let out = neighbor_aggregate(&t, &attr, None, Direction::In, AggKind::Mean);
        assert_eq!(out[0], Some(20.0)); // mean(10,20,30)
        assert_eq!(out[1], None); // node 1 has no in-neighbours
    }

    #[test]
    fn sum_and_count_default_to_zero_when_empty() {
        let t = hub();
        let attr = vec![Some(1.0); 4];
        let s = neighbor_aggregate(&t, &attr, None, Direction::In, AggKind::Sum);
        assert_eq!(s[0], Some(3.0));
        assert_eq!(s[1], Some(0.0)); // empty sum -> 0
        let c = neighbor_aggregate(&t, &attr, None, Direction::In, AggKind::Count);
        assert_eq!(c[0], Some(3.0));
        assert_eq!(c[1], Some(0.0));
    }

    #[test]
    fn skips_missing_attributes() {
        let t = hub();
        // node 2 has no attribute value
        let attr = vec![None, Some(10.0), None, Some(30.0)];
        let out = neighbor_aggregate(&t, &attr, None, Direction::In, AggKind::Mean);
        assert_eq!(out[0], Some(20.0)); // mean(10, 30), 2 skipped
    }

    #[test]
    fn n_unique_counts_distinct() {
        let t = hub();
        let attr = vec![None, Some(5.0), Some(5.0), Some(9.0)];
        let out = neighbor_aggregate(&t, &attr, None, Direction::In, AggKind::NUnique);
        assert_eq!(out[0], Some(2.0)); // {5, 9}
    }

    #[test]
    fn n_unique_canonicalizes_zero_and_nan() {
        // -0.0 counts as 0.0, and every NaN collapses to one (SQL COUNT(DISTINCT)).
        // hub: 1,2,3 -> 0. Give node 0 four in-neighbours (extend the hub).
        let t = Topology::build(5, vec![1, 2, 3, 4], vec![0, 0, 0, 0]);
        let attr = vec![
            Some(0.0),
            Some(-0.0),
            Some(0.0),
            Some(f64::NAN),
            Some(f64::NAN),
        ];
        // in-neighbours of 0 carry {-0.0, 0.0, NaN, NaN} -> distinct {0.0, NaN} = 2
        let out = neighbor_aggregate(&t, &attr, None, Direction::In, AggKind::NUnique);
        assert_eq!(out[0], Some(2.0));
    }

    #[test]
    fn parallel_matches_serial_on_a_larger_hub() {
        // A wider hub with repeats exercises the sort-based n_unique path.
        let src: Vec<u32> = (1..50).collect();
        let dst: Vec<u32> = vec![0; 49];
        let t = Topology::build(50, src, dst);
        let mut attr = vec![Some(0.0); 50];
        for (i, a) in attr.iter_mut().enumerate().skip(1) {
            *a = Some((i % 7) as f64); // 7 distinct values among the 49 neighbours
        }
        let out = neighbor_aggregate(&t, &attr, None, Direction::In, AggKind::NUnique);
        assert_eq!(out[0], Some(7.0));
    }

    /// One node's aggregate as the single loop computed it before the kinds
    /// had loops of their own: every statistic, then the one asked for.
    fn fold_all(values: &[f64], agg: AggKind) -> Option<f64> {
        let mut count: u64 = 0;
        let mut sum = 0.0;
        let mut min = f64::INFINITY;
        let mut max = f64::NEG_INFINITY;
        for &x in values {
            count += 1;
            sum += x;
            if x < min {
                min = x;
            }
            if x > max {
                max = x;
            }
        }
        match agg {
            AggKind::Count => Some(count as f64),
            AggKind::NUnique => Some(count_distinct(&mut values.to_vec()) as f64),
            AggKind::Sum => Some(sum),
            _ if count == 0 => None,
            AggKind::Mean => Some(sum / count as f64),
            AggKind::Min => Some(min),
            AggKind::Max => Some(max),
        }
    }

    /// splitmix64.
    fn next(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    const KINDS: [AggKind; 6] = [
        AggKind::Mean,
        AggKind::Sum,
        AggKind::Min,
        AggKind::Max,
        AggKind::Count,
        AggKind::NUnique,
    ];

    /// `m` random edges over `n` nodes, a mask keeping three in four, and
    /// attribute values whose sum depends on the order they are added in,
    /// with missing ones, NaNs, infinities and both zeros among them.
    fn random(n: usize, m: usize) -> (Vec<u32>, Vec<u32>, Vec<bool>, Vec<Option<f64>>) {
        let mut st = 3;
        let (src, dst): (Vec<u32>, Vec<u32>) = (0..m)
            .map(|_| {
                (
                    (next(&mut st) % n as u64) as u32,
                    (next(&mut st) % n as u64) as u32,
                )
            })
            .unzip();
        let keep: Vec<bool> = (0..m).map(|_| !next(&mut st).is_multiple_of(4)).collect();
        let attr: Vec<Option<f64>> = (0..n)
            .map(|_| match next(&mut st) % 48 {
                0..=3 => None,
                4 => Some(f64::NAN),
                5 => Some(f64::INFINITY),
                6 => Some(f64::NEG_INFINITY),
                7 => Some(-0.0),
                8 => Some(0.0),
                x => Some((next(&mut st) % 1000) as f64 * 10f64.powi(x as i32 % 12 - 6)),
            })
            .collect();
        (src, dst, keep, attr)
    }

    #[test]
    fn each_kind_matches_the_single_loop_bit_for_bit() {
        // Sparse enough that some nodes have no neighbour, or none with a
        // finite value.
        let (n, m) = (400usize, 1500usize);
        let (src, dst, keep, attr) = random(n, m);
        let t = Topology::build(n, src, dst);
        let mask = EdgeMask::from_bools(&keep);
        for dir in [Direction::Out, Direction::In, Direction::Both] {
            for mk in [None, Some(&mask)] {
                for agg in KINDS {
                    let got = neighbor_aggregate(&t, &attr, mk, dir, agg);
                    for u in 0..n as u32 {
                        // The node's values in adjacency order, out then in.
                        let mut values = Vec::new();
                        let mut gather = |adj: &Adjacency| {
                            for (&v, &e) in adj.neighbors(u).iter().zip(adj.edge_ids(u)) {
                                if mk.is_none_or(|m| m.keep(e)) {
                                    values.extend(attr[v as usize]);
                                }
                            }
                        };
                        if dir != Direction::In {
                            gather(t.out());
                        }
                        if dir != Direction::Out {
                            gather(t.incoming());
                        }
                        assert_eq!(
                            got[u as usize].map(f64::to_bits),
                            fold_all(&values, agg).map(f64::to_bits),
                            "{dir:?} {agg:?} masked={} node {u}",
                            mk.is_some()
                        );
                    }
                }
            }
        }
    }

    /// Timing, not a check: each kind over 16M random edges.
    /// `cargo test -p ursa-core --release neighbor_agg_timing -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn neighbor_agg_timing() {
        let (n, m) = (1_000_000usize, 16_000_000usize);
        let (src, dst, _, attr) = random(n, m);
        let t = Topology::build(n, src, dst);
        t.incoming();
        for dir in [Direction::In, Direction::Both] {
            for agg in KINDS {
                let mut best = f64::INFINITY;
                for _ in 0..5 {
                    let start = std::time::Instant::now();
                    std::hint::black_box(neighbor_aggregate(&t, &attr, None, dir, agg));
                    best = best.min(start.elapsed().as_secs_f64() * 1e3);
                }
                println!("{dir:?} {agg:?}: {best:.1} ms");
            }
        }
    }
}
