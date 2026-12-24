//! Random walks over the CSR — the stochastic member of the frontier family.
//!
//! For each start node, `walks_per_node` independent walks each take up to `steps`
//! hops, by default choosing a uniform-random out-neighbour at every step
//! ([`WalkOptions`] and a weight per edge change how, URSA-195). The output is a
//! flat `(walk_id, step, node)` triple stream, ready to feed node2vec-style
//! embedding pipelines. A walk that reaches a node with no out-neighbour stops
//! early (its last emitted step is a dead end).
//!
//! Determinism (spec §Determinism): each walk draws from a stream of its own,
//! the ChaCha stream numbered by its `walk_id` under the one seed, so a given
//! `seed` reproduces the exact same walks on any machine and any thread count,
//! and the walks are taken in parallel (URSA-44). `seed = None` uses a fixed
//! default, so an unseeded run is reproducible too.
//!
//! A step in proportion to the weights reads each node's running total of them
//! (built once per call) by binary search. node2vec's second-order bias is
//! rejection sampling: a step drawn as if there were no bias is kept with
//! probability in proportion to its bias, so no table per edge is needed. A
//! step refused [`TRIES`] times is drawn from the node's exact distribution
//! instead, which leaves the distribution as it is and bounds the time.

use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha8Rng;

use super::rng::DEFAULT_SEED;
use crate::parallel::*;
use crate::topology::{each_node, Adjacency, Direction, EdgeMask, Topology};

/// A flat column-oriented walk table; the three vectors are row-aligned. `node`
/// holds dense `u32` indices — translation to user ids happens at the Arrow
/// boundary in `ursa-engine`.
pub struct Walks {
    pub walk_id: Vec<i64>,
    pub step: Vec<i64>,
    pub node: Vec<u32>,
}

/// Generate random walks (following out-edges) from each start node. Out-of-range
/// start ids are skipped. `walk_id` numbers the walks `0..` in generation order
/// (all `walks_per_node` walks of the first start, then the next start, …).
pub fn random_walk(
    topo: &Topology,
    starts: &[u32],
    steps: u32,
    walks_per_node: u32,
    seed: Option<u64>,
) -> Walks {
    random_walk_masked(topo, None, starts, steps, walks_per_node, seed)
}

/// [`random_walk`] over the subgraph view `mask` (`None`: the whole graph): each
/// step picks uniformly among the kept out-edges, and a node with none is a dead
/// end.
pub fn random_walk_masked(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    starts: &[u32],
    steps: u32,
    walks_per_node: u32,
    seed: Option<u64>,
) -> Walks {
    let options = WalkOptions::default();
    random_walk_with(
        topo,
        mask,
        None,
        starts,
        steps,
        walks_per_node,
        seed,
        options,
    )
}

/// How a walk steps; the default is [`random_walk`]'s, a uniform choice among
/// the out-edges.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WalkOptions {
    /// The edges a walk steps along: out-edges, in-edges, or both. With `Both`
    /// every edge row can be taken from either end, so two nodes joined each
    /// way are joined by two rows, and a self-loop counts twice at its node.
    pub direction: Direction,
    /// node2vec's p, above 0: stepping back to the previous node weighs `1/p`.
    pub return_factor: f64,
    /// node2vec's q, above 0: stepping to a node that is neither the previous
    /// one nor a neighbour of it (one it has an edge to, read in `direction`)
    /// weighs `1/q`.
    pub in_out_factor: f64,
    /// The probability, in `[0, 1)`, that a step jumps back to the walk's
    /// start instead of following an edge. The step after a jump has no
    /// previous node.
    pub restart: f64,
}

impl Default for WalkOptions {
    fn default() -> Self {
        WalkOptions {
            direction: Direction::Out,
            return_factor: 1.0,
            in_out_factor: 1.0,
            restart: 0.0,
        }
    }
}

/// How many steps drawn without the second-order bias may be refused before
/// one is drawn from the exact distribution, which reads every neighbour.
const TRIES: usize = 32;

/// The second-order bias of a step, by where it leads: each relative to the
/// largest of the three, so a probability of keeping the step.
#[derive(Clone, Copy)]
struct Bias {
    back: f64,
    near: f64,
    far: f64,
}

