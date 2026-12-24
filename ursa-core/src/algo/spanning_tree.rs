//! Minimum and maximum spanning trees: Kruskal's algorithm (1956) over the
//! edge rows, read as undirected.
//!
//! The rows are taken lightest first (heaviest first for the maximum), and
//! each is kept if its two ends are not joined yet, which a union-find over
//! the nodes answers. What is kept is a tree per connected component, so on a
//! graph in several pieces it is a spanning forest: `n - c` edges for `n`
//! nodes in `c` components, an isolated node being a component of its own.
//!
//! Every row is an edge of its own, whichever way it runs, as in
//! `nx.MultiGraph(rows)`: of several rows joining two nodes the first one
//! taken joins them and the rest find them joined, so the lightest is the
//! only one that can be kept (the heaviest, for the maximum). A self-loop's
//! ends are joined from the start, so it never is.
//!
//! **Determinism.** Rows of equal weight are taken in edge order, for the
//! maximum too, so the order is total and the tree is one tree however the
//! sort is shared between threads. Without weights every row ties, and the
//! rows are read in edge order with no sort. `-0.0` ties with `0.0`, and a
//! NaN weight comes last either way: such a row is kept only where nothing
//! else joins its ends.
//!
//! **Most rows are never sorted** (filter-Kruskal: Osipov, Sanders and
//! Singler, *The filter-Kruskal minimum spanning tree algorithm*, ALENEX
//! 2009). The rows are taken in batches, the lightest [`FIRST_BATCH`] per
//! node and then each [`GROWTH`] times the last, cut at weights read off a
//! sample. A row whose ends the batches before it have joined is on no tree,
//! which takes one look at each end's root, so it is left out before its
//! batch is sorted; after the first batches those are nearly all. Finding a
//! batch and sorting it are parallel; joining what is left of it is serial,
//! and stops at the last edge a tree over every node could need. The order
//! rows are joined in is the one above, so the batches do not show.

use crate::blocks::{block_count, Blocks};
use crate::topology::{EdgeMask, Topology};

/// The rows per node of the first batch.
const FIRST_BATCH: usize = 2;
/// How many times larger each batch is than the one before.
const GROWTH: usize = 3;
/// The rows sampled for the weights that cut the batches.
const SAMPLE: usize = if cfg!(test) { 64 } else { 1 << 14 };

/// Which spanning tree [`spanning_tree`] finds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Objective {
    /// The tree of least total weight.
    Min,
    /// The tree of greatest total weight.
    Max,
}

/// The place of weight `w` in the order rows are taken: ascending for `Min`,
/// descending for `Max`, NaN last in both.
fn rank(w: f64, objective: Objective) -> u64 {
    if w.is_nan() {
        return u64::MAX;
    }
    // Adding 0.0 turns -0.0 into 0.0. The bits of a float order as it does
    // once a negative one is inverted and a positive one has its sign set.
    let bits = (w + 0.0).to_bits();
    let ascending = match bits >> 63 {
        1 => !bits,
        _ => bits | 1 << 63,
    };
    match objective {
        Objective::Min => ascending,
        Objective::Max => !ascending,
    }
}

/// Which nodes the edges kept so far join.
struct Sets {
    parent: Vec<u32>,
    size: Vec<u32>,
}

impl Sets {
    fn new(n: usize) -> Sets {
        Sets {
            parent: (0..n as u32).collect(),
            size: vec![1; n],
        }
    }

    /// The root of `v`'s set, halving the path to it.
    fn find(&mut self, mut v: u32) -> u32 {
        let parent = &mut self.parent;
        while parent[v as usize] != v {
            let up = parent[parent[v as usize] as usize];
            parent[v as usize] = up;
            v = up;
        }
        v
    }

    /// Joins the sets of `a` and `b`; whether they were two.
    fn join(&mut self, a: u32, b: u32) -> bool {
        let (a, b) = (self.find(a), self.find(b));
        if a == b {
            return false;
        }
        let (small, large) = match self.size[a as usize] < self.size[b as usize] {
            true => (a, b),
            false => (b, a),
        };
        self.parent[small as usize] = large;
        self.size[large as usize] += self.size[small as usize];
        true
    }

    /// Every node's root, one read away until the next join.
    fn roots(&mut self) -> &[u32] {
        for v in 0..self.parent.len() as u32 {
            self.parent[v as usize] = self.find(v);
        }
        &self.parent
    }
}

