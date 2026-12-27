//! Reaching centrality (Mones, Vicsek and Vicsek 2012): the share of the
//! other nodes each node reaches.
//!
//! **Over the condensation.** The nodes of a strong component reach the same
//! nodes, so the count is made between components ([`Condensation`]), which
//! have no cycle, repeated edges between two of them taken once. On most real
//! directed graphs one component holds a large share of the nodes and is
//! counted as one.
//!
//! **Through a pivot.** Every component that reaches the largest one reaches
//! all that it reaches. Those pairs are counted at once, and the searches
//! leave them out.
//!
//! **The other pairs** are counted by searching back from each component to
//! those that reach it, 512 searches at a time, one bit of a cache line each,
//! the passes in parallel. A pass goes through the components in reverse
//! topological order, so it reads each once, with every bit it will have. A
//! component adds up the nodes of the components whose bits come to it. Counts
//! are integers, so no order of the work changes them. The searches of a pass
//! start next to one another in that order, where they share the most of the
//! way: grouped by a component before them instead, they take up to six times
//! as long on an R-MAT graph.
//!
//! **Chains and trees.** A component with one other before it is looked for
//! along with that one ([`Search::plan`]), so a path or a tree takes one
//! search.
//!
//! **Cost.** A pass reads each of the edges left at most once, so the whole is
//! at worst the searches times those edges over 512:
//! next to nothing where one component dominates, and quadratic on a large
//! graph with few cycles and long paths, such as citations. No exact method is
//! known to be much better than quadratic. So, unless it is told what to do,
//! [`reaching_centrality`] estimates where that bound is above
//! [`REACHING_EXACT_WORK`]: it searches back from a sample of the nodes, and a
//! node's score is the share of the sample it reaches.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use super::closeness::ScratchPool;
use super::hierarchy::Condensation;
use crate::parallel::*;
use crate::topology::{Direction, EdgeMask, Topology};

/// Words of a pass, a bit per search: 512 searches to a cache line.
const WORDS: usize = 8;

/// The most work, in passes of 64 searches times the nodes and edges a pass can
/// read, that
/// [`reaching_centrality`] does to be exact when `sample` is not given.
pub const REACHING_EXACT_WORK: u64 = 1 << 36;

/// How many nodes it samples above that. A share estimated from so many has a
/// standard error of at most 0.5 / 64, under 0.8 percentage points.
pub const REACHING_SAMPLE: usize = 4096;

/// [`reaching_centrality`]'s result.
#[derive(Debug, Clone, PartialEq)]
pub struct Reaching {
    /// One per node, dense order.
    pub scores: Vec<f64>,
    /// The nodes looked for: every one when the scores are exact.
    pub targets: usize,
}

impl Reaching {
    /// Whether every node was looked for.
    pub fn is_exact(&self) -> bool {
        self.targets == self.scores.len()
    }

    /// The global reaching centrality: the sum, over the nodes, of how far
    /// each score is below the largest, over the number of other nodes. 1 for
    /// a star whose centre points at the rest, 0 where every node reaches as
    /// many. 0 with fewer than two nodes.
    pub fn global(&self) -> f64 {
        let most = self.scores.iter().copied().fold(0.0, f64::max);
        let below: f64 = self.scores.iter().map(|c| most - c).sum();
        match self.scores.len() {
            0 | 1 => 0.0,
            n => below / (n - 1) as f64,
        }
    }
}

/// The share of the other nodes that each node reaches along the edges `mask`
/// keeps (`Out`), or that reach it (`In`). Every node counts, isolated ones
/// too; a graph of one node scores it 0. Self-loops and parallel edges change
/// nothing.
///
/// `sample` is the share of the nodes to look for, evenly spaced in the
/// graph's node order, for an estimate: 1 is exact. `None` is exact unless
/// that could take more than [`REACHING_EXACT_WORK`], and otherwise a sample
/// of [`REACHING_SAMPLE`] nodes.
pub fn reaching_centrality(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    dir: Direction,
    sample: Option<f64>,
) -> Reaching {
    reaching_within(topo, mask, dir, sample, REACHING_EXACT_WORK)
}