impl Bias {
    /// `None` for a first-order walk.
    fn of(p: f64, q: f64) -> Option<Bias> {
        let least = p.min(q).min(1.0);
        (p != 1.0 || q != 1.0).then_some(Bias {
            back: least / p,
            near: least,
            far: least / q,
        })
    }
}

/// One adjacency a walk steps along.
struct Side<'a> {
    adj: &'a Adjacency,
    /// Per slot, the total weight of its node's slots up to and including it.
    running: Option<Vec<f64>>,
    /// The same neighbours in ascending order, if they were sorted for this
    /// call.
    sorted: Option<Adjacency>,
}

impl<'a> Side<'a> {
    fn new(adj: &'a Adjacency, weights: Option<&[f64]>, sort: bool) -> Side<'a> {
        Side {
            adj,
            running: weights.map(|w| running_totals(adj, w)),
            sorted: (sort && !adj.is_packed()).then(|| adj.sorted_targets()),
        }
    }

    /// The nodes one step from `u`, along the edges `mask` keeps.
    #[inline(always)]
    fn neighbors<'b>(
        &'b self,
        u: u32,
        mask: Option<&EdgeMask>,
        buf: &'b mut Vec<u32>,
    ) -> &'b [u32] {
        let Some(m) = mask else {
            return self.adj.neighbors_in(u, buf);
        };
        buf.clear();
        self.adj.for_each_neighbor_row(u, |v, e| {
            if m.keep(e) {
                buf.push(v);
            }
        });
        buf
    }

    /// Whether [`Self::reached`] is in ascending order.
    fn is_sorted(&self) -> bool {
        self.sorted.is_some() || self.adj.is_packed()
    }

    /// The nodes one step from `u`, to look others up in.
    fn reached<'b>(&'b self, u: u32, buf: &'b mut Vec<u32>) -> &'b [u32] {
        self.sorted
            .as_ref()
            .unwrap_or(self.adj)
            .neighbors_in(u, buf)
    }

    /// The running totals of `u`'s slots.
    fn totals(&self, u: u32) -> &[f64] {
        let (s, e) = (
            self.adj.offsets[u as usize],
            self.adj.offsets[u as usize + 1],
        );
        self.running
            .as_ref()
            .map_or(&[], |r| &r[s as usize..e as usize])
    }
}

/// Per slot of `adj`, the total weight of its node's slots up to and including
/// it. Weights so large that a node's total could overflow are scaled down
/// together.
fn running_totals(adj: &Adjacency, weights: &[f64]) -> Vec<f64> {
    let max = weights.iter().copied().fold(0.0, f64::max);
    let scale = match (max * 2.0 * weights.len() as f64).is_finite() {
        true => 1.0,
        false => 1.0 / max,
    };
    // Built before the loop, not inside a worker.
    let rows = &adj.edge_ids[..];
    let mut running = vec![0.0f64; adj.n_slots()];
    let addr = running.as_mut_ptr() as usize;
    each_node(
        &adj.offsets,
        || (),
        |_, u| {
            let mut total = 0.0;
            for k in adj.offsets[u] as usize..adj.offsets[u + 1] as usize {
                total += weights[rows[k] as usize] * scale;
                // SAFETY: node `u`'s slots are its own, inside `running`,
                // which outlives the pass.
                unsafe { *(addr as *mut f64).add(k) = total };
            }
        },
    );
    running
}

/// The slot a draw `x` in `[0, total)` lands on, given a node's running totals:
/// never one of weight 0. The total must be above 0.
fn slot_at(running: &[f64], x: f64) -> usize {
    let k = running.partition_point(|&t| t <= x);
    if k < running.len() {
        return k;
    }
    // Rounding took `x` to the total: the last slot with a weight.
    let total = running[running.len() - 1];
    running.partition_point(|&t| t < total)
}

