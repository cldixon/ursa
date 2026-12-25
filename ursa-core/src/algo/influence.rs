//! Influence maximization: the seeds that spread furthest under independent
//! cascade (Kempe, Kleinberg and Tardos 2003; URSA-198), by CELF (Leskovec et
//! al. 2007).
//!
//! The spread of a set is its mean over `runs` samples of the graph's live
//! edges, drawn once, the very ones [`super::cascade`] draws for the seed:
//! what a set reaches in a sample is what is reachable from it there. So the
//! spread is a coverage function, exactly submodular on the samples and not
//! only in expectation: a node's gain only falls as seeds are added. CELF
//! rests on that. It keeps each node's last known gain as a bound, and at each
//! round measures again only the nodes whose bound is above the best measured,
//! to pick exactly the node that measuring all of them would. Ties go to the
//! node first in the graph's own order.
//!
//! The first round needs every node's gain, the number of nodes it reaches in
//! each sample. A search per node would read a sample's giant component once
//! for each of the nodes in it, so one search from a well-connected node `h`
//! is shared: a node that reaches `h` reaches all `h` does, and only the rest
//! is searched for. Undirected, a node reaches its component. A later round
//! does the same over what is left, when too many bounds are out of date to
//! measure one by one ([`MEASURE_ALL_SHARE`]). The samples'
//! edges are drawn again when read, not kept; what the seeds chosen so far
//! reach is, a bit per sample and node.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use super::generate::{room, OutOfMemory};
use super::spread::{has, insert, run_key, Bits, Chance, Links, Pool};
use crate::parallel::*;
use crate::topology::{Direction, EdgeMask, Topology};

/// Once a round has measured one in this many of the nodes one by one, it
/// measures them all in one pass, whose searches are shared. That is every
/// time the seed before took a giant component most bounds still count.
const MEASURE_ALL_SHARE: usize = 1024;

/// And never before this many.
const MEASURE_ONE_BY_ONE: usize = 64;

/// The nodes chosen, best first, and what each adds.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InfluentialNodes {
    pub node: Vec<u32>,
    /// The nodes, summed over the runs, that this one reaches and those before
    /// it do not, itself included.
    pub gain: Vec<u64>,
}

/// One sample's live edges, both ways round, and the scratch to read them.
#[derive(Default)]
struct Sample {
    out: Lists,
    into: Lists,
    /// The number of the last search that visited each node.
    visited: Vec<u32>,
    searches: u32,
    from_hub: Bits,
    to_hub: Bits,
    queue: Vec<u32>,
    gain: Vec<u64>,
}

/// Neighbours by node: `of[start[v]..start[v + 1]]`.
#[derive(Default)]
struct Lists {
    start: Vec<usize>,
    of: Vec<u32>,
}

impl Lists {
    fn at(&self, v: u32) -> &[u32] {
        &self.of[self.start[v as usize]..self.start[v as usize + 1]]
    }

    /// The live edges of `key` between nodes that are not in `covered`.
    fn draw(&mut self, links: &Links, key: u64, n: usize, covered: &[u64]) {
        self.start.clear();
        self.of.clear();
        self.start.push(0);
        for u in 0..n as u32 {
            if !has(covered, u) {
                links.live(key, u, |v| {
                    if !has(covered, v) {
                        self.of.push(v);
                    }
                });
            }
            self.start.push(self.of.len());
        }
    }

    /// `other`, each edge the other way.
    fn reverse(&mut self, other: &Lists) {
        let n = other.start.len() - 1;
        self.start.clear();
        self.start.resize(n + 2, 0);
        self.of.clear();
        self.of.resize(other.of.len(), 0);
        for &v in &other.of {
            self.start[v as usize + 2] += 1;
        }
        for i in 2..n + 2 {
            self.start[i] += self.start[i - 1];
        }
        for u in 0..n as u32 {
            for &v in other.at(u) {
                let next = &mut self.start[v as usize + 1];
                self.of[*next] = u;
                *next += 1;
            }
        }
        self.start.pop();
    }
}

/// Sets `reached` to the nodes reachable from `hub` along `lists`; how many.
fn reach(lists: &Lists, hub: u32, reached: &mut Bits, queue: &mut Vec<u32>) -> u64 {
    reached.0.fill(0);
    insert(&mut reached.0, hub);
    queue.clear();
    queue.push(hub);
    let mut head = 0;
    while head < queue.len() {
        for &v in lists.at(queue[head]) {
            if insert(&mut reached.0, v) {
                queue.push(v);
            }
        }
        head += 1;
    }
    queue.len() as u64
}