fn reaching_within(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    dir: Direction,
    sample: Option<f64>,
    exact_work: u64,
) -> Reaching {
    assert_ne!(dir, Direction::Both, "reaching needs a direction");
    let n = topo.n_nodes();
    if n < 2 {
        return Reaching {
            scores: vec![0.0; n],
            targets: n,
        };
    }
    // Whatever the direction, the components that reach one in a step are
    // numbered before it.
    let components = match dir {
        Direction::In => Condensation::of(topo, mask).reversed(),
        _ => Condensation::of(topo, mask),
    };
    let search = Search::new(topo, mask, &components, dir);
    let k = match sample {
        Some(share) => ((share * n as f64).round() as usize).clamp(2, n),
        None if n <= REACHING_SAMPLE => n,
        None => {
            let every = vec![1; components.len()];
            let every = search.plan(&every);
            match search.work(&every) <= exact_work {
                true => n,
                false => REACHING_SAMPLE,
            }
        }
    };
    // Whether each node is looked for, and how many of each component are.
    let mut sampled = Vec::new();
    let wanted: Vec<u32> = if k == n {
        let sizes = (0..components.len()).map(|c| components.members(c).len() as u32);
        sizes.collect()
    } else {
        sampled = vec![false; n];
        let mut wanted = vec![0; components.len()];
        for i in 0..k {
            let v = topo.node_of_original((i as u128 * n as u128 / k as u128) as u32) as usize;
            sampled[v] = true;
            wanted[components.of[v] as usize] += 1;
        }
        wanted
    };
    let reached = search.reached(&wanted, &search.plan(&wanted));
    let scores = components.of.iter().enumerate().map(|(v, &c)| {
        // A node is not one of the others it reaches.
        let own = u64::from(k == n || sampled[v]);
        (reached[c as usize] - own) as f64 / (k as u64 - own) as f64
    });
    Reaching {
        scores: scores.collect(),
        targets: k,
    }
}

/// The condensation's edges as the searches follow them, back from a
/// component to those that reach it in one step ("before" it).
struct Search {
    /// `before[starts[c]..starts[c + 1]]` are the components before `c`, those
    /// that reach the pivot from `splits[c]` on.
    starts: Vec<usize>,
    splits: Vec<usize>,
    before: Vec<u32>,
    /// Whether a component reaches the pivot, itself included.
    reaches: Vec<bool>,
    /// Whether the pivot reaches a component, itself included.
    reached: Vec<bool>,
}