/// The steps a walk can take from one node: its neighbours, a list per
/// [`Side`] (the second empty for one side), and their running totals if the
/// walk is weighted.
struct Choices<'a> {
    nodes: [&'a [u32]; 2],
    running: Option<[&'a [f64]; 2]>,
}

impl Choices<'_> {
    /// One step, by weight; `None` at a dead end.
    fn draw(&self, rng: &mut ChaCha8Rng) -> Option<u32> {
        let [a, b] = self.nodes;
        let Some([ra, rb]) = self.running else {
            let n = a.len() + b.len();
            if n == 0 {
                return None;
            }
            // Sampled as a u64, not a usize: `gen_range` over usize draws
            // 64 bits on 64-bit targets and 32 on wasm32, so the same seed
            // would walk differently in the browser.
            let k = rng.gen_range(0..n as u64) as usize;
            return Some(if k < a.len() { a[k] } else { b[k - a.len()] });
        };
        let total = |r: &[f64]| r.last().copied().unwrap_or(0.0);
        let (ta, tb) = (total(ra), total(rb));
        if ta + tb <= 0.0 {
            return None;
        }
        let x = rng.gen::<f64>() * (ta + tb);
        Some(if x < ta || tb == 0.0 {
            a[slot_at(ra, x)]
        } else {
            b[slot_at(rb, x - ta)]
        })
    }

    /// One step, by weight times `bias`, a number in `[0, 1]` that is at least
    /// `least`; `None` at a dead end.
    fn draw_biased(
        &self,
        rng: &mut ChaCha8Rng,
        least: f64,
        bias: impl Fn(u32) -> f64,
    ) -> Option<u32> {
        for _ in 0..TRIES {
            let v = self.draw(rng)?;
            let x = rng.gen::<f64>();
            // Below the least bias, no need to look up which it is.
            if x < least || x < bias(v) {
                return Some(v);
            }
        }
        let [a, b] = self.nodes;
        let mut running = Vec::with_capacity(a.len() + b.len());
        let mut total = 0.0;
        for (side, nodes) in self.nodes.iter().enumerate() {
            let mut before = 0.0;
            for (k, &v) in nodes.iter().enumerate() {
                let weight = self.running.map_or(1.0, |r| {
                    let upto = r[side][k];
                    upto - std::mem::replace(&mut before, upto)
                });
                if weight > 0.0 {
                    total += weight * bias(v);
                }
                running.push(total);
            }
        }
        if total <= 0.0 {
            // Every step's bias is too small for a float beside the largest,
            // which only steps of one kind can have: they weigh the same.
            return self.draw(rng);
        }
        let k = slot_at(&running, rng.gen::<f64>() * total);
        Some(if k < a.len() { a[k] } else { b[k - a.len()] })
    }
}

/// A worker's buffers, for the neighbours that have to be gathered.
#[derive(Default)]
struct Scratch {
    here: [Vec<u32>; 2],
    before: [Vec<u32>; 2],
}