impl Sample {
    fn new(n: usize) -> Sample {
        Sample {
            visited: vec![0; n],
            from_hub: Bits::none_of(n),
            to_hub: Bits::none_of(n),
            gain: vec![0; n],
            ..Sample::default()
        }
    }

    /// Searches from `v`, past no node of `skip`; the nodes found are left in
    /// `queue`.
    fn search(&mut self, v: u32, skip: bool) -> u64 {
        if self.searches == u32::MAX {
            self.visited.fill(0);
            self.searches = 0;
        }
        self.searches += 1;
        let now = self.searches;
        self.queue.clear();
        self.queue.push(v);
        self.visited[v as usize] = now;
        let mut head = 0;
        while head < self.queue.len() {
            for &w in self.out.at(self.queue[head]) {
                let last = &mut self.visited[w as usize];
                if *last != now && !(skip && has(&self.from_hub.0, w)) {
                    *last = now;
                    self.queue.push(w);
                }
            }
            head += 1;
        }
        self.queue.len() as u64
    }

    /// Adds to each node's gain the number of nodes it reaches in the sample
    /// of `key` that are not in `covered`, which holds all its nodes reach.
    fn add_gains(&mut self, links: &Links, key: u64, covered: &[u64], undirected: bool) {
        let n = self.gain.len() as u32;
        self.out.draw(links, key, n as usize, covered);
        if undirected {
            // Every live edge is there from both ends: components.
            self.searches = 0;
            self.visited.fill(0);
            for v in 0..n {
                if self.visited[v as usize] != 0 || has(covered, v) {
                    continue;
                }
                let size = self.search(v, false);
                for &w in &self.queue {
                    self.gain[w as usize] += size;
                }
            }
            return;
        }
        self.into.reverse(&self.out);
        let both = |v: u32| (self.out.at(v).len() as u64 + 1) * (self.into.at(v).len() as u64 + 1);
        let Some(hub) = (0..n).max_by_key(|&v| both(v)) else {
            return;
        };
        let beyond = reach(&self.out, hub, &mut self.from_hub, &mut self.queue);
        reach(&self.into, hub, &mut self.to_hub, &mut self.queue);
        for v in (0..n).filter(|&v| !has(covered, v)) {
            self.gain[v as usize] += match (has(&self.to_hub.0, v), has(&self.from_hub.0, v)) {
                (true, true) => beyond,
                (true, false) => beyond + self.search(v, true),
                (false, _) if self.out.at(v).is_empty() => 1,
                (false, _) => self.search(v, false),
            };
        }
    }
}

/// The `k` nodes with the largest expected spread together, chosen greedily:
/// each the one that adds the most to those before it, over `runs` samples
/// (see the module docs). Only a node `keep` holds for is chosen; there are
/// fewer than `k` when it holds for fewer. An error if the record of what is
/// reached, a bit per run and node, does not fit in memory.
#[allow(clippy::too_many_arguments)]
pub fn influence_maximization(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    keep: impl Fn(u32) -> bool,
    chance: Chance,
    k: u32,
    direction: Direction,
    runs: u32,
    seed: Option<u64>,
) -> Result<InfluentialNodes, OutOfMemory> {
    let one_by_one = (topo.n_nodes() / MEASURE_ALL_SHARE).max(MEASURE_ONE_BY_ONE);
    lazy_greedy(
        topo, mask, keep, chance, k, direction, runs, seed, one_by_one,
    )
}