impl Search {
    fn new(
        topo: &Topology,
        mask: Option<&EdgeMask>,
        components: &Condensation,
        dir: Direction,
    ) -> Search {
        // A node reaches along its out-edges, so what reaches it is against
        // them.
        let (back, adjacency) = match dir {
            Direction::In => (Direction::Out, topo.out()),
            _ => (Direction::In, topo.incoming()),
        };
        if mask.is_some() {
            adjacency.edge_ids.get();
        }
        let k = components.len();
        let slots = |c: usize| {
            let degrees = components.members(c).iter().map(|&v| adjacency.degree(v));
            degrees.map(u64::from).sum::<u64>()
        };
        // Marking takes a pass over every component, so only for the few
        // that have as many edges as there are components.
        let mark = |c: usize| {
            let words: Vec<AtomicU64> = (0..k.div_ceil(64)).map(|_| AtomicU64::new(0)).collect();
            components.members(c).par_iter().for_each(|&v| {
                topo.for_each_neighbor(v, back, mask, |u| {
                    let d = components.of[u as usize] as usize;
                    // Read first: most have been marked already.
                    if words[d / 64].load(Relaxed) >> (d % 64) & 1 == 0 {
                        words[d / 64].fetch_or(1 << (d % 64), Relaxed);
                    }
                });
            });
            let marked = |d: &u32| words[*d as usize / 64].load(Relaxed) >> (d % 64) & 1 == 1;
            (0..k as u32)
                .filter(|d| *d as usize != c && marked(d))
                .collect::<Vec<u32>>()
        };
        let large = |c: usize| slots(c) >= k as u64;
        let gather = |c: usize| {
            let mut list = Vec::new();
            for &v in components.members(c) {
                topo.for_each_neighbor(v, back, mask, |u| {
                    let d = components.of[u as usize];
                    if d as usize != c {
                        list.push(d);
                    }
                });
            }
            list.sort_unstable();
            list.dedup();
            list
        };
        const BLOCK: usize = 1 << 10;
        let blocks: Vec<(Vec<u32>, Vec<u32>)> = (0..k.div_ceil(BLOCK))
            .into_par_iter()
            .map(|b| {
                let (mut lens, mut all) = (Vec::new(), Vec::new());
                for c in b * BLOCK..((b + 1) * BLOCK).min(k) {
                    let list = if large(c) { mark(c) } else { gather(c) };
                    lens.push(list.len() as u32);
                    all.extend(list);
                }
                (lens, all)
            })
            .collect();
        let mut starts = Vec::with_capacity(k + 1);
        starts.push(0);
        let mut before = Vec::with_capacity(blocks.iter().map(|b| b.1.len()).sum());
        for (lens, all) in blocks {
            for len in lens {
                starts.push(starts.last().unwrap() + len as usize);
            }
            before.extend(all);
        }
        // The largest component, and in a graph without cycles the one with
        // the most before it.
        let pivot = (0..k)
            .max_by_key(|&c| {
                let size = components.members(c).len();
                (size, starts[c + 1] - starts[c], std::cmp::Reverse(c))
            })
            .expect("a graph with nodes has a component");
        let mut reaches = vec![false; k];
        reaches[pivot] = true;
        let mut stack = vec![pivot];
        while let Some(c) = stack.pop() {
            for &d in &before[starts[c]..starts[c + 1]] {
                if !std::mem::replace(&mut reaches[d as usize], true) {
                    stack.push(d as usize);
                }
            }
        }
        let mut reached = vec![false; k];
        reached[pivot] = true;
        for c in 0..k {
            let row = &before[starts[c]..starts[c + 1]];
            reached[c] = c == pivot || row.iter().any(|&d| reached[d as usize]);
        }
        let mut splits = Vec::with_capacity(k);
        let mut kept = Vec::new();
        for c in 0..k {
            let row = &mut before[starts[c]..starts[c + 1]];
            kept.extend(row.iter().copied().filter(|&d| reaches[d as usize]));
            let mut at = 0;
            for i in 0..row.len() {
                if !reaches[row[i] as usize] {
                    row[at] = row[i];
                    at += 1;
                }
            }
            row[at..].copy_from_slice(&kept);
            kept.clear();
            splits.push(starts[c] + at);
        }
        Search {
            starts,
            splits,
            before,
            reaches,
            reached,
        }
    }

    /// Only the pivot reaches the pivot and is reached by it.
    fn is_pivot(&self, c: usize) -> bool {
        self.reaches[c] && self.reached[c]
    }

    /// The components before `c` that a search goes on to: when it started at
    /// one the pivot reaches (`past`), not those that reach the pivot.
    #[inline(always)]
    fn before(&self, c: usize, past: bool) -> &[u32] {
        let end = if past {
            self.splits[c]
        } else {
            self.starts[c + 1]
        };
        &self.before[self.starts[c]..end]
    }

    /// What is left to search for `wanted` nodes in each component.
    ///
    /// A component with one other before it is reached by that one, by what
    /// reaches that one, and by itself. So its nodes are looked for along with
    /// those of the one before it, and a chain or a tree takes one search.
    fn plan(&self, wanted: &[u32]) -> Plan {
        let mut weight = wanted.to_vec();
        let mut plan = Plan {
            own: vec![0; weight.len()],
            sources: [Vec::new(), Vec::new()],
            weight: Vec::new(),
        };
        // Descending: a component has all it will be given when it is read.
        for c in (0..weight.len()).rev() {
            let past = self.reached[c];
            if weight[c] == 0 {
                continue;
            }
            match *self.before(c, past) {
                // Only it reaches itself, and the pivot's count has the pivot.
                [] if self.is_pivot(c) => {}
                [] => plan.own[c] = weight[c],
                // One the pivot does not reach may be reached by some that
                // reach the pivot, and those have `c` already.
                [d] if self.reached[d as usize] == past => {
                    plan.own[c] = weight[c];
                    weight[d as usize] += weight[c];
                }
                _ => plan.sources[usize::from(past)].push(c as u32),
            }
        }
        plan.sources.iter_mut().for_each(|s| s.reverse());
        plan.weight = weight;
        plan
    }