/// [`random_walk_masked`], stepping as `options` says, and with `weights` (one
/// finite, non-negative number per edge row) in proportion to them: parallel
/// rows add up, an edge of weight 0 is never taken, and a node whose edges all
/// weigh 0 is a dead end. An edge of weight 0 still makes its ends neighbours
/// for `in_out_factor`.
///
/// A restart is a step like any other, whose node is the walk's start. It is
/// drawn before an edge is, so a walk at a dead end stops there unless that
/// step restarts.
#[allow(clippy::too_many_arguments)]
pub fn random_walk_with(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    weights: Option<&[f64]>,
    starts: &[u32],
    steps: u32,
    walks_per_node: u32,
    seed: Option<u64>,
    options: WalkOptions,
) -> Walks {
    let bias = Bias::of(options.return_factor, options.in_out_factor);
    // Weights and neighbour lookups are read from the kept edges alone; a
    // plain walk tests the mask as it goes, with nothing to build.
    if let Some(m) = mask.filter(|_| weights.is_some() || bias.is_some()) {
        let kept = topo.kept_edges(m);
        let weights = weights.map(|w| kept.gather(w));
        return random_walk_with(
            &kept.topology,
            None,
            weights.as_deref(),
            starts,
            steps,
            walks_per_node,
            seed,
            options,
        );
    }
    let n = topo.n_nodes();
    let seed = seed.unwrap_or(DEFAULT_SEED);
    let starts: Vec<u32> = starts
        .iter()
        .copied()
        .filter(|&s| (s as usize) < n)
        .collect();
    let per_start = walks_per_node as usize;
    let walks = starts.len() * per_start;
    // Looking a node up among another's neighbours is a binary search once
    // they are sorted, which reads every edge: worth it for as many steps as
    // there are nodes, while a few walks on a large graph read the lists as
    // they are.
    let sort = bias.is_some() && walks.saturating_mul(steps as usize) >= n;
    let side = |adj| Side::new(adj, weights, sort);
    let sides: Vec<Side> = match options.direction {
        Direction::Out => vec![side(topo.out())],
        Direction::In => vec![side(topo.incoming())],
        Direction::Both => vec![side(topo.out()), side(topo.incoming())],
    };
    // A masked walk reads edge rows: build them before the loop, not inside
    // a worker.
    if mask.is_some() {
        for s in &sides {
            let _ = &s.adj.edge_ids[..];
        }
    }

    let (first, second) = (&sides[0], sides.get(1));

    // The nodes of walk `id`, its start first, appended to `nodes`.
    let walk = |id: usize, nodes: &mut Vec<u32>, scratch: &mut Scratch| {
        let mut rng = ChaCha8Rng::seed_from_u64(seed);
        rng.set_stream(id as u64);
        let start = starts[id / per_start];
        let mut cur = start;
        let mut previous = None;
        nodes.push(cur);
        for _ in 0..steps {
            if options.restart > 0.0 && rng.gen::<f64>() < options.restart {
                (cur, previous) = (start, None);
                nodes.push(cur);
                continue;
            }
            // Any edge at all, as likely as another: the neighbours are counted,
            // which takes no decode of a compressed segment, and only the pick
            // is decoded up to.
            if mask.is_none() && weights.is_none() && (bias.is_none() || previous.is_none()) {
                let a = first.adj.degree(cur) as u64;
                let b = second.map_or(0, |s| s.adj.degree(cur) as u64);
                if a + b == 0 {
                    break; // dead end — the walk stops here
                }
                let k = rng.gen_range(0..a + b);
                let next = match second {
                    Some(s) if k >= a => s.adj.nth_neighbor(cur, (k - a) as usize),
                    _ => first.adj.nth_neighbor(cur, k as usize),
                };
                previous = Some(cur);
                cur = next.expect("a slot of the segment");
                nodes.push(cur);
                continue;
            }
            let [here, there] = &mut scratch.here;
            let choices = Choices {
                nodes: [
                    first.neighbors(cur, mask, here),
                    second.map_or(&[], |s| s.neighbors(cur, mask, there)),
                ],
                running: weights
                    .map(|_| [first.totals(cur), second.map_or(&[][..], |s| s.totals(cur))]),
            };
            let next = match (bias, previous) {
                (Some(b), Some(t)) => {
                    let mut near: [&[u32]; 2] = [&[]; 2];
                    for (i, (s, buf)) in sides.iter().zip(&mut scratch.before).enumerate() {
                        near[i] = s.reached(t, buf);
                    }
                    let is_near = |v: u32| {
                        sides.iter().zip(near).any(|(s, list)| match s.is_sorted() {
                            true => list.binary_search(&v).is_ok(),
                            false => list.contains(&v),
                        })
                    };
                    let least = b.back.min(b.near).min(b.far);
                    choices.draw_biased(&mut rng, least, |v| {
                        if v == t {
                            b.back
                        } else if is_near(v) {
                            b.near
                        } else {
                            b.far
                        }
                    })
                }
                _ => choices.draw(&mut rng),
            };
            let Some(next) = next else {
                break; // dead end — the walk stops here
            };
            previous = Some(cur);
            cur = next;
            nodes.push(cur);
        }
    };

    // Runs of consecutive walks, each run one task: its walks' nodes end to
    // end, and each walk's length. The runs are joined in order, so the rows
    // are those of taking the walks one after another.
    let runs: Vec<(Vec<u32>, Vec<u32>)> = (0..walks.div_ceil(WALKS_PER_TASK))
        .into_par_iter()
        .map(|r| {
            let lo = r * WALKS_PER_TASK;
            let hi = (lo + WALKS_PER_TASK).min(walks);
            let mut nodes = Vec::with_capacity((hi - lo) * (steps as usize + 1));
            let mut lens = Vec::with_capacity(hi - lo);
            let mut scratch = Scratch::default();
            for id in lo..hi {
                let before = nodes.len();
                walk(id, &mut nodes, &mut scratch);
                lens.push((nodes.len() - before) as u32);
            }
            (nodes, lens)
        })
        .collect();

    let rows = runs.iter().map(|(nodes, _)| nodes.len()).sum();
    let mut walk_id = Vec::with_capacity(rows);
    let mut step_col = Vec::with_capacity(rows);
    let mut node_col = Vec::with_capacity(rows);
    let mut id = 0i64;
    for (nodes, lens) in runs {
        for len in lens {
            walk_id.extend(std::iter::repeat_n(id, len as usize));
            step_col.extend(0..i64::from(len));
            id += 1;
        }
        node_col.extend_from_slice(&nodes);
    }

    Walks {
        walk_id,
        step: step_col,
        node: node_col,
    }
}

