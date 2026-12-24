//! The steps of a biased walk have node2vec's probabilities (URSA-203): the
//! transitions of many walks against the probabilities computed from the edge
//! list by the definition, by a chi-squared test.
//!
//! The kernel draws a step in one of several ways (the step back apart, by
//! refusal, exactly) and looks neighbours up in several more (a short segment,
//! a long one before and after it is sorted, a decoded one), so the graph has
//! a hub longer than any segment that is read through, and is walked enough
//! for every way to be taken. The seeds are fixed: the test cannot fail by
//! chance once it passes.

use std::collections::BTreeMap;

use rayon::prelude::*;
use ursa_core::algo::{random_walk_with, WalkOptions};
use ursa_core::{Direction, EdgeMask, Topology};

const NODES: u32 = 90;

/// Rows `(source, destination, weight, kept by the mask)`: a hub, 0, with 80
/// neighbours each way in no order; a ring among the others with chords, so
/// some steps lead to a neighbour of the previous node; parallel edges, one of
/// them masked and one of weight 0; self-loops, at the hub too; and node 89,
/// which only an edge of weight 0 leaves.
fn rows() -> Vec<(u32, u32, f64, bool)> {
    let mut edges = Vec::new();
    for i in 0..80 {
        let v = 1 + i * 37 % 80;
        edges.push((0, v));
        edges.push((v, 0));
    }
    for v in 1..89 {
        edges.push((v, 1 + v % 88));
        edges.push((v, 1 + v * 7 % 88));
    }
    edges.extend([(0, 5), (0, 5), (5, 0), (5, 6), (5, 6), (7, 6), (7, 6)]);
    edges.extend([(0, 0), (3, 3), (3, 3), (88, 89), (5, 89)]);
    let mut rows: Vec<_> = edges
        .into_iter()
        .enumerate()
        .map(|(i, (s, d))| (s, d, [1.0, 0.25, 3.0, 0.0, 2.0][i % 5], i % 7 != 3))
        .collect();
    rows.push((89, 1, 0.0, true));
    rows
}

/// The edges a step can take from each node: where each leads, and its weight.
fn steps_from(
    rows: &[(u32, u32, f64, bool)],
    direction: Direction,
    weighted: bool,
    masked: bool,
) -> Vec<Vec<(u32, f64)>> {
    let mut from = vec![Vec::new(); NODES as usize];
    for &(s, d, w, kept) in rows {
        if masked && !kept {
            continue;
        }
        let w = if weighted { w } else { 1.0 };
        if direction != Direction::In {
            from[s as usize].push((d, w));
        }
        if direction != Direction::Out {
            from[d as usize].push((s, w));
        }
    }
    from
}

/// The probability of each next node of a walk that came from `previous` to
/// `cur`, by the definition.
fn exact(from: &[Vec<(u32, f64)>], previous: u32, cur: u32, p: f64, q: f64) -> Vec<f64> {
    let mut mass = vec![0.0; NODES as usize];
    for &(v, w) in &from[cur as usize] {
        let near = from[previous as usize].iter().any(|&(x, _)| x == v);
        let bias = match () {
            _ if v == previous => 1.0 / p,
            _ if near => 1.0,
            _ => 1.0 / q,
        };
        mass[v as usize] += w * bias;
    }
    let total: f64 = mass.iter().sum();
    mass.iter().map(|m| m / total).collect()
}

/// How far the counts are from the probabilities under `p` and `q`, in
/// standard deviations of the chi-squared statistic over all pairs of
/// consecutive nodes. Panics on a step that cannot be.
fn distance(
    counts: &BTreeMap<(u32, u32), Vec<u32>>,
    from: &[Vec<(u32, f64)>],
    p: f64,
    q: f64,
) -> f64 {
    let (mut chi2, mut freedom) = (0.0, 0.0);
    for (&(previous, cur), seen) in counts {
        let total: u32 = seen.iter().sum();
        // Cells expected fewer than 8 times count as one.
        let (mut cells, mut rest) = (Vec::new(), (0.0, 0.0));
        for (&k, prob) in seen.iter().zip(exact(from, previous, cur, p, q)) {
            assert!(prob > 0.0 || k == 0, "{previous}, {cur}: no such step");
            let expected = prob * f64::from(total);
            match expected >= 8.0 {
                true => cells.push((f64::from(k), expected)),
                false => rest = (rest.0 + f64::from(k), rest.1 + expected),
            }
        }
        if rest.1 >= 8.0 {
            cells.push(rest);
        } else if let Some(c) = cells.first_mut() {
            *c = (c.0 + rest.0, c.1 + rest.1);
        }
        if cells.len() > 1 {
            chi2 += cells.iter().map(|(k, e)| (k - e).powi(2) / e).sum::<f64>();
            freedom += cells.len() as f64 - 1.0;
        }
    }
    assert!(freedom > 100.0, "too few walks to tell: {freedom}");
    (chi2 - freedom) / (2.0 * freedom).sqrt()
}

#[test]
fn biased_steps_have_the_probabilities_of_the_definition() {
    let rows = rows();
    let weights: Vec<f64> = rows.iter().map(|r| r.2).collect();
    let mask = EdgeMask::from_bools(&rows.iter().map(|r| r.3).collect::<Vec<_>>());
    let build = || {
        let (src, dst) = rows.iter().map(|r| (r.0, r.1)).unzip();
        Topology::build(NODES as usize, src, dst)
    };
    let layouts = [build(), build().compressed(None)];
    let starts: Vec<u32> = (0..NODES).collect();
    // A step back that is likely, unlikely, or by far the likeliest; steps
    // away that are likely, or refused nearly always.
    let biases = [(0.5, 2.0), (0.01, 1.0), (1.0, 100.0), (4.0, 0.25)];

    let mut cases = Vec::new();
    for direction in [Direction::Out, Direction::In, Direction::Both] {
        for weighted in [false, true] {
            for masked in [false, true] {
                for layout in 0..2 {
                    for (p, q) in biases {
                        cases.push((direction, weighted, masked, layout, p, q));
                    }
                }
            }
        }
    }
    cases
        .into_par_iter()
        .for_each(|(direction, weighted, masked, layout, p, q)| {
            let options = WalkOptions {
                direction,
                return_factor: p,
                in_out_factor: q,
                restart: 0.0,
            };
            let walks = random_walk_with(
                &layouts[layout],
                masked.then_some(&mask),
                weighted.then_some(&weights[..]),
                &starts,
                20,
                60,
                Some(203),
                options,
            );
            let mut counts = BTreeMap::new();
            for i in 2..walks.node.len() {
                if walks.step[i] >= 2 {
                    let pair = (walks.node[i - 2], walks.node[i - 1]);
                    let seen = counts
                        .entry(pair)
                        .or_insert_with(|| vec![0u32; NODES as usize]);
                    seen[walks.node[i] as usize] += 1;
                }
            }
            let from = steps_from(&rows, direction, weighted, masked);
            let off = distance(&counts, &from, p, q);
            let case = format!("{direction:?} {weighted} {masked} {layout} {p} {q}");
            assert!(off.abs() < 4.5, "{case}: {off} standard deviations off");
            // The test tells: the same walks are far from those of no bias.
            let unbiased = distance(&counts, &from, 1.0, 1.0);
            assert!(unbiased > 20.0, "{case}: only {unbiased} from unbiased");
        });
}