    /// A bound on the work of [`Search::reached`]: its passes, at 64 searches
    /// each, times the edges and components each can come to.
    fn work(&self, plan: &Plan) -> u64 {
        [true, false]
            .into_iter()
            .map(|past| {
                let passes = plan.sources[usize::from(past)].len().div_ceil(64) as u64;
                let read = (0..self.splits.len())
                    .map(|c| self.before(c, past).len() as u64)
                    .filter(|&edges| edges > 0)
                    .map(|edges| 1 + edges)
                    .sum::<u64>();
                passes * read
            })
            .sum()
    }

    /// For each component, the `wanted` nodes of the components it reaches,
    /// its own included.
    fn reached(&self, wanted: &[u32], plan: &Plan) -> Vec<u64> {
        let k = self.splits.len();
        // Through the pivot; the pivot's own nodes are among them.
        let through: u64 = (0..k)
            .filter(|&c| self.reached[c])
            .map(|c| u64::from(wanted[c]))
            .sum();
        let mut counts: Vec<u64> = (0..k)
            .map(|c| u64::from(plan.own[c]) + if self.reaches[c] { through } else { 0 })
            .collect();
        for past in [true, false] {
            let sources = &plan.sources[usize::from(past)];
            if sources.len() <= 64 {
                self.passes::<1>(sources, past, &plan.weight, &mut counts);
            } else {
                self.passes::<WORDS>(sources, past, &plan.weight, &mut counts);
            }
        }
        counts
    }

    /// Searches back from every one of `sources`, `64 * W` in a pass, and adds
    /// to each component's count the `weight` of the ones that come to it.
    fn passes<const W: usize>(
        &self,
        sources: &[u32],
        past: bool,
        weight: &[u32],
        counts: &mut [u64],
    ) {
        let k = counts.len();
        let pool = ScratchPool::new();
        sources.par_chunks(64 * W).for_each(|sources| {
            pool.with(
                || Scratch::<W>::new(k),
                |scratch| self.pass(sources, past, weight, scratch),
            )
        });
        for scratch in pool.into_inner() {
            for (count, more) in counts.iter_mut().zip(scratch.counts) {
                *count += more;
            }
        }
    }

    /// Searches back from `sources`, at most `64 * W`.
    fn pass<const W: usize>(
        &self,
        sources: &[u32],
        past: bool,
        weight: &[u32],
        scratch: &mut Scratch<W>,
    ) {
        let Scratch {
            seen,
            found,
            counts,
        } = scratch;
        // The searches that count 1.
        let mut ones = [0u64; W];
        for (i, &s) in sources.iter().enumerate() {
            let mut bits = [0; W];
            bits[i / 64] = 1 << (i % 64);
            seen[s as usize] = bits;
            found[s as usize / 64] |= 1 << (s % 64);
            ones[i / 64] |= u64::from(weight[s as usize] == 1) << (i % 64);
        }
        // The components in descending order, those before each still to
        // come: a component is read once, with every bit it will have.
        let last = sources.iter().max().map_or(0, |&s| s as usize / 64 + 1);
        for w in (0..last).rev() {
            while found[w] != 0 {
                let bit = found[w].ilog2();
                found[w] ^= 1 << bit;
                let c = w * 64 + bit as usize;
                let bits = seen[c];
                for &d in self.before(c, past) {
                    let (word, bit) = (&mut found[d as usize / 64], 1 << (d % 64));
                    let seen = &mut seen[d as usize];
                    if *word & bit == 0 {
                        *word |= bit;
                        *seen = bits;
                    } else {
                        seen.iter_mut().zip(&bits).for_each(|(s, b)| *s |= b);
                    }
                }
                let mut sum = 0;
                for (i, (&bits, &ones)) in bits.iter().zip(&ones).enumerate() {
                    sum += u64::from((bits & ones).count_ones());
                    let mut others = bits & !ones;
                    while others != 0 {
                        let s = sources[i * 64 + others.trailing_zeros() as usize];
                        sum += u64::from(weight[s as usize]);
                        others &= others - 1;
                    }
                }
                counts[c] += sum;
            }
        }
    }
}