/// How many consecutive walks one task takes. A constant: the walks do not
/// depend on it (each has its own stream), only how the work is shared.
const WALKS_PER_TASK: usize = 256;

#[cfg(test)]
mod tests {
    use super::*;

    /// 0 -> 1 -> 2 -> 3 (a directed line, one choice at each step).
    fn line() -> Topology {
        Topology::build(4, vec![0, 1, 2], vec![1, 2, 3])
    }

    #[test]
    fn walk_follows_the_only_path() {
        // From 0, the single out-edge at each step forces the walk 0,1,2,3.
        let w = random_walk(&line(), &[0], 3, 1, Some(42));
        assert_eq!(w.walk_id, vec![0, 0, 0, 0]);
        assert_eq!(w.step, vec![0, 1, 2, 3]);
        assert_eq!(w.node, vec![0, 1, 2, 3]);
    }

    #[test]
    fn walk_stops_at_a_dead_end() {
        // Node 3 has no out-edges; a walk starting at 2 goes 2,3 then stops even
        // though 5 steps were requested.
        let w = random_walk(&line(), &[2], 5, 1, Some(1));
        assert_eq!(w.node, vec![2, 3]);
        assert_eq!(w.step, vec![0, 1]);
    }

    #[test]
    fn multiple_walks_per_node_get_distinct_ids() {
        let w = random_walk(&line(), &[0], 2, 3, Some(7));
        // Three walks, each 3 rows (steps 0,1,2): ids 0,0,0,1,1,1,2,2,2.
        assert_eq!(w.walk_id, vec![0, 0, 0, 1, 1, 1, 2, 2, 2]);
    }

    #[test]
    fn deterministic_given_a_seed() {
        // A branching graph so the RNG actually chooses: 0 -> {1,2,3}.
        let t = Topology::build(4, vec![0, 0, 0], vec![1, 2, 3]);
        let a = random_walk(&t, &[0], 1, 10, Some(99));
        let b = random_walk(&t, &[0], 1, 10, Some(99));
        assert_eq!(a.node, b.node);
    }

    /// Each walk has its own stream: a walk is the same whatever walks are
    /// taken with it, so many starts give the walks each start gives alone
    /// under the walk ids it has there, and a pool of any size gives the
    /// same rows.
    #[test]
    fn walks_have_their_own_streams_on_any_thread_count() {
        // A ring with chords: every node has three out-neighbours.
        let n = 500u32;
        let (src, dst): (Vec<u32>, Vec<u32>) = (0..n)
            .flat_map(|u| {
                [
                    (u, (u + 1) % n),
                    (u, (u * 7 + 3) % n),
                    (u, (u * 13 + 5) % n),
                ]
            })
            .unzip();
        let t = Topology::build(n as usize, src, dst);
        let starts: Vec<u32> = (0..n).collect();
        let all = random_walk(&t, &starts, 6, 3, Some(11));
        assert_eq!(all.node.len(), n as usize * 3 * 7);
        // The same rows from pools of one and of five threads.
        for threads in [1, 5] {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap();
            let again = pool.install(|| random_walk(&t, &starts, 6, 3, Some(11)));
            assert_eq!(again.node, all.node, "{threads} threads");
            assert_eq!(again.walk_id, all.walk_id);
            assert_eq!(again.step, all.step);
        }
        // So with every option, whether the neighbours looked up are sorted
        // first (many steps) or read as they are (few).
        let weights: Vec<f64> = (0..t.n_edges()).map(|e| (e % 4) as f64).collect();
        let options = WalkOptions {
            direction: Direction::Both,
            return_factor: 0.5,
            in_out_factor: 2.0,
            restart: 0.1,
        };
        for starts in [&starts[..], &starts[..3]] {
            let run = |threads| {
                let pool = rayon::ThreadPoolBuilder::new().num_threads(threads);
                let w = Some(&weights[..]);
                let walks = || random_walk_with(&t, None, w, starts, 6, 3, Some(11), options);
                pool.build().unwrap().install(walks).node
            };
            assert_eq!(run(1), run(4));
        }
        // Walk ids and steps count up as the walks are listed.
        assert!(all
            .walk_id
            .chunks(7)
            .enumerate()
            .all(|(i, c)| c == [i as i64; 7]));
        assert!(all.step.chunks(7).all(|c| c == [0, 1, 2, 3, 4, 5, 6]));
        // Another seed walks differently; not every walk of a start is the same.
        assert_ne!(random_walk(&t, &starts, 6, 3, Some(12)).node, all.node);
        assert_ne!(all.node[..7], all.node[7..14]);
    }