/// [`influence_maximization`], where a round that has measured `most` nodes
/// one by one goes on to measure them all in one pass.
#[allow(clippy::too_many_arguments)]
fn lazy_greedy(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    keep: impl Fn(u32) -> bool,
    chance: Chance,
    k: u32,
    direction: Direction,
    runs: u32,
    seed: Option<u64>,
    most: usize,
) -> Result<InfluentialNodes, OutOfMemory> {
    let n = topo.n_nodes();
    let mut chosen = InfluentialNodes::default();
    if n == 0 || k == 0 {
        return Ok(chosen);
    }
    let words = n.div_ceil(64);
    let size = u64::from(runs) * words as u64;
    let mut covered: Vec<u64> = room(size)?;
    covered.resize(size as usize, 0);

    let links = Links::new(topo, mask, chance, direction);
    let samples = Pool::new();
    // Every node's gain over what is covered: the bound in the heap, exact now.
    // The largest first, then the first in the graph's order; and how many
    // seeds there were when it was measured.
    type Heap = BinaryHeap<(u64, Reverse<u32>, usize)>;
    let measured = |covered: &[u64], seeds: usize| -> Heap {
        (0..runs as usize).into_par_iter().for_each(|run| {
            samples.with(
                || Sample::new(n),
                |s| {
                    let covered = &covered[run * words..(run + 1) * words];
                    let undirected = direction == Direction::Both;
                    s.add_gains(&links, run_key(seed, run as u32), covered, undirected);
                },
            );
        });
        let mut gain = vec![0u64; n];
        samples.each(|s| {
            for (sum, x) in gain.iter_mut().zip(&mut s.gain) {
                *sum += std::mem::take(x);
            }
        });
        (0..n as u32)
            .filter(|&v| keep(v))
            .map(|v| (gain[v as usize], Reverse(topo.original_id(v)), seeds))
            .collect()
    };
    let mut heap = measured(&covered, 0);
    // Nodes measured one by one since the last was chosen.
    let mut one_by_one = 0;
    let mut taken = Bits::none_of(n);
    let queues = Pool::new();
    let scratch = || (Bits::none_of(n), Vec::<u32>::new());
    while chosen.node.len() < k as usize {
        let Some((gain, Reverse(id), seeds)) = heap.pop() else {
            break;
        };
        let v = topo.node_of_original(id);
        if seeds == chosen.node.len() {
            insert(&mut taken.0, v);
            chosen.node.push(v);
            chosen.gain.push(gain);
            one_by_one = 0;
            if chosen.node.len() < k as usize {
                covered
                    .par_chunks_mut(words)
                    .enumerate()
                    .for_each(|(run, covered)| {
                        queues.with(scratch, |(_, queue)| {
                            let key = run_key(seed, run as u32);
                            add_reached(&links, key, v, covered, queue);
                        })
                    });
            }
            continue;
        }
        if one_by_one >= most {
            // The nodes chosen are measured again too, and gain nothing.
            heap = measured(&covered, chosen.node.len());
            heap.retain(|&(_, Reverse(id), _)| !has(&taken.0, topo.node_of_original(id)));
            one_by_one = 0;
            continue;
        }
        one_by_one += 1;
        let gain: u64 = (0..runs as usize)
            .into_par_iter()
            .map(|run| {
                let covered = &covered[run * words..(run + 1) * words];
                if has(covered, v) {
                    return 0;
                }
                queues.with(scratch, |(seen, queue)| {
                    let key = run_key(seed, run as u32);
                    count_new(&links, key, v, covered, &mut seen.0, queue)
                })
            })
            .sum();
        heap.push((gain, Reverse(id), chosen.node.len()));
    }
    Ok(chosen)
}

/// Adds to `covered` what `v` reaches among the live edges of `key`. What is
/// reached from a node of `covered` is in it already.
fn add_reached(links: &Links, key: u64, v: u32, covered: &mut [u64], queue: &mut Vec<u32>) {
    if !insert(covered, v) {
        return;
    }
    queue.push(v);
    while let Some(u) = queue.pop() {
        links.live(key, u, |w| {
            if insert(covered, w) {
                queue.push(w);
            }
        });
    }
}

/// How many nodes [`add_reached`] would add. `seen` and `queue` are empty
/// before and after.
fn count_new(
    links: &Links,
    key: u64,
    v: u32,
    covered: &[u64],
    seen: &mut [u64],
    queue: &mut Vec<u32>,
) -> u64 {
    insert(seen, v);
    queue.push(v);
    let mut head = 0;
    while head < queue.len() {
        links.live(key, queue[head], |w| {
            if !has(covered, w) && insert(seen, w) {
                queue.push(w);
            }
        });
        head += 1;
    }
    for &w in queue.iter() {
        seen[(w >> 6) as usize] = 0;
    }
    let new = queue.len() as u64;
    queue.clear();
    new
}

#[cfg(test)]
mod tests {
    use super::super::rng::SplitMix64;
    use super::super::spread::cascade_sizes;
    use super::*;

    const DIRECTIONS: [Direction; 3] = [Direction::Out, Direction::In, Direction::Both];