/// What `f` gives for the rows `rows`, without the `None`s, in their order.
fn gather<T: Send>(
    rows: std::ops::Range<usize>,
    f: impl Fn(u32) -> Option<T> + Sync + Send,
) -> Vec<T> {
    let (from, count) = (rows.start, rows.len());
    let blocks = Blocks::with_count(count, block_count(count), |_| 0);
    let mut parts = blocks.map(|r| {
        // Room for them all: what is not filled is never touched.
        let mut part = Vec::with_capacity(r.len());
        part.extend(r.filter_map(|i| f((from + i) as u32)));
        part
    });
    if parts.len() == 1 {
        return parts.pop().expect("one part");
    }
    let mut all = Vec::with_capacity(parts.iter().map(Vec::len).sum());
    parts.into_iter().for_each(|part| all.extend(part));
    all
}

/// The edges of the minimum (or maximum) spanning tree of `topo` over the
/// rows `mask` keeps, ascending by edge, with their weights; a tree per
/// connected component (see the module docs). `weights` has one entry per
/// edge row; `None` takes the rows in edge order, each weighing 1.
///
/// # Panics
///
/// If `weights` is not one per edge row.
pub fn spanning_tree(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    objective: Objective,
) -> super::EdgeScores {
    let (n, m) = (topo.n_nodes(), topo.n_edges());
    let (src, dst) = topo.out().row_ends();
    let ends = |e: u32| (src[e as usize], dst[e as usize]);
    let open = |e: u32| {
        let (a, b) = ends(e);
        a != b && mask.is_none_or(|k| k.keep(e))
    };

    let most = n.saturating_sub(1);
    let mut sets = Sets::new(n);
    let mut edge: Vec<u32> = Vec::new();
    let mut size = (FIRST_BATCH * n).max(1);
    match weights {
        // In edge order: a batch is a range of rows.
        None => {
            let mut from = 0;
            while from < m && edge.len() < most {
                let to = from.saturating_add(size).min(m);
                let roots = sets.roots();
                let batch = gather(from..to, |e| {
                    let (a, b) = ends(e);
                    (roots[a as usize] != roots[b as usize] && open(e)).then_some(e)
                });
                let joined = batch.into_iter().filter(|&e| {
                    let (a, b) = ends(e);
                    sets.join(a, b)
                });
                edge.extend(joined);
                (from, size) = (to, size.saturating_mul(GROWTH));
            }
        }
        Some(w) => {
            assert_eq!(w.len(), m, "one weight per edge row");
            let key = |e: u32| (rank(w[e as usize], objective), e);
            let mut sample: Vec<(u64, u32)> = (0..m as u32)
                .step_by((m / SAMPLE).max(1))
                .filter(|&e| open(e))
                .map(key)
                .collect();
            sample.sort_unstable();
            let rows = mask.map_or(m, |k| k.n_kept());
            let mut from = (0, 0);
            loop {
                // Where the batch ends: past every row, once it would hold
                // half of them.
                let to = (size < rows / 2)
                    .then(|| sample.get((size as u64 * sample.len() as u64 / rows as u64) as usize))
                    .flatten();
                let roots = sets.roots();
                let mut batch = gather(0..m, |e| {
                    let k = key(e);
                    if k < from || to.is_some_and(|&to| k >= to) {
                        return None;
                    }
                    let (a, b) = ends(e);
                    (roots[a as usize] != roots[b as usize] && open(e)).then_some(k)
                });
                sort(&mut batch);
                let left = most - edge.len();
                let joined = batch.into_iter().map(|(_, e)| e).filter(|&e| {
                    let (a, b) = ends(e);
                    sets.join(a, b)
                });
                edge.extend(joined.take(left));
                match to {
                    Some(&to) if edge.len() < most => from = to,
                    _ => break,
                }
                size = size.saturating_mul(1 + GROWTH);
            }
        }
    }
    edge.sort_unstable();
    super::EdgeScores {
        src: edge.iter().map(|&e| src[e as usize]).collect(),
        dst: edge.iter().map(|&e| dst[e as usize]).collect(),
        score: edge
            .iter()
            .map(|&e| weights.map_or(1.0, |w| w[e as usize]))
            .collect(),
        edge,
    }
}