    #[test]
    fn out_of_range_start_is_skipped() {
        let w = random_walk(&line(), &[99], 3, 1, None);
        assert!(w.node.is_empty());
    }

    #[test]
    fn masked_walks_skip_dropped_edges() {
        // 0 -> {1, 2, 3}; keep only 0->3, so every first step lands on 3.
        let t = Topology::build(4, vec![0, 0, 0], vec![1, 2, 3]);
        let m = EdgeMask::from_bools(&[false, false, true]);
        let w = random_walk_masked(&t, Some(&m), &[0], 2, 5, Some(3));
        assert!(w
            .node
            .iter()
            .enumerate()
            .all(|(i, &v)| w.step[i] != 1 || v == 3));
        // With no kept out-edge the start is a dead end.
        let none = EdgeMask::from_bools(&[false, false, false]);
        assert_eq!(
            random_walk_masked(&t, Some(&none), &[0], 2, 1, None).node,
            vec![0]
        );
    }

    /// The share of walks from 0 through 1 whose second step is each node, with
    /// the options and thread count free to vary.
    fn second_steps(t: &Topology, weights: Option<&[f64]>, options: WalkOptions) -> Vec<f64> {
        let walks = 40_000;
        let w = random_walk_with(t, None, weights, &[0], 2, walks, Some(5), options);
        let mut count = vec![0.0; t.n_nodes()];
        let mut total = 0.0;
        for walk in w.node.chunks(3).filter(|c| c[1] == 1) {
            count[walk[2] as usize] += 1.0;
            total += 1.0;
        }
        assert!(total > 10_000.0);
        count.into_iter().map(|c| c / total).collect()
    }

    /// Both ways to draw a biased step, by refusal and exactly, over sorted
    /// segments, unsorted ones and compressed ones, against the shares
    /// computed by hand.
    #[test]
    fn second_order_steps_have_node2vecs_probabilities() {
        // From 0 to 1, whose edges lead back to 0, to 2 (0's neighbour) and to
        // 3 and 4 (not). Rows out of order, so segments are not sorted.
        let (src, dst) = (
            vec![0, 0, 1, 1, 1, 1, 2, 3, 4],
            vec![2, 1, 4, 0, 3, 2, 0, 0, 0],
        );
        let weights = [1.0, 9.0, 2.0, 1.0, 0.0, 3.0, 1.0, 1.0, 1.0];
        let plain = Topology::build(5, src.clone(), dst.clone());
        let packed = Topology::build(5, src, dst).compressed(None);
        for (p, q) in [
            (0.25, 4.0),
            (4.0, 0.25),
            (1.0, 2.0),
            (1e-4, 1.0),
            (1e6, 1e6),
        ] {
            let options = WalkOptions {
                return_factor: p,
                in_out_factor: q,
                ..Default::default()
            };
            for (w, raw) in [
                (None, [1.0 / p, 0.0, 1.0, 1.0 / q, 1.0 / q]),
                (Some(&weights[..]), [1.0 / p, 0.0, 3.0, 0.0, 2.0 / q]),
            ] {
                let total: f64 = raw.iter().sum();
                for t in [&plain, &packed] {
                    let got = second_steps(t, w, options);
                    for (g, r) in got.iter().zip(raw) {
                        assert!((g - r / total).abs() < 0.015, "p {p} q {q}: {got:?}");
                    }
                }
            }
        }
    }