    fn random(n: u32, m: usize, seed: u64) -> Topology {
        let mut rng = SplitMix64::stream(seed, 0);
        let mut ends =
            || -> Vec<u32> { (0..m).map(|_| rng.below_u64(u64::from(n)) as u32).collect() };
        Topology::build(n as usize, ends(), ends())
    }

    /// Greedy with every node measured in every round, by whole cascades.
    fn plain_greedy(
        t: &Topology,
        mask: Option<&EdgeMask>,
        chance: Chance,
        k: usize,
        dir: Direction,
        runs: u32,
    ) -> InfluentialNodes {
        let mut chosen = InfluentialNodes::default();
        let mut before = 0;
        while chosen.node.len() < k {
            let spread = |v: u32| -> u64 {
                let mut seeds = chosen.node.clone();
                seeds.push(v);
                let sizes = cascade_sizes(t, mask, chance, &seeds, dir, runs, Some(3));
                sizes.iter().map(|&s| u64::from(s)).sum()
            };
            let (best, Reverse(v)) = (0..t.n_nodes() as u32)
                .filter(|v| !chosen.node.contains(v))
                .map(|v| (spread(v), Reverse(v)))
                .max()
                .unwrap();
            chosen.node.push(v);
            chosen.gain.push(best - before);
            before = best;
        }
        chosen
    }

    #[test]
    fn lazy_is_plain_greedy() {
        for (n, m, p) in [
            (40, 60, 0.3),
            (40, 200, 0.3),
            (60, 400, 0.05),
            (30, 40, 1.0),
        ] {
            let t = random(n, m, u64::from(n) + m as u64);
            let rows: Vec<f64> = (0..m).map(|e| (e % 10) as f64 / 10.0).collect();
            let keep: Vec<bool> = (0..m).map(|e| e % 5 != 0).collect();
            let mask = EdgeMask::from_bools(&keep);
            for dir in DIRECTIONS {
                for (chance, mask) in [
                    (Chance::Same(p), None),
                    (Chance::Same(p), Some(&mask)),
                    (Chance::PerRow(&rows), None),
                ] {
                    let plain = plain_greedy(&t, mask, chance, 6, dir, 40);
                    // All in one pass every round, never after the first, and
                    // after a few.
                    for most in [0, usize::MAX, 3] {
                        let seed = Some(3);
                        let lazy = lazy_greedy(&t, mask, |_| true, chance, 6, dir, 40, seed, most);
                        let found = lazy.unwrap();
                        assert_eq!(found, plain, "{n} {m} {dir:?} {chance:?} {most}");
                    }
                }
            }
        }
    }

    /// Every function that draws, and `voterank`, which counts in parallel.
    #[cfg(feature = "rayon")]
    #[test]
    fn the_thread_count_does_not_matter() {
        use super::super::{cascade, sir, voterank};
        let t = random(2000, 12_000, 1);
        let on = |threads: usize| {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(threads);
            pool.build().unwrap().install(|| {
                assert_eq!(crate::parallel::current_num_threads(), threads);
                DIRECTIONS.map(|dir| {
                    let p = Chance::Same(0.15);
                    let e = sir(&t, None, 0.1, 0.3, &[1, 2], dir, 50, 64, None);
                    (
                        cascade(&t, None, p, &[1, 2], dir, 64, None),
                        cascade_sizes(&t, None, p, &[1, 2], dir, 64, None),
                        (e.infections, e.recoveries),
                        influence_maximization(&t, None, |_| true, p, 8, dir, 64, None),
                        voterank(&t, None, 2000, None, dir),
                    )
                })
            })
        };
        let one = on(1);
        assert_eq!(on(2), one);
        assert_eq!(on(4), one);
    }

    #[test]
    fn all_the_nodes_there_are() {
        let t = Topology::build(4, vec![0, 1], vec![1, 2]);
        let all = |keep: fn(u32) -> bool, k| {
            let p = Chance::Same(1.0);
            influence_maximization(&t, None, keep, p, k, Direction::Out, 2, None).unwrap()
        };
        let every = all(|_| true, 10);
        assert_eq!(every.node, [0, 3, 1, 2]);
        assert_eq!(every.gain, [6, 2, 0, 0]);
        assert_eq!(all(|v| v != 0, 2).node, [1, 3]);
        let none = Topology::build(0, vec![], vec![]);
        let p = Chance::Same(1.0);
        let found = influence_maximization(&none, None, |_| true, p, 3, Direction::Out, 2, None);
        assert_eq!(found, Ok(InfluentialNodes::default()));
    }
}