/// Sort by weight, then edge. No two entries are equal, so an unstable sort
/// gives one order on any thread count.
fn sort(order: &mut [(u64, u32)]) {
    #[cfg(feature = "rayon")]
    {
        use crate::parallel::*;
        order.par_sort_unstable();
    }
    #[cfg(not(feature = "rayon"))]
    order.sort_unstable();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::algo::connected_components_weak;
    use crate::algo::linked::testing::next;
    use crate::topology::NodeOrder;
    use Objective::{Max, Min};

    fn topo(n: usize, rows: &[(u32, u32)]) -> Topology {
        let (src, dst) = rows.iter().copied().unzip();
        Topology::build(n, src, dst)
    }

    #[test]
    fn ranks_order_as_the_weights_do() {
        let ascending = [
            f64::NEG_INFINITY,
            -2.5,
            -1e-300,
            0.0,
            1e-300,
            1.0,
            f64::INFINITY,
        ];
        for pair in ascending.windows(2) {
            assert!(rank(pair[0], Min) < rank(pair[1], Min), "{pair:?}");
            assert!(rank(pair[0], Max) > rank(pair[1], Max), "{pair:?}");
        }
        for objective in [Min, Max] {
            assert_eq!(rank(-0.0, objective), rank(0.0, objective));
            assert!(ascending
                .iter()
                .all(|&w| rank(w, objective) < rank(f64::NAN, objective)));
        }
    }

    #[test]
    fn ties_go_to_the_first_row_and_self_loops_are_left_out() {
        // A triangle of equal weights, a lighter self-loop, then a pair
        // joined by three rows, one of them the other way.
        let t = topo(6, &[(0, 0), (1, 0), (1, 2), (2, 0), (3, 4), (4, 3), (3, 4)]);
        let w = [0.5, 2.0, 2.0, 2.0, 7.0, 3.0, 3.0];
        let min = spanning_tree(&t, Some(&w), None, Min);
        assert_eq!(min.edge, [1, 2, 5]);
        assert_eq!(
            (&min.src[..], &min.dst[..]),
            (&[1, 1, 4][..], &[0, 2, 3][..])
        );
        assert_eq!(min.score, [2.0, 2.0, 3.0]);
        let max = spanning_tree(&t, Some(&w), None, Max);
        assert_eq!(max.edge, [1, 2, 4]);
        // Without weights, the rows in edge order.
        let any = spanning_tree(&t, None, None, Min);
        assert_eq!((any.edge, any.score), (vec![1, 2, 4], vec![1.0; 3]));
        // A masked row is not there to choose.
        let mask = EdgeMask::from_bools(&[true, false, true, true, true, false, true]);
        assert_eq!(
            spanning_tree(&t, Some(&w), Some(&mask), Min).edge,
            [2, 3, 6]
        );
    }

    #[test]
    fn graphs_with_nothing_to_span() {
        for (n, rows) in [(0, &[][..]), (1, &[]), (3, &[]), (1, &[(0, 0)])] {
            let t = topo(n, rows);
            let w = vec![1.0; rows.len()];
            assert!(spanning_tree(&t, None, None, Min).edge.is_empty());
            assert!(spanning_tree(&t, Some(&w), None, Max).edge.is_empty());
        }
    }

    /// Prim's algorithm by the definition: grow each component's tree by the
    /// lightest (heaviest) edge leaving it. Returns the total weight.
    fn prim(n: usize, rows: &[(u32, u32)], w: &[f64], keep: &[bool], max: bool) -> f64 {
        let mut inside = vec![false; n];
        let mut total = 0.0;
        for start in 0..n {
            if inside[start] {
                continue;
            }
            // A component is spanned whole before the next start, so an edge
            // with one end inside leaves the tree being grown.
            inside[start] = true;
            loop {
                let leaving = (0..rows.len()).filter(|&e| {
                    keep[e] && inside[rows[e].0 as usize] != inside[rows[e].1 as usize]
                });
                let best = if max {
                    leaving.max_by(|&a, &b| w[a].total_cmp(&w[b]))
                } else {
                    leaving.min_by(|&a, &b| w[a].total_cmp(&w[b]))
                };
                let Some(e) = best else { break };
                inside[rows[e].0 as usize] = true;
                inside[rows[e].1 as usize] = true;
                total += w[e];
            }
        }
        total
    }

    /// On random multigraphs with many ties: Prim's total, `n - c` edges that
    /// span the components, and the same rows on every layout and thread
    /// count.
    #[test]
    fn matches_prim_on_random_graphs() {
        let mut st = 7u64;
        for case in 0..60 {
            let n = 1 + next(&mut st) as usize % 25;
            let m = next(&mut st) as usize % 60;
            let mut pick = |k: u64| next(&mut st) % k;
            let rows: Vec<(u32, u32)> = (0..m)
                .map(|_| (pick(n as u64) as u32, pick(n as u64) as u32))
                .collect();
            // Whole numbers, so the totals are exact in any order.
            let w: Vec<f64> = (0..m).map(|_| pick(6) as f64).collect();
            let keep: Vec<bool> = (0..m).map(|_| pick(4) != 0).collect();
            let all = vec![true; m];
            let mask = EdgeMask::from_bools(&keep);
            let t = topo(n, &rows);
            for (mask, keep) in [(None, &all), (Some(&mask), &keep)] {
                let mut labels = connected_components_weak(&t, mask);
                labels.sort_unstable();
                labels.dedup();
                for objective in [Min, Max] {
                    let got = spanning_tree(&t, Some(&w), mask, objective);
                    let want = prim(n, &rows, &w, keep, objective == Max);
                    assert_eq!(got.score.iter().sum::<f64>(), want, "case {case}");
                    assert_eq!(got.edge.len(), n - labels.len(), "case {case}");
                    assert!(got.edge.windows(2).all(|p| p[0] < p[1]));
                    let tree = got.src.iter().copied().zip(got.dst.iter().copied());
                    let tree = topo(n, &tree.collect::<Vec<_>>());
                    let mut spanned = connected_components_weak(&tree, None);
                    spanned.sort_unstable();
                    spanned.dedup();
                    assert_eq!(spanned, labels, "case {case}");
                    let (src, dst) = rows.iter().copied().unzip();
                    let other =
                        Topology::build_ordered(n, src, dst, NodeOrder::InDegree).compressed(None);
                    let relabelled = spanning_tree(&other, Some(&w), mask, objective);
                    assert_eq!(relabelled.edge, got.edge, "case {case}");
                }
            }
        }
    }

    /// Many batches leave out no row they should not: the tree is that of
    /// Kruskal's algorithm as it is written, whatever the density, the ties
    /// and the order of the weights.
    #[test]
    fn batches_do_not_show() {
        let mut st = 13u64;
        let n = 300u64;
        for (case, m) in [100, 900, 3_000, 20_000, 20_000, 20_000].iter().enumerate() {
            // The last nodes on few rows, so that some join late.
            let mut node = || {
                let r = next(&mut st);
                (match r % 50 {
                    0 => r / 50 % n,
                    _ => r / 50 % (n / 2),
                }) as u32
            };
            let rows: Vec<(u32, u32)> = (0..*m).map(|_| (node(), node())).collect();
            let w: Vec<f64> = (0..*m)
                .map(|e| match case {
                    // Heaviest last, all tied, and any order with ties.
                    3 => f64::from(e),
                    4 => 1.0,
                    _ => (next(&mut st) % 1000) as f64 - 500.0,
                })
                .collect();
            let keep: Vec<bool> = (0..*m).map(|_| !next(&mut st).is_multiple_of(4)).collect();
            let mask = EdgeMask::from_bools(&keep);
            let t = topo(n as usize, &rows);
            for objective in [Min, Max] {
                for mask in [None, Some(&mask)] {
                    for w in [None, Some(&w[..])] {
                        let mut order: Vec<(u64, u32)> = (0..*m as u32)
                            .filter(|&e| mask.is_none_or(|k| k.keep(e)))
                            .map(|e| (w.map_or(0, |w| rank(w[e as usize], objective)), e))
                            .collect();
                        order.sort_unstable();
                        let mut sets = Sets::new(n as usize);
                        let mut want: Vec<u32> = order
                            .into_iter()
                            .map(|(_, e)| e)
                            .filter(|&e| sets.join(rows[e as usize].0, rows[e as usize].1))
                            .collect();
                        want.sort_unstable();
                        assert_eq!(spanning_tree(&t, w, mask, objective).edge, want, "{case}");
                    }
                }
            }
        }
    }

    #[test]
    #[cfg(feature = "rayon")]
    fn the_same_tree_on_any_thread_count() {
        // Enough rows for the sort to be shared, with many ties.
        let mut st = 11u64;
        let (n, m) = (2_000u64, 50_000);
        let rows: Vec<(u32, u32)> = (0..m)
            .map(|_| ((next(&mut st) % n) as u32, (next(&mut st) % n) as u32))
            .collect();
        let w: Vec<f64> = (0..m).map(|_| (next(&mut st) % 10) as f64).collect();
        let t = topo(n as usize, &rows);
        for objective in [Min, Max] {
            let run = |threads| {
                rayon::ThreadPoolBuilder::new()
                    .num_threads(threads)
                    .build()
                    .unwrap()
                    .install(|| spanning_tree(&t, Some(&w), None, objective))
            };
            assert_eq!(run(1), run(4));
        }
    }
}