    /// A step whose only choice is all but forbidden is still taken, and soon.
    #[test]
    fn the_only_way_is_taken_whatever_its_bias() {
        let t = Topology::build(2, vec![0], vec![1]);
        for p in [1e9, 1e300, f64::MAX] {
            let options = WalkOptions {
                direction: Direction::Both,
                return_factor: p,
                in_out_factor: f64::MIN_POSITIVE,
                ..Default::default()
            };
            let w = random_walk_with(&t, None, None, &[0], 4, 1, None, options);
            assert_eq!(w.node, vec![0, 1, 0, 1, 0]);
        }
    }

    #[test]
    fn huge_and_zero_weights() {
        // Two weights whose sum overflows, and one of 0, never taken.
        let t = Topology::build(4, vec![0, 0, 0], vec![1, 2, 3]);
        let step = |w: &[f64]| {
            let w = random_walk_with(&t, None, Some(w), &[0], 1, 1000, None, Default::default());
            let hits = |v| w.node.iter().filter(|&&x| x == v).count();
            [hits(1), hits(2), hits(3)]
        };
        let [a, b, c] = step(&[f64::MAX, 0.0, f64::MAX]);
        assert!(a > 400 && b == 0 && c > 400, "{a} {b} {c}");
        assert_eq!(step(&[0.0, 5e-324, 0.0]), [0, 1000, 0]);
        assert_eq!(step(&[0.0; 3]), [0; 3]);
    }

    /// A mask is the graph without its edges, for every option: the same walks
    /// along out-edges, and along in-edges, whose order in a node's list is
    /// another, walks of the edges kept.
    #[test]
    fn masked_walks_are_walks_of_the_kept_graph() {
        let n = 60u32;
        let (src, dst): (Vec<u32>, Vec<u32>) = (0..n * 6)
            .map(|i| (i * 7919 % n, (i * i + 13 * i + i / 7) % n))
            .unzip();
        let weights: Vec<f64> = (0..src.len()).map(|i| (i % 5) as f64).collect();
        let keep: Vec<bool> = (0..src.len()).map(|i| i % 3 != 0).collect();
        let only = |v: &[u32]| -> Vec<u32> {
            let kept = v.iter().zip(&keep).filter(|(_, k)| **k);
            kept.map(|(x, _)| *x).collect()
        };
        let kept_weights: Vec<f64> = weights
            .iter()
            .zip(&keep)
            .filter(|(_, k)| **k)
            .map(|(w, _)| *w)
            .collect();
        // The steps that can be taken, by whether a weight of 0 rules one out.
        let rows = src.iter().zip(&dst).zip(keep.iter().zip(&weights));
        let steps: Vec<(u32, u32, bool)> = rows
            .filter(|(_, (k, _))| **k)
            .map(|((s, d), (_, w))| (*s, *d, *w > 0.0))
            .collect();
        let part = Topology::build(n as usize, only(&src), only(&dst));
        let whole = Topology::build(n as usize, src, dst);
        let mask = EdgeMask::from_bools(&keep);
        let starts: Vec<u32> = (0..n).collect();
        for direction in [Direction::Out, Direction::In, Direction::Both] {
            for (p, weighted) in [(1.0, false), (1.0, true), (0.5, false), (0.5, true)] {
                let options = WalkOptions {
                    direction,
                    return_factor: p,
                    in_out_factor: 1.0,
                    restart: 0.1,
                };
                let run = |t, m, w| random_walk_with(t, m, w, &starts, 9, 3, None, options);
                let walks = run(&whole, Some(&mask), weighted.then_some(&weights[..]));
                if direction == Direction::Out {
                    let kept = run(&part, None, weighted.then_some(&kept_weights[..]));
                    assert_eq!(walks.node, kept.node, "{p} {weighted}");
                }
                for i in (1..walks.node.len()).filter(|&i| walks.step[i] > 0) {
                    let (a, b) = (walks.node[i - 1], walks.node[i]);
                    let start = walks.node[i - walks.step[i] as usize];
                    let along = |a, b| {
                        let can = |s: &&(u32, u32, bool)| (s.0, s.1) == (a, b);
                        steps.iter().filter(can).any(|s| s.2 || !weighted)
                    };
                    let ok = match direction {
                        Direction::Out => along(a, b),
                        Direction::In => along(b, a),
                        Direction::Both => along(a, b) || along(b, a),
                    };
                    assert!(ok || b == start, "{direction:?} {p} {weighted}: {a} to {b}");
                }
            }
        }
    }
}