/// What the searches are to look for ([`Search::plan`]).
struct Plan {
    /// The nodes that a component reaches and no search or pivot's count has.
    own: Vec<u32>,
    /// The components to search back from, ascending: those the pivot does not
    /// reach, and those it does.
    sources: [Vec<u32>; 2],
    /// The nodes that each source stands for.
    weight: Vec<u32>,
}

/// One pass's working space.
struct Scratch<const W: usize> {
    /// Which searches have come to each component `found` has.
    seen: Vec<[u64; W]>,
    /// A bit per component: whether a search has come to it and it is not read
    /// yet. All zero between passes.
    found: Vec<u64>,
    /// The nodes found from each component, over this space's passes.
    counts: Vec<u64>,
}

impl<const W: usize> Scratch<W> {
    fn new(k: usize) -> Self {
        Scratch {
            seen: vec![[0; W]; k],
            found: vec![0; k.div_ceil(64)],
            counts: vec![0; k],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many of `targets` other than itself each node reaches, a search
    /// from each.
    fn by_search(
        t: &Topology,
        mask: Option<&EdgeMask>,
        dir: Direction,
        targets: &[bool],
    ) -> Vec<f64> {
        let k = targets.iter().filter(|&&x| x).count();
        (0..t.n_nodes() as u32)
            .map(|s| {
                let mut seen = vec![false; t.n_nodes()];
                seen[s as usize] = true;
                let mut stack = vec![s];
                let mut found = 0;
                while let Some(u) = stack.pop() {
                    t.for_each_neighbor(u, dir, mask, |v| {
                        if !std::mem::replace(&mut seen[v as usize], true) {
                            found += usize::from(targets[v as usize]);
                            stack.push(v);
                        }
                    });
                }
                found as f64 / (k - usize::from(targets[s as usize])) as f64
            })
            .collect()
    }

    fn random(n: u64, edges: usize, seed: u64, acyclic: bool) -> Topology {
        let mut state = seed;
        let mut next = move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((state >> 33) % n) as u32
        };
        let pairs = (0..edges).map(|_| (next(), next()));
        let (src, dst) = pairs
            .map(|(u, v)| {
                if acyclic {
                    (u.min(v), u.max(v))
                } else {
                    (u, v)
                }
            })
            .unzip();
        Topology::build(n as usize, src, dst)
    }

    #[test]
    fn a_search_from_each_node_agrees() {
        for seed in 0..80 {
            let n = 10 + 5 * seed;
            // Few edges to many: small components, then one large.
            let edges = (n * (1 + seed % 4)) as usize / 2 + 1;
            let t = random(n, edges, seed, seed % 5 == 0);
            let keep: Vec<bool> = (0..edges).map(|e| e % 3 != 0).collect();
            let mask = EdgeMask::from_bools(&keep);
            for dir in [Direction::Out, Direction::In] {
                for m in [None, Some(&mask)] {
                    let all = vec![true; n as usize];
                    let got = reaching_centrality(&t, m, dir, None);
                    assert!(got.is_exact());
                    assert_eq!(got.scores, by_search(&t, m, dir, &all), "{seed} {dir:?}");
                    // A third of the nodes: every third.
                    let some = reaching_centrality(&t, m, dir, Some(1.0 / 3.0));
                    let mut targets = vec![false; n as usize];
                    for i in 0..some.targets {
                        targets[i * n as usize / some.targets] = true;
                    }
                    assert_eq!(some.scores, by_search(&t, m, dir, &targets));
                }
            }
        }
    }

    #[test]
    fn a_large_graph_is_sampled_unless_told_not_to_be() {
        let t = random(6000, 9000, 3, true);
        let exact = reaching_within(&t, None, Direction::Out, None, u64::MAX);
        assert!(exact.is_exact());
        let some = reaching_within(&t, None, Direction::Out, None, 0);
        assert_eq!(some.targets, REACHING_SAMPLE);
        for (a, b) in exact.scores.iter().zip(&some.scores) {
            assert!((a - b).abs() < 0.03, "{a} {b}");
        }
        let all = reaching_within(&t, None, Direction::Out, Some(1.0), 0);
        assert_eq!(all, exact);
    }

    /// More searches than a pass takes, and as many a pass as a word has bits.
    #[test]
    fn many_passes_agree() {
        for (seed, edges) in [(1, 4000), (2, 9000), (3, 30_000)] {
            for acyclic in [true, false] {
                let t = random(3000, edges, seed, acyclic);
                let components = Condensation::of(&t, None);
                let search = Search::new(&t, None, &components, Direction::Out);
                let wanted: Vec<u32> = (0..components.len())
                    .map(|c| components.members(c).len() as u32)
                    .collect();
                let plan = search.plan(&wanted);
                let (mut narrow, mut wide) = (vec![0; wanted.len()], vec![0; wanted.len()]);
                for past in [true, false] {
                    let sources = &plan.sources[usize::from(past)];
                    search.passes::<1>(sources, past, &plan.weight, &mut narrow);
                    search.passes::<WORDS>(sources, past, &plan.weight, &mut wide);
                }
                assert_eq!(narrow, wide);
                let got = reaching_centrality(&t, None, Direction::Out, None);
                let all = vec![true; 3000];
                assert_eq!(got.scores, by_search(&t, None, Direction::Out, &all));
            }
        }
    }

    #[test]
    fn a_tree_takes_no_more_than_one_search() {
        // Each node below 2^12 points at two more; a path of 1000 leads in.
        let n = 1u32 << 13;
        let tree = (1..n / 2).flat_map(|v| [(v, 2 * v), (v, 2 * v + 1)]);
        let path = (n..n + 999).map(|v| (v, v + 1)).chain([(n + 999, 1)]);
        let (src, dst) = tree.chain(path).unzip();
        let t = Topology::build(n as usize + 1000, src, dst);
        for (dir, most) in [(Direction::Out, 1), (Direction::In, n as usize / 2)] {
            let components = match dir {
                Direction::In => Condensation::of(&t, None).reversed(),
                _ => Condensation::of(&t, None),
            };
            let search = Search::new(&t, None, &components, dir);
            let plan = search.plan(&vec![1; components.len()]);
            assert!(plan.sources.iter().map(Vec::len).sum::<usize>() <= most);
        }
        let r = reaching_centrality(&t, None, Direction::Out, None);
        let others = f64::from(n + 999);
        assert_eq!(r.scores[1], f64::from(n - 2) / others);
        assert_eq!(r.scores[n as usize], f64::from(n + 998) / others);
        assert_eq!(r.scores[2], f64::from(n / 2 - 2) / others);
    }

    #[test]
    fn stars_and_small_graphs() {
        let star = Topology::build(4, vec![0, 0, 0], vec![1, 2, 3]);
        let r = reaching_centrality(&star, None, Direction::Out, None);
        assert_eq!(
            (r.scores.as_slice(), r.global()),
            (&[1.0, 0.0, 0.0, 0.0][..], 1.0)
        );
        for n in 0..3 {
            let t = Topology::build(n, vec![], vec![]);
            let r = reaching_centrality(&t, None, Direction::Out, None);
            assert_eq!((r.scores.clone(), r.global()), (vec![0.0; n], 0.0));
        }
        // One node that points at itself.
        let t = Topology::build(1, vec![0], vec![0]);
        assert_eq!(
            reaching_centrality(&t, None, Direction::Out, None).scores,
            [0.0]
        );
    }
}
