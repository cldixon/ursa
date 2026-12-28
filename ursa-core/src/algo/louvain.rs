//! Louvain community detection — modularity optimisation by local moving and
//! graph aggregation.
//!
//! Two phases alternate until modularity stops improving (Blondel et al.):
//!
//! 1. **Local moving.** Each node, visited in a `seed`-derived order, leaves its
//!    community and joins the neighbouring community that most increases
//!    modularity (staying put if nothing does). A moved node's neighbours are
//!    revisited, until no node can improve or the gain becomes negligible (see
//!    [`one_level`]).
//! 2. **Aggregation.** Each community collapses to a super-node; intra-community
//!    edges become a weighted self-loop and inter-community edges become weighted
//!    super-edges. Local moving then runs on the smaller weighted graph.
//!
//! Edges are treated as **undirected**: a directed input is symmetrised (each
//! directed edge contributes its weight in both directions; parallel/opposite
//! edges accumulate). [`louvain`] uses unit edge weights; [`louvain_weighted`]
//! takes a per-edge weight (gathered via `edge_ids`). `resolution` (γ) scales the
//! null-model term: larger γ favours smaller communities.
//!
//! With `parallel`, local moving runs in fixed sub-rounds instead (#387, see
//! [`one_level_parallel`]): the same objective and the same aggregation, but
//! nodes decide in parallel, so it finds different communities from the serial
//! default. They are still the same for a given seed on any thread count.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Mutex;

use crate::parallel::*;
use crate::prefetch::prefetch;

use super::linked::Linked;
use super::moving::{self, move_in_order, tally, Neighboring, Share, UNMET};
use super::rng::{shuffled_order, DEFAULT_SEED};
use super::subrounds::{places, run_of, sub_rounds};
use super::trace::{self, Stopwatch};
use crate::topology::{Adjacency, EdgeMask, Topology};

/// Run `$body` with `$w` bound to the slice (or vector) inside a [`Weights`],
/// once per form, so the code in it is compiled for each weight type.
macro_rules! by_weights {
    ($weights:expr, $w:ident => $body:expr) => {
        match $weights {
            Weights::Counts($w) => $body,
            Weights::Floats($w) => $body,
        }
    };
}
pub(super) use by_weights;

/// Community label per node (contiguous `0..k`, by first appearance in node
/// order). The visit order, the ties and the aggregation follow the node
/// numbering, so a topology relabelled for locality (#172) can give other
/// communities for a seed than one in first-seen order, of the same quality.
/// Deterministic given `seed`
/// (defaulting to a fixed seed when `None`, so an unseeded run is reproducible).
/// A subgraph `mask` restricts the working graph to kept edges only.
///
/// `parallel` runs local moving in parallel sub-rounds ([`one_level_parallel`]):
/// faster on many cores, and as deterministic (the same labels on any thread
/// count), but not the serial run's labels. It has no NetworkX equivalent.
pub fn louvain(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    resolution: f64,
    seed: Option<u64>,
    parallel: bool,
) -> Vec<u32> {
    louvain_impl(topo, None, mask, resolution, seed, parallel)
}

/// Weighted Louvain: as [`louvain`], but edge weights come from `weights` (per
/// edge row via `edge_ids`; non-negative, `len == n_edges`) instead of unity.
pub fn louvain_weighted(
    topo: &Topology,
    weights: &[f64],
    mask: Option<&EdgeMask>,
    resolution: f64,
    seed: Option<u64>,
    parallel: bool,
) -> Vec<u32> {
    assert_eq!(
        weights.len(),
        topo.n_edges(),
        "weights length must equal the edge count"
    );
    louvain_impl(topo, Some(weights), mask, resolution, seed, parallel)
}

/// The fewest edges of a graph whose Louvain runs in parallel sub-rounds
/// when the caller does not say (`parallel` unset).
///
/// On the full Bluesky graph (2.42B edges, 16 cores) the parallel run takes
/// 2.8 min where the serial one takes 22.8, and finds slightly higher
/// modularity (0.6321 against 0.6313); on 95.7M edges, 5.0 s against 11.9.
/// Below this size the serial run takes a second or so, and it is the one
/// with a NetworkX equivalent.
pub const PARALLEL_FROM_EDGES: usize = 10_000_000;

/// Whether Louvain over `topo` runs in parallel sub-rounds when the caller
/// does not say: by the graph's edge count alone ([`PARALLEL_FROM_EDGES`]),
/// never the thread count or a mask, so a graph's communities do not depend
/// on the machine.
pub fn louvain_parallel_by_default(topo: &Topology) -> bool {
    let parallel = topo.n_edges() >= PARALLEL_FROM_EDGES;
    if parallel {
        trace::say(|| {
            format!(
                "louvain: in parallel sub-rounds, as for every graph of {PARALLEL_FROM_EDGES} \
                 edges or more; parallel => false gives the serial run's communities"
            )
        });
    }
    parallel
}

fn louvain_impl(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    resolution: f64,
    seed: Option<u64>,
    parallel: bool,
) -> Vec<u32> {
    let n = topo.n_nodes();
    if n == 0 {
        return Vec::new();
    }
    // No edges: every node is its own community.
    if topo.n_edges() == 0 {
        return (0..n as u32).collect();
    }

    let linked = Linked::of(topo, mask);
    if linked.len() == 0 {
        return (0..n as u32).collect();
    }
    let linked = (linked.n_isolated() > 0).then_some(linked);
    let pace = Pace { parallel, ..PACE };
    louvain_over(topo, weights, mask, resolution, seed, linked, pace)
}

/// The communities of every level of a Louvain run, from the first and finest
/// to the last (URSA-193): each level's are unions of the level's before.
///
/// Kept as the run made them, each level's communities numbered by those of
/// the next, so a hierarchy takes little more memory than one labelling.
#[derive(Debug, Clone)]
pub struct LouvainLevels {
    /// The nodes of the graph.
    n: usize,
    /// The nodes with an edge, when some have none: the ones level 0 maps.
    linked: Option<Linked>,
    /// For each level, the community each community of the level before (at
    /// level 0, each node) is in.
    into: Vec<Vec<u32>>,
}

impl LouvainLevels {
    /// How many levels there are: at least one, which a run that merges
    /// nothing leaves with every node alone.
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.into.len().max(1)
    }

    /// The labels at `level`, per node, contiguous `0..k` by first appearance;
    /// at the last level or past it, [`louvain`]'s own.
    pub fn labels(&self, level: usize) -> Vec<u32> {
        let mut maps = self.into.iter().take(level.saturating_add(1));
        let Some(first) = maps.next() else {
            return (0..self.n as u32).collect();
        };
        let mut labels = first.clone();
        for map in maps {
            labels
                .par_iter_mut()
                .for_each(|label| *label = map[*label as usize]);
        }
        match &self.linked {
            None => labels,
            Some(l) => first_appearance(l, &labels),
        }
    }
}

/// Louvain with every level kept, and with `initial`, from a partition
/// instead of single nodes. The other arguments are [`louvain_weighted`]'s
/// (`weights` `None`: 1 each); without `initial` the last level is that
/// run's result.
///
/// `initial` gives a community (any number) or `None`, alone, per node. The
/// first level moves nodes from there: to a neighbouring community or, where
/// it is better off, out on its own, each move raising modularity, so no
/// level is below the partition given. It runs serially, also with
/// `parallel`, which the levels above follow. A node without an edge is alone
/// at every level, whatever community it is given.
///
/// # Panics
///
/// If `weights` is not one per edge, or `initial` not one per node.
pub fn louvain_levels(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    resolution: f64,
    seed: Option<u64>,
    parallel: bool,
    initial: Option<&[Option<u32>]>,
) -> LouvainLevels {
    let n = topo.n_nodes();
    if let Some(w) = weights {
        assert_eq!(w.len(), topo.n_edges(), "one weight per edge");
    }
    if let Some(initial) = initial {
        assert_eq!(initial.len(), n, "one community or none per node");
    }
    let mut levels = LouvainLevels {
        n,
        linked: None,
        into: Vec::new(),
    };
    let linked = Linked::of(topo, mask);
    if linked.len() == 0 {
        return levels;
    }
    levels.linked = (linked.n_isolated() > 0).then_some(linked);
    let start = initial.map(|given| match &levels.linked {
        None => start_of(given.iter().copied()),
        Some(l) => start_of(l.nodes().iter().map(|&v| given[v as usize])),
    });
    let pace = Pace { parallel, ..PACE };
    louvain_run(
        topo,
        weights,
        mask,
        resolution,
        seed,
        levels.linked.clone(),
        pace,
        start,
        Some(&mut levels.into),
    );
    levels
}

/// The communities `given` puts the working nodes in, contiguous by first
/// appearance, a node without one alone.
fn start_of(given: impl Iterator<Item = Option<u32>> + Clone) -> Vec<u32> {
    // The numbers mostly come from a run before, so they are near the node
    // count at most: a table then, not a map.
    let (nodes, most) = (given.clone()).fold((0usize, 0u32), |(nodes, most), c| {
        (nodes + 1, most.max(c.unwrap_or(0)))
    });
    let mut dense = vec![
        u32::MAX;
        match dense_numbers(most, nodes) {
            true => most as usize + 1,
            false => 0,
        }
    ];
    let mut sparse: HashMap<u32, u32> = HashMap::new();
    let mut next = 0u32;
    let mut fresh = || {
        next += 1;
        next - 1
    };
    given
        .map(|c| match c {
            Some(c) if dense.is_empty() => *sparse.entry(c).or_insert_with(&mut fresh),
            Some(c) => {
                let number = &mut dense[c as usize];
                if *number == u32::MAX {
                    *number = fresh();
                }
                *number
            }
            None => fresh(),
        })
        .collect()
}

/// Whether numbers up to `most`, one per node of `nodes`, are few enough for a
/// table with a place for each.
fn dense_numbers(most: u32, nodes: usize) -> bool {
    most as usize <= 4 * nodes + 1024
}

/// Rename the communities `labels` (contiguous) after the ones `initial` put
/// their nodes in, so that a community keeps its number from one run to the
/// next.
///
/// Each initial number goes to one community at most, and each community
/// takes one: the pairs that share most nodes first, then the smallest
/// community, then the smallest number. A community left without one gets a
/// number no node had: from one above the largest up, then from 0.
pub fn keep_community_numbers(labels: &mut [u32], initial: &[Option<u32>]) {
    assert_eq!(
        labels.len(),
        initial.len(),
        "one community or none per node"
    );
    let k = labels
        .par_iter()
        .copied()
        .max()
        .map_or(0, |m| m as usize + 1);
    // Each node's two communities, sorted, so that a pair's nodes are side by
    // side.
    let mut both: Vec<u64> = (labels.par_iter().zip(initial.par_iter()))
        .filter_map(|(&c, i)| i.map(|i| u64::from(c) << 32 | u64::from(i)))
        .collect();
    both.par_sort_unstable();
    let mut pairs: Vec<(Reverse<u32>, u32, u32)> = both
        .chunk_by(|a, b| a == b)
        .map(|nodes| {
            let (c, i) = ((nodes[0] >> 32) as u32, nodes[0] as u32);
            (Reverse(nodes.len() as u32), c, i)
        })
        .collect();
    drop(both);
    pairs.par_sort_unstable();
    let most = initial.par_iter().map(|i| i.unwrap_or(0)).max();
    let mut name: Vec<Option<u32>> = vec![None; k];
    let mut taken = Numbers::to(most.unwrap_or(0), labels.len());
    for &(_, c, i) in &pairs {
        if name[c as usize].is_none() && taken.insert(i) {
            name[c as usize] = Some(i);
        }
    }
    let mut used = Numbers::to(most.unwrap_or(0), labels.len());
    for &(_, _, i) in &pairs {
        used.insert(i);
    }
    let above = match pairs.is_empty() {
        true => 0,
        false => u64::from(most.unwrap_or(0)) + 1,
    };
    let mut free = (above..=u64::from(u32::MAX))
        .chain(0..above)
        .map(|x| x as u32)
        .filter(|&x| !used.has(x));
    let name: Vec<u32> = name
        .into_iter()
        .map(|x| x.unwrap_or_else(|| free.next().expect("fewer communities than numbers")))
        .collect();
    labels
        .par_iter_mut()
        .for_each(|label| *label = name[*label as usize]);
}

/// A set of community numbers: a bit for each up to the largest, or, where
/// that is far more than there are nodes, a hash set.
enum Numbers {
    Bits(Vec<u64>),
    Hash(HashSet<u32>),
}

impl Numbers {
    /// An empty set of numbers up to `most`, one per node of `nodes` at most.
    fn to(most: u32, nodes: usize) -> Numbers {
        match dense_numbers(most / 64, nodes) {
            true => Numbers::Bits(vec![0; most as usize / 64 + 1]),
            false => Numbers::Hash(HashSet::new()),
        }
    }

    /// Add `x`; whether it is new.
    fn insert(&mut self, x: u32) -> bool {
        match self {
            Numbers::Bits(words) => {
                let (word, bit) = (&mut words[x as usize / 64], 1u64 << (x % 64));
                let new = *word & bit == 0;
                *word |= bit;
                new
            }
            Numbers::Hash(set) => set.insert(x),
        }
    }

    fn has(&self, x: u32) -> bool {
        match self {
            Numbers::Bits(words) => {
                (words.get(x as usize / 64)).is_some_and(|word| word >> (x % 64) & 1 == 1)
            }
            Numbers::Hash(set) => set.contains(&x),
        }
    }
}

/// Louvain over `topo`, compact over the linked nodes when `linked` is given
/// (#326).
///
/// An isolated node has no neighbour, so it never moves and nothing moves to
/// it: it is a singleton at every level, and its visits only count as work
/// (see [`one_level`]). The compact run works on the linked (super-)nodes, in
/// node order, and keeps, for each level, which positions of the full
/// level's node order they hold (`level`): the full level numbers its
/// communities by first appearance, isolated singletons included, so a
/// linked community first met at compact node `s`, the `r`-th community met,
/// is full node `r + (pos[s] - s)` of the next level. Its labels end up as the
/// full run's: by first appearance over the nodes, isolated ones as their own.
fn louvain_over(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    resolution: f64,
    seed: Option<u64>,
    linked: Option<Linked>,
    pace: Pace,
) -> Vec<u32> {
    louvain_run(
        topo, weights, mask, resolution, seed, linked, pace, None, None,
    )
}

/// [`louvain_over`], from the communities `start` (contiguous by first
/// appearance over the working nodes; `None`: each alone), adding to `into`
/// what each level that merges makes of the one before
/// ([`LouvainLevels::into`]).
#[allow(clippy::too_many_arguments)]
fn louvain_run(
    topo: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    resolution: f64,
    seed: Option<u64>,
    linked: Option<Linked>,
    pace: Pace,
    mut start: Option<Vec<u32>>,
    mut into: Option<&mut Vec<Vec<u32>>>,
) -> Vec<u32> {
    let from_start = start.is_some();
    let seed = seed.unwrap_or(DEFAULT_SEED);
    // Per-level statistics, said only to a host that asks (`trace`).
    let tracing = trace::enabled();
    let clock = Stopwatch::start();
    let mut graph = Graph::from_topology(topo, weights, mask, linked.as_ref());
    if tracing {
        trace::say(|| {
            format!(
                "louvain: working graph of {} nodes, {} edges built in {:.2} s",
                graph.n(),
                graph.n_slots() / 2,
                clock.secs()
            )
        });
    }
    // The modularity of the partition so far (the current level's
    // singletons), traced only.
    // Its passes are timed apart (`tracing_secs`), so the run's time can be
    // told without them.
    let mut tracing_secs = 0.0;
    let mut q = match tracing {
        true => {
            let t = Stopwatch::start();
            let q = graph.modularity(None, resolution);
            tracing_secs += t.secs();
            q
        }
        false => 0.0,
    };
    let mut depth = 0usize;
    let isolated = linked.as_ref().map_or(0, Linked::n_isolated);
    // Community of each *original* node, expressed in the current graph's node
    // space; updated (composed) at every level.
    let mut node_comm: Vec<u32> = (0..graph.n() as u32).collect();
    let mut level = linked.clone();

    loop {
        let moving_clock = Stopwatch::start();
        let (comm, moving) = if let Some(start) = start.take() {
            (level_from(&graph, resolution, seed, start), None)
        } else if pace.parallel {
            let (comm, gain) =
                one_level_parallel_gain(&graph, resolution, seed, level.as_ref(), pace);
            // Nodes that decide together can lose modularity between them:
            // never below the partition given.
            let comm = match from_start && gain < 0.0 {
                true => (0..graph.n() as u32).collect(),
                false => comm,
            };
            (comm, None)
        } else {
            let (comm, moving) = one_level_counted(&graph, resolution, seed, level.as_ref(), pace);
            (comm, Some(moving))
        };
        let c = comm.par_iter().copied().max().map_or(0, |m| m as usize + 1);
        let mut traced = tracing.then(|| LevelTrace {
            depth,
            nodes: graph.n(),
            edges: graph.n_slots() / 2,
            moving_secs: moving_clock.secs(),
            moving,
            communities: c,
            q,
            q_next: q,
            aggregation_secs: None,
        });
        // Compose this level's assignment onto the original nodes.
        node_comm
            .par_iter_mut()
            .for_each(|label| *label = comm[*label as usize]);
        // No community merged (every super-node stayed distinct) → converged.
        if c == graph.n() {
            if let Some(t) = traced {
                t.say();
            }
            break;
        }
        if let Some(l) = &level {
            let mut pos: Vec<u32> = Vec::with_capacity(c);
            for (s, (&r, &p)) in comm.iter().zip(l.nodes()).enumerate() {
                if r as usize == pos.len() {
                    pos.push(r + (p - s as u32));
                }
            }
            level = Some(Linked::from_sorted(c + isolated, pos));
        }
        if let Some(t) = &mut traced {
            let clock = Stopwatch::start();
            t.q_next = graph.modularity(Some(&comm), resolution);
            tracing_secs += clock.secs();
        }
        let aggregation_clock = Stopwatch::start();
        graph = graph.aggregate_owned(&comm, c);
        if let Some(into) = &mut into {
            into.push(comm);
        }
        if let Some(mut t) = traced {
            t.aggregation_secs = Some(aggregation_clock.secs());
            t.say();
            q = t.q_next;
        }
        depth += 1;
        if c + isolated == 1 {
            break;
        }
    }
    if tracing {
        trace::say(|| {
            format!(
                "louvain: {} levels, modularity {q:.6}, {:.2} s \
                 (and {tracing_secs:.2} s measuring modularity for these notices)",
                depth + 1,
                clock.secs() - tracing_secs
            )
        });
    }
    match &linked {
        None => node_comm,
        Some(l) => first_appearance(l, &node_comm),
    }
}

/// The first level of a run from the communities `start`: serial local moving
/// over `graph` as Leiden's, which starts from a partition and lets a node
/// leave for a community of its own. Contiguous labels, by first appearance.
fn level_from(graph: &Graph, resolution: f64, seed: u64, start: Vec<u32>) -> Vec<u32> {
    // Without edge weight no partition is better than another.
    if graph.m2 <= 0.0 {
        return start;
    }
    let scale = resolution / graph.m2;
    by_weights!(&graph.weights, ws => {
        moving::move_nodes(graph, ws, &graph.k, scale, seed, start)
    })
    .0
}

/// One level of a traced run (see [`trace`]), said as one line.
struct LevelTrace {
    depth: usize,
    nodes: usize,
    edges: usize,
    moving_secs: f64,
    /// The serial local moving's counts (none for parallel sub-rounds).
    moving: Option<Moving>,
    communities: usize,
    /// Modularity before and after the level's local moving.
    q: f64,
    q_next: f64,
    /// None for the last level, which merged nothing and is not aggregated.
    aggregation_secs: Option<f64>,
}

impl LevelTrace {
    fn say(&self) {
        trace::say(|| {
            let counts = match self.moving {
                Some(m) => format!(
                    " ({} visits, {} moves, {:.1} sweeps)",
                    m.visits,
                    m.moves,
                    m.work as f64 / m.sweep.max(1) as f64
                ),
                None => String::new(),
            };
            let aggregation = match self.aggregation_secs {
                Some(secs) => format!("; aggregation {secs:.2} s"),
                None => String::new(),
            };
            format!(
                "louvain level {}: {} nodes, {} edges; local moving {:.2} s{counts}; \
                 {} communities, modularity {:.6} -> {:.6} ({:+.6}){aggregation}",
                self.depth,
                self.nodes,
                self.edges,
                self.moving_secs,
                self.communities,
                self.q,
                self.q_next,
                self.q_next - self.q
            )
        })
    }
}

/// Labels over every node, by first appearance in node order, from the
/// compact nodes' communities: an isolated node is a community of its own.
pub(super) fn first_appearance(linked: &Linked, comm: &[u32]) -> Vec<u32> {
    let mut map = vec![u32::MAX; comm.len()];
    let mut next = 0u32;
    let mut label = |slot: Option<&mut u32>| {
        let fresh = next;
        match slot {
            Some(slot) if *slot != u32::MAX => *slot,
            Some(slot) => {
                *slot = fresh;
                next += 1;
                fresh
            }
            None => {
                next += 1;
                fresh
            }
        }
    };
    let nodes = linked.nodes();
    let mut c = 0;
    (0..linked.n() as u32)
        .map(|v| {
            if nodes.get(c) == Some(&v) {
                c += 1;
                label(Some(&mut map[comm[c - 1] as usize]))
            } else {
                label(None)
            }
        })
        .collect()
}

/// Stop a level once a full sweep's worth of node visits (see [`one_level`])
/// raises modularity by less than this. NetworkX's `louvain_communities` default
/// `threshold`; in the same units (a modularity difference, so independent of
/// graph size). On the measured random, scale-free and planted graphs (250k–4M
/// edges) no sweep-equivalent of work gained under 2e-5, so this never trims real
/// progress there; it is a backstop against a level that keeps a few nodes trading
/// places for negligible gains (the shape of #125's tail).
pub(super) const SWEEP_GAIN_THRESHOLD: f64 = 1e-7;

/// Hard backstop on one level's work, in sweeps of the working graph (one sweep =
/// one visit of every node and every adjacency slot). Measured levels used 2.6–25
/// sweep-equivalents (scale-free and the dense late levels of random graphs at
/// the top), growing only slowly with size, where the former sweep-to-zero-moves
/// loop took up to 1,734 full sweeps (#125). 64 leaves headroom above that while
/// bounding a level at O(64 · (n + m)).
pub(super) const MAX_SWEEPS: usize = 64;

/// When a level stops: [`SWEEP_GAIN_THRESHOLD`] and [`MAX_SWEEPS`], checked
/// every sweep's worth of work. Tests shorten the sweep to stop levels mid-way.
/// With `parallel`, levels run [`one_level_parallel`], which checks after each
/// real sweep and has its own stop on few moves ([`MIN_MOVED_SHARE`]).
#[derive(Debug, Clone, Copy)]
struct Pace {
    threshold: f64,
    max_sweeps: usize,
    /// The work between checks, if not a sweep of the working graph (serial
    /// local moving only).
    sweep: Option<usize>,
    /// Local moving in parallel sub-rounds (#387).
    parallel: bool,
}

const PACE: Pace = Pace {
    threshold: SWEEP_GAIN_THRESHOLD,
    max_sweeps: MAX_SWEEPS,
    sweep: None,
    parallel: false,
};

/// How many runs [`one_level_parallel`] cuts a level's visit order into. A
/// constant, never the thread count, so the result is the same on any number
/// of threads. On the prototype (#387) quality hardly depended on it (64,
/// 1,024 and 16,384 runs gave modularity within 0.0006 of each other), and
/// fewer, larger runs are faster.
const RUNS: usize = 64;

/// [`one_level_parallel`] stops a level after a sweep that moves fewer than
/// one node in this many (of the full level's nodes). Without it, a level of
/// stale decisions has a long tail of sweeps that each move a handful of nodes
/// for almost nothing (the prototype ran all 64 sweeps on a planted-partition
/// graph).
const MIN_MOVED_SHARE: usize = 1000;

/// A run whose listed active nodes are at least one in this many of its
/// nodes finds them by scanning the run (in order, in parallel); a sparser one
/// sorts its list instead.
const DENSE_RUN: usize = 16;

/// Movers per piece of [`one_level_parallel`]'s marking step. A constant, so
/// the pieces, and the order their gains are summed in, never depend on the
/// thread count.
const MARK_CHUNK: usize = 256;

/// One full local-moving phase over `graph`, returning a contiguous `0..k`
/// community label per node.
///
/// Nodes are visited from a FIFO queue seeded with every node in a `seed`-derived
/// order. When a node moves, its neighbours outside its new community are
/// re-queued (if not already queued), so settled regions are not re-scanned
/// (Traag et al.'s fast local moving, as in Leiden). This is not quite a sweep to
/// zero moves: a move also shifts two community totals, which can tip a
/// non-neighbour, and that node is not revisited. Re-sweeping for those stragglers
/// reintroduces the #125 tail (each pass gains ~1e-3 down to 1e-5 for a full
/// sweep's cost) and measured *lower* final modularity on random, scale-free and
/// planted graphs, so it is not done. The level ends when the queue empties, when
/// a sweep's worth of visits gains less than [`SWEEP_GAIN_THRESHOLD`], or after
/// [`MAX_SWEEPS`] sweeps' worth. Serial and seeded, so deterministic and
/// independent of the thread count.
///
/// With `level`, `graph` is compact (see [`louvain_over`]): its nodes are the
/// `level.nodes()` of a full level of `level.n()` nodes, the rest isolated
/// singletons. The full level visits every node in a permutation of all
/// `level.n()`; visiting an isolated node changes nothing but adds one to the
/// work count, which decides when a level stops. So the compact level visits
/// its own nodes in the order the permutation gives them and, before each,
/// counts the isolated visits the full level makes there, all at once.
#[cfg(test)]
fn one_level(
    graph: &Graph,
    resolution: f64,
    seed: u64,
    level: Option<&Linked>,
    pace: Pace,
) -> Vec<u32> {
    one_level_counted(graph, resolution, seed, level, pace).0
}

/// [`one_level`], with what its local moving did (for [`trace`]).
fn one_level_counted(
    graph: &Graph,
    resolution: f64,
    seed: u64,
    level: Option<&Linked>,
    pace: Pace,
) -> (Vec<u32>, Moving) {
    let share = Share::of_threads();
    by_weights!(&graph.weights, ws => {
        one_level_in(graph, ws, resolution, seed, level, pace, share)
    })
}

/// What one level's serial local moving did: node visits, moves, and work in
/// adjacency slots (a sweep is `sweep` of them), for [`trace`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Moving {
    visits: usize,
    moves: usize,
    work: usize,
    sweep: usize,
}

/// [`one_level`] over the graph's weights `ws`, one copy per weight type.
///
/// The moves are those of visiting the nodes one at a time; on enough threads
/// most of each visit is done ahead, in parallel (URSA-249, see
/// [`super::moving`]).
fn one_level_in<W: Weight>(
    graph: &Graph,
    ws: &[W],
    resolution: f64,
    seed: u64,
    level: Option<&Linked>,
    pace: Pace,
    share: Share,
) -> (Vec<u32>, Moving) {
    let n = graph.n();
    let n_full = level.map_or(n, Linked::n);
    // The visit order, and with `level`, the isolated visits before each of its
    // nodes and after the last.
    let (order, gaps, tail) = match level {
        None => (shuffled_order(n, seed), Vec::new(), 0),
        Some(l) => l.compact_order(&shuffled_order(n_full, seed)),
    };
    // Work is counted in adjacency slots visited (plus one per node visit), so a
    // sweep is `n + 2m` slots whatever the order in which nodes are visited.
    let sweep = pace.sweep.unwrap_or(n_full + graph.n_slots()).max(1);
    let stop = moving::Pace::new(graph.m2, sweep, pace.threshold, pace.max_sweeps);
    let rule = Neighboring {
        resolution,
        m2: graph.m2,
    };
    let alone = (0..n as u32).collect();
    let stop = stop.with_gaps(gaps, tail);
    let moved = move_in_order(graph, ws, &graph.k, rule, order, alone, stop, share);
    let moving = Moving {
        visits: moved.visits,
        moves: moved.moves,
        work: moved.work,
        sweep,
    };
    (moved.comm, moving)
}

/// How far ahead in a node's adjacency [`one_level`] asks for a neighbour's
/// community to be fetched into cache.
pub(super) const PREFETCH: usize = 16;

/// One local-moving phase in parallel sub-rounds (#387), returning a
/// contiguous `0..k` community label per node.
///
/// The level's seeded visit order (the one [`one_level`] starts from) is cut
/// into [`RUNS`] runs of equal length. A sweep takes the runs in turn. In each,
/// every active node of the run picks its best community in parallel against
/// the state (`comm`, `tot`, community sizes) as it was when the run started,
/// writing nothing; the moves are then applied in run order on one thread
/// (`comm`, `tot` and sizes); and, in parallel, the neighbours of the movers
/// outside their new community are marked active (setting a flag is the same
/// in any order) and the run's change in intra-community weight is summed.
/// Each node's arithmetic is [`one_level`]'s: weights summed in adjacency
/// order, candidates scanned in ascending community id, the same `1e-12` rule.
///
/// Nodes of one run decide on stale state, so two single-node communities could
/// swap places for ever: a single node may only join another single node of
/// the same run with a lower community id (the rule of Lu, Halappanavar and
/// Kalyanaraman's Grappolo). A single node in another run decides on the state
/// this run leaves, so it needs no guard.
///
/// Deterministic on any thread count: the runs depend only on the node count,
/// the seed and [`RUNS`]; a decision reads only state frozen at the start of
/// its run; and every float sum has a fixed order (per node; `tot` in run
/// order; the gain in fixed chunks of [`MARK_CHUNK`] movers, in order). Which
/// thread marks a node active does not matter, and each run's active nodes are
/// taken in run order.
///
/// Each run keeps a list of the nodes activated in it, so late sweeps touch
/// only those. Each worker sums a node's weights in a small table sized to the
/// node's degree ([`Tally`]), not in a dense array per thread.
///
/// A level stops after a sweep that moves no node, raises modularity by less
/// than the pace's threshold, or moves fewer than one node in
/// [`MIN_MOVED_SHARE`]; or after the pace's `max_sweeps` sweeps. The gain is
/// the sweep's real change in modularity, not the sum of the movers' gains
/// against stale state: two nodes that each join the other's community (or a
/// handful that keep trading places) estimate a gain every sweep and make none,
/// and the real gain stops them.
///
/// With `level`, `graph` is compact (see [`louvain_over`]): the runs are cut
/// from the full level's order, isolated nodes included, and each holds the
/// linked nodes that fall in it. An isolated node never moves and nothing moves
/// to it, and compact ids keep the order of node ids, so the compact level
/// makes the full level's moves, in the same order.
#[cfg(test)]
fn one_level_parallel(
    graph: &Graph,
    resolution: f64,
    seed: u64,
    level: Option<&Linked>,
    pace: Pace,
) -> Vec<u32> {
    one_level_parallel_gain(graph, resolution, seed, level, pace).0
}

/// [`one_level_parallel`], with the modularity it gained.
fn one_level_parallel_gain(
    graph: &Graph,
    resolution: f64,
    seed: u64,
    level: Option<&Linked>,
    pace: Pace,
) -> (Vec<u32>, f64) {
    by_weights!(&graph.weights, ws => {
        one_level_parallel_in(graph, ws, resolution, seed, level, pace)
    })
}

/// [`one_level_parallel`] over the graph's weights `ws`, one copy per weight
/// type.
fn one_level_parallel_in<W: Weight>(
    graph: &Graph,
    ws: &[W],
    resolution: f64,
    seed: u64,
    level: Option<&Linked>,
    pace: Pace,
) -> (Vec<u32>, f64) {
    let n = graph.n();
    let n_full = level.map_or(n, Linked::n);
    // The visit order of the working graph's nodes, where each run starts in
    // it (`RUNS + 1` boundaries), and each node's place in it.
    let (order, bounds) = sub_rounds(n_full, seed, level, RUNS);
    let place = places(&order);

    let mut comm: Vec<u32> = (0..n as u32).collect();
    let mut tot: Vec<f64> = graph.k.clone();
    let mut size: Vec<u32> = vec![1; n];
    let active: Vec<AtomicBool> = (0..n).map(|_| AtomicBool::new(true)).collect();
    // The places (in `order`) of the nodes activated in each run since it
    // last ran.
    let mut listed: Vec<Vec<u32>> = vec![Vec::new(); RUNS];
    let tallies: Vec<Mutex<Tally>> = (0..current_num_threads().max(1))
        .map(|_| Mutex::new(Tally::default()))
        .collect();

    // The community each mover of the current run left, by its place in the
    // run (`EMPTY` for a node that did not move).
    let longest = bounds.windows(2).map(|w| w[1] - w[0]).max().unwrap_or(0);
    let mut left: Vec<u32> = vec![EMPTY; longest];
    let (m2, res) = (graph.m2, resolution);

    let (mut sweeps, mut gained) = (0usize, 0.0f64);
    loop {
        // The sweep's modularity gain, exactly (not the movers' estimates
        // against stale state): the change in intra-community weight, in
        // ordered pairs, and in the sum of squared community totals.
        let (mut intra, mut squares, mut moved) = (0.0f64, 0.0f64, 0usize);
        for r in 0..RUNS {
            let (lo, hi) = (bounds[r], bounds[r + 1]);
            let mut list = std::mem::take(&mut listed[r]);
            if lo == hi {
                continue;
            }
            // Decide, in parallel, against the state at the start of the run:
            // each active node of the run, in run order, and keep the movers
            // with their new community. A decided node is no longer active
            // (nothing marks nodes while the run decides).
            let movers: Vec<(u32, u32)> = {
                let state = (comm.as_slice(), tot.as_slice(), size.as_slice());
                let pick = |u: u32| {
                    let flag = &active[u as usize];
                    if !flag.load(Relaxed) {
                        return None;
                    }
                    flag.store(false, Relaxed);
                    let mut tally = tallies[worker_index() % tallies.len()]
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let same_run = |v: u32| (lo..hi).contains(&(place[v as usize] as usize));
                    let c = decide(graph, ws, state, res, u, &mut tally, same_run);
                    (c != state.0[u as usize]).then_some((u, c))
                };
                if sweeps == 0 || list.len() * DENSE_RUN >= hi - lo {
                    order[lo..hi].par_iter().filter_map(|&u| pick(u)).collect()
                } else {
                    list.sort_unstable();
                    for i in list.iter_mut() {
                        *i = order[*i as usize];
                    }
                    list.par_iter().filter_map(|&u| pick(u)).collect()
                }
            };
            drop(list);
            if movers.is_empty() {
                continue;
            }

            // Apply, in run order, on one thread.
            for &(u, c) in &movers {
                let ci = comm[u as usize];
                let ku = graph.k[u as usize];
                let (from, to) = (tot[ci as usize], tot[c as usize]);
                tot[ci as usize] = from - ku;
                tot[c as usize] = to + ku;
                squares += (from - ku) * (from - ku) - from * from;
                squares += (to + ku) * (to + ku) - to * to;
                size[ci as usize] -= 1;
                size[c as usize] += 1;
                comm[u as usize] = c;
                left[place[u as usize] as usize - lo] = ci;
            }
            moved += movers.len();

            // Mark the movers' neighbours outside their new community, in
            // parallel (each node woken is listed once, in its own run), and
            // sum the change in intra-community weight over the movers' edges:
            // in fixed chunks of movers, each in adjacency order, the chunks
            // in order.
            let (comm_r, active_r, place_r, left_r) = (&comm, &active, &place, &left);
            // The community a node of this run left, if it moved in it.
            let moved_from = |v: u32| {
                let i = place_r[v as usize] as usize;
                (lo..hi)
                    .contains(&i)
                    .then(|| left_r[i - lo])
                    .filter(|&c| c != EMPTY)
            };
            let marked: Vec<(Vec<u32>, f64)> = movers
                .par_chunks(MARK_CHUNK)
                .map(|chunk| {
                    let (mut woken, mut delta) = (Vec::new(), 0.0f64);
                    for &(u, c) in chunk {
                        let ci = moved_from(u).expect("a mover");
                        let (nbrs, wts) = graph.neighbors(ws, u);
                        for (&v, &w) in nbrs.iter().zip(wts) {
                            let (cv, w) = (comm_r[v as usize], w.get());
                            // An edge to another mover is counted from both
                            // ends; any other, from this one for both.
                            let (bv, w) = match moved_from(v) {
                                Some(bv) => (bv, w),
                                None => (cv, 2.0 * w),
                            };
                            let (now, was) = (cv == c, bv == ci);
                            if now != was {
                                delta += if now { w } else { -w };
                            }
                            let flag = &active_r[v as usize];
                            if cv != c && !flag.load(Relaxed) && !flag.swap(true, Relaxed) {
                                woken.push(place_r[v as usize]);
                            }
                        }
                    }
                    (woken, delta)
                })
                .collect();
            for (woken, delta) in marked {
                intra += delta;
                for i in woken {
                    listed[run_of(&bounds, i as usize)].push(i);
                }
            }
            for &(u, _) in &movers {
                left[place[u as usize] as usize - lo] = EMPTY;
            }
        }
        sweeps += 1;
        let gain = intra / m2 - res * squares / (m2 * m2);
        gained += gain;
        if moved == 0
            || gain < pace.threshold
            || sweeps >= pace.max_sweeps
            || moved.saturating_mul(MIN_MOVED_SHARE) < n_full
        {
            break;
        }
    }
    (renumber(&comm), gained)
}

/// The best community for node `u` against `(comm, tot, size)` (its own when
/// it stays): the arithmetic of [`one_level`], with [`one_level_parallel`]'s
/// single-node guard.
#[inline]
fn decide<W: Weight>(
    graph: &Graph,
    ws: &[W],
    (comm, tot, size): (&[u32], &[f64], &[u32]),
    resolution: f64,
    u: u32,
    tally: &mut Tally,
    same_run: impl Fn(u32) -> bool,
) -> u32 {
    let ci = comm[u as usize];
    let ku = graph.k[u as usize];
    let (nbrs, wts) = graph.neighbors(ws, u);
    tally.begin(nbrs.len(), graph.n());
    for (&v, &w) in nbrs.iter().zip(wts) {
        tally.add(comm[v as usize], w.get(), v);
    }
    tally.touched.sort_unstable_by_key(|&(c, _, _)| c);
    let w_ci = tally
        .touched
        .binary_search_by_key(&ci, |&(c, _, _)| c)
        .map_or(0.0, |i| tally.vals[tally.touched[i].1 as usize]);
    let stay = w_ci - resolution * (tot[ci as usize] - ku) * ku / graph.m2;
    let (mut best_c, mut best_gain) = (ci, stay);
    let single = size[ci as usize] == 1;
    for &(c, slot, member) in &tally.touched {
        // Two single nodes deciding in the same run would swap for ever: only
        // the higher id may join the lower. (A single node's community is met
        // through its one member.)
        if c == ci || (single && c > ci && size[c as usize] == 1 && same_run(member)) {
            continue;
        }
        let g = tally.vals[slot as usize] - resolution * tot[c as usize] * ku / graph.m2;
        if g > best_gain + 1e-12 {
            best_gain = g;
            best_c = c;
        }
    }
    tally.end();
    best_c
}

/// A worker's scratch for [`decide`]: the weight from one node into each
/// neighbouring community. An open-addressing table sized to the node's degree
/// (twice it, to a power of two), or, for a hub whose table would be as large
/// as the graph, a dense array over community ids. Only the slots a node
/// touched are reset after it, so a worker holds the table of the largest
/// degree it has met, not 9 bytes for every node of the graph.
#[derive(Default)]
struct Tally {
    /// The community in each slot (`EMPTY` when free).
    keys: Vec<u32>,
    vals: Vec<f64>,
    /// The communities met, with their slots and the first neighbour met in
    /// each, in the order met.
    touched: Vec<(u32, u32, u32)>,
    /// `64 - log2(capacity)` of the table; 0 when dense.
    shift: u32,
}

const EMPTY: u32 = u32::MAX;

impl Tally {
    /// Ready the table for a node of `degree` neighbours among `n` communities.
    fn begin(&mut self, degree: usize, n: usize) {
        let cap = (2 * degree).next_power_of_two().max(16);
        let (len, shift) = if cap >= n {
            (n, 0)
        } else {
            (cap, 64 - cap.trailing_zeros())
        };
        if self.keys.len() < len {
            self.keys.resize(len, EMPTY);
            self.vals.resize(len, 0.0);
        }
        self.shift = shift;
    }

    /// Add `w`, the weight of the edge to neighbour `v`, to community `c`'s.
    #[inline]
    fn add(&mut self, c: u32, w: f64, v: u32) {
        let slot = if self.shift == 0 {
            c as usize
        } else {
            let mask = (1usize << (64 - self.shift)) - 1;
            let mut i = (u64::from(c).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> self.shift) as usize;
            while self.keys[i] != EMPTY && self.keys[i] != c {
                i = (i + 1) & mask;
            }
            i
        };
        if self.keys[slot] == EMPTY {
            self.keys[slot] = c;
            self.vals[slot] = w;
            self.touched.push((c, slot as u32, v));
        } else {
            self.vals[slot] += w;
        }
    }

    /// Free the slots the node touched.
    fn end(&mut self) {
        for &(_, slot, _) in &self.touched {
            self.keys[slot as usize] = EMPTY;
        }
        self.touched.clear();
    }
}

/// An undirected, weighted working graph in flat CSR form (`u32` targets and
/// weights in parallel arrays). Self-loops are kept apart from the adjacency
/// so the weighted degree `k` can count them (twice, per convention) without
/// polluting the neighbour scan.
pub(super) struct Graph {
    /// Symmetric adjacency: edge `{u, v}` of weight `w` appears as `(v, w)` in
    /// `u`'s segment and `(u, w)` in `v`'s. Segment `u` is
    /// `offsets[u]..offsets[u + 1]`, sorted by neighbour id with no duplicates.
    pub(super) offsets: Vec<usize>,
    pub(super) targets: Vec<u32>,
    pub(super) weights: Weights,
    self_loop: Vec<f64>,
    /// Weighted degree: `Σ weights[segment i] + 2 · self_loop[i]`.
    pub(super) k: Vec<f64>,
    /// `2m` — total weighted degree over all nodes.
    pub(super) m2: f64,
    /// Every weight and self-loop is a non-negative integer and `m2 < 2^52`,
    /// so every sum [`Graph::aggregate`] forms (of these values and their
    /// halves) is exact, and the same in any order (#359).
    pub(super) exact: bool,
    /// How many neighbours each node has, when a segment may list one more
    /// than once: [`Weights::Counts`] hold a weight above 255 as several
    /// entries, side by side, that add up to it (URSA-249). `None`: one entry
    /// each.
    distinct: Option<Vec<u32>>,
}

/// The weights of a [`Graph`]'s adjacency slots (#450). An unweighted level 0
/// stores each slot's count of parallel edges in one byte, not eight: it is
/// 1, or 2 for a reciprocal pair, and rarely more. So does a level aggregated
/// from whole weights, most of which are small on a large graph (URSA-249). A
/// weight above 255 takes several entries ([`Graph::distinct`]). Every other
/// graph (inexact weights, a weighted level 0, or so many large weights that
/// splitting them takes over a quarter more entries) stores `f64`s.
///
/// A count reads as `count as f64`, the value an `f64` store holds for it, so
/// every sum sees the same operands in the same order: results are the same
/// bit for bit. The loops that read weights are generic over [`Weight`] and
/// chosen once per pass (`by_weights!`), so they stay monomorphic.
pub(super) enum Weights {
    Counts(Vec<u8>),
    Floats(Vec<f64>),
}

/// A slot weight as a [`Weights`] store holds it.
pub(super) trait Weight: Copy + Send + Sync + 'static {
    /// The weight, as every sum uses it.
    fn get(self) -> f64;
    /// Add `w` into `self` if the sum fits the store; `false` (and `self`
    /// unchanged) if it does not.
    fn merge(&mut self, w: Self) -> bool;
    /// How many entries hold the whole weight `w`.
    fn entries(w: f64) -> usize;
    /// The first of the entries that hold `w`, taken from it.
    fn take(w: &mut f64) -> Self;
}

impl Weight for u8 {
    #[inline(always)]
    fn get(self) -> f64 {
        f64::from(self)
    }
    #[inline(always)]
    fn merge(&mut self, w: Self) -> bool {
        match self.checked_add(w) {
            Some(sum) => {
                *self = sum;
                true
            }
            None => false,
        }
    }
    #[inline(always)]
    fn entries(w: f64) -> usize {
        (w as usize).div_ceil(u8::MAX as usize).max(1)
    }
    #[inline(always)]
    fn take(w: &mut f64) -> Self {
        let part = w.min(f64::from(u8::MAX));
        *w -= part;
        part as u8
    }
}

impl Weight for f64 {
    #[inline(always)]
    fn get(self) -> f64 {
        self
    }
    #[inline(always)]
    fn merge(&mut self, w: Self) -> bool {
        *self += w;
        true
    }
    #[inline(always)]
    fn entries(_: f64) -> usize {
        1
    }
    #[inline(always)]
    fn take(w: &mut f64) -> Self {
        *w
    }
}

/// Split `0..n` into at most `parts` contiguous node ranges of roughly equal
/// segment volume under `offsets` (length `n + 1`), returned as `parts + 1`
/// boundaries. Only the work split depends on this; every node's result is
/// computed independently, so output never depends on `parts`.
pub(super) fn node_blocks(offsets: &[usize], parts: usize) -> Vec<usize> {
    let n = offsets.len() - 1;
    let total = offsets[n];
    let mut bounds = vec![0usize];
    for p in 1..parts {
        let target = total / parts * p;
        let b = offsets.partition_point(|&o| o < target).min(n);
        if b > *bounds.last().unwrap() {
            bounds.push(b);
        }
    }
    if *bounds.last().unwrap() < n || bounds.len() == 1 {
        bounds.push(n);
    }
    bounds
}

/// Carve `buf` into the consecutive pieces `[offsets[bounds[i]]..offsets[bounds[i + 1]]]`.
fn split_blocks<'a, T>(
    mut buf: &'a mut [T],
    offsets: &[usize],
    bounds: &[usize],
) -> Vec<&'a mut [T]> {
    let mut pieces = Vec::with_capacity(bounds.len() - 1);
    for w in bounds.windows(2) {
        let (head, rest) = buf.split_at_mut(offsets[w[1]] - offsets[w[0]]);
        pieces.push(head);
        buf = rest;
    }
    pieces
}

/// `from_topology`'s unweighted coalescing: each sorted segment of `targets`
/// (under `offsets`) has its runs of equal neighbours written over its front,
/// one entry per run, with the run's length as its weight in `ws` (laid out
/// under `new_offsets`). Blocks of nodes (`blocks`) run in parallel.
fn write_runs<W: Weight>(
    targets: &mut [u32],
    ws: &mut [W],
    (offsets, new_offsets): (&[usize], &[usize]),
    blocks: &[usize],
) {
    let block_ranges: Vec<(usize, usize)> = blocks.windows(2).map(|w| (w[0], w[1])).collect();
    split_blocks(targets, offsets, blocks)
        .into_par_iter()
        .zip(split_blocks(ws, new_offsets, blocks))
        .zip(block_ranges.par_iter())
        .for_each(|((ts, ws), &(lo, hi))| {
            let base = offsets[lo];
            let mut k = 0;
            for u in lo..hi {
                let (mut i, end) = (offsets[u] - base, offsets[u + 1] - base);
                while i < end {
                    let v = ts[i];
                    let run = ts[i..end].iter().take_while(|&&x| x == v).count();
                    i += run;
                    // At most `run` entries, over those just read.
                    let mut left = run as f64;
                    for _ in 0..W::entries(left) {
                        ts[k] = v;
                        ws[k] = W::take(&mut left);
                        k += 1;
                    }
                }
            }
        });
}

/// [`Graph::aggregate_owned`]'s first step, in place: each node's segment
/// (under `offsets`) has its neighbours relabelled to their communities,
/// edges inside its own community folded into its self-loop, and the rest
/// coalesced over the segment's front, in the order the communities are met;
/// the segments are then moved down and the arrays shrunk. Returns the new
/// offsets.
///
/// Coalesced weights are summed in the store's own type. A one-byte count
/// that would pass 255 starts another entry for the same community instead
/// (#450): a node's segment may then list a community more than once, which
/// [`Graph::collapse`] sums like any other entry, and since every weight is
/// a whole number (the graph is [`exact`](Graph::exact)) the sums come out the
/// same. A segment never grows: each entry written takes one read before it.
///
/// A worker keeps where in the segment it last wrote each community. That is
/// never cleared: it holds if the segment has the community there.
fn fold_segments<W: Weight>(
    offsets: &[usize],
    targets: &mut Vec<u32>,
    weights: &mut Vec<W>,
    self_loop: &mut [f64],
    comm: &[u32],
    c: usize,
) -> Vec<usize> {
    let n = self_loop.len();
    let bounds = node_blocks(offsets, 4 * current_num_threads());
    let last: Vec<Mutex<Vec<u32>>> = (0..current_num_threads().max(1))
        .map(|_| Mutex::default())
        .collect();
    let ranges: Vec<(usize, usize)> = bounds.windows(2).map(|w| (w[0], w[1])).collect();
    let lens: Vec<usize> = split_blocks(targets, offsets, &bounds)
        .into_par_iter()
        .zip(split_blocks(weights, offsets, &bounds))
        .zip(split_at_bounds(self_loop, &bounds))
        .zip(ranges.par_iter())
        .map(|(((ts, ws), loops), &(lo, hi))| {
            let mut last = last[worker_index() % last.len()]
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            last.resize(c, 0);
            let base = offsets[lo];
            let mut lens = Vec::with_capacity(hi - lo);
            let mut k = 0;
            for u in lo..hi {
                let cu = comm[u];
                let first = k;
                for i in offsets[u] - base..offsets[u + 1] - base {
                    if let Some(&ahead) = ts.get(i + PREFETCH) {
                        prefetch(comm, ahead as usize);
                    }
                    let (cv, w) = (comm[ts[i] as usize], ws[i]);
                    if cv == cu {
                        loops[u - lo] += w.get() / 2.0;
                        continue;
                    }
                    // `k <= i`: the entry is read before it is written.
                    let at = first + last[cv as usize] as usize;
                    if !(at < k && ts[at] == cv && ws[at].merge(w)) {
                        ts[k] = cv;
                        ws[k] = w;
                        last[cv as usize] = (k - first) as u32;
                        k += 1;
                    }
                }
                lens.push(k - first);
            }
            lens
        })
        .collect::<Vec<_>>()
        .concat();
    let mut new_offsets = vec![0usize; n + 1];
    for u in 0..n {
        new_offsets[u + 1] = new_offsets[u] + lens[u];
    }
    drop(lens);
    for w in bounds.windows(2) {
        let (from, to) = (offsets[w[0]], new_offsets[w[0]]);
        let len = new_offsets[w[1]] - to;
        targets.copy_within(from..from + len, to);
        weights.copy_within(from..from + len, to);
    }
    let total = new_offsets[n];
    targets.truncate(total);
    targets.shrink_to_fit();
    weights.truncate(total);
    weights.shrink_to_fit();
    new_offsets
}

/// Carve `buf` into the consecutive pieces `[bounds[i]..bounds[i + 1]]`.
pub(super) fn split_at_bounds<'a, T>(mut buf: &'a mut [T], bounds: &[usize]) -> Vec<&'a mut [T]> {
    let mut pieces = Vec::with_capacity(bounds.len() - 1);
    for w in bounds.windows(2) {
        let (head, rest) = buf.split_at_mut(w[1] - w[0]);
        pieces.push(head);
        buf = rest;
    }
    pieces
}

/// Calls `f(v, row)` for each out-slot of node `uo` in `out`: its neighbour,
/// and its edge row from `ids` (0 without them), in slot order, decoding a
/// compressed segment as it goes (#173).
#[inline(always)]
fn each_slot(out: &Adjacency, ids: Option<&[u32]>, uo: u32, mut f: impl FnMut(u32, u32)) {
    let lo = out.offsets[uo as usize] as usize;
    let mut i = 0;
    out.for_each_neighbor(uo, |v| {
        f(v, ids.map_or(0, |ids| ids[lo + i]));
        i += 1;
    });
}

impl Graph {
    pub(super) fn n(&self) -> usize {
        self.self_loop.len()
    }

    /// How many neighbours node `u` has.
    #[inline(always)]
    pub(super) fn degree(&self, u: u32) -> usize {
        match &self.distinct {
            Some(distinct) => distinct[u as usize] as usize,
            None => self.offsets[u as usize + 1] - self.offsets[u as usize],
        }
    }

    /// The degrees of all nodes, added up: twice the edges.
    pub(super) fn n_slots(&self) -> usize {
        match &self.distinct {
            Some(distinct) => distinct.par_iter().map(|&d| d as usize).sum(),
            None => self.targets.len(),
        }
    }

    /// The modularity of the partition `comm` (each node its own community
    /// when `None`) at `resolution`. For [`trace`] only: summed in no fixed
    /// order.
    fn modularity(&self, comm: Option<&[u32]>, resolution: f64) -> f64 {
        if self.m2 == 0.0 {
            return 0.0;
        }
        let label = |u: usize| comm.map_or(u as u32, |c| c[u]);
        let inside: f64 = by_weights!(&self.weights, ws => {
            (0..self.n())
                .into_par_iter()
                .map(|u| {
                    let (nbrs, wts) = self.neighbors(ws, u as u32);
                    let cu = label(u);
                    let within: f64 = nbrs
                        .iter()
                        .zip(wts.iter())
                        .filter(|(&v, _)| label(v as usize) == cu)
                        .map(|(_, w)| w.get())
                        .sum();
                    within + 2.0 * self.self_loop[u]
                })
                .sum()
        });
        let c = comm.map_or(self.n(), |c| {
            c.iter().copied().max().map_or(0, |m| m as usize + 1)
        });
        let mut tot = vec![0.0f64; c];
        for (u, &k) in self.k.iter().enumerate() {
            tot[label(u) as usize] += k;
        }
        let spread: f64 = tot.iter().map(|t| (t / self.m2) * (t / self.m2)).sum();
        inside / self.m2 - resolution * spread
    }

    /// Node `u`'s neighbours and their weights, read from `ws` (this graph's
    /// weight store, as `by_weights!` gives it).
    #[inline]
    pub(super) fn neighbors<'a, W>(&'a self, ws: &'a [W], u: u32) -> (&'a [u32], &'a [W]) {
        let (s, e) = (self.offsets[u as usize], self.offsets[u as usize + 1]);
        (&self.targets[s..e], &ws[s..e])
    }

    /// Every slot's weight as an `f64` (tests compare graphs by them).
    #[cfg(test)]
    fn weight_values(&self) -> Vec<f64> {
        by_weights!(&self.weights, ws => ws.iter().map(|w| w.get()).collect())
    }

    /// Build the initial undirected working graph. `weights` (per edge row, gathered
    /// via `edge_ids`) sets each edge's weight; `None` uses unit weights.
    ///
    /// The dominant (level-0) graph is built by counting sort rather than one
    /// `HashMap` per node: each non-self edge `(u, v, w)` scatters `(v, w)` into
    /// `u`'s segment and `(u, w)` into `v`'s, then each segment is sorted by
    /// neighbour id and parallel edges coalesced (weights summed) in place. Sorted
    /// segments make the neighbour order, and with it every weighted sum,
    /// deterministic.
    ///
    /// Memory (#352): the scatter buffers become the final CSR arrays, compacted
    /// in place, so the adjacency is never held twice. Targets and weights are
    /// separate arrays (12 bytes an entry, not a padded 16), and an unweighted
    /// run scatters targets alone (4 bytes) and derives each weight from the
    /// count of parallel edges, which it stores in one byte (#450, see
    /// [`Weights`]): 5 bytes an entry instead of 12.
    ///
    /// The histogram and scatter run over contiguous chunks of source nodes in
    /// parallel. Each chunk's per-node counts become its base cursor into every
    /// segment, so a segment receives its entries in exactly the order a serial
    /// row-order pass would produce, whatever the chunking (the same scheme as
    /// `Adjacency::transpose`).
    ///
    /// With `linked`, the graph is over the linked nodes only, in node order
    /// (compact ids keep the order of node ids, so every segment sorts and sums
    /// as it would in the full graph).
    pub(super) fn from_topology(
        topo: &Topology,
        weights: Option<&[f64]>,
        mask: Option<&EdgeMask>,
        linked: Option<&Linked>,
    ) -> Graph {
        let n = linked.map_or(topo.n_nodes(), Linked::len);
        // The node of compact node `u`, and the compact node of node `v`.
        let node = |u: u32| linked.map_or(u, |l| l.nodes()[u as usize]);
        let at = |v: u32| linked.map_or(v, |l| l.compact(v));
        let out = topo.out();
        let m = out.n_slots();
        // Under a subgraph mask, only kept edges enter the working graph. The
        // histogram and scatter below share this predicate so segment sizes match.
        let keep = |e: u32| mask.is_none_or(|m| m.keep(e));
        // Each out-slot of node `uo`: its neighbour, and its edge row when a
        // mask or a weight reads it. Without either, the edge ids are never
        // read, so never built (#170); the row then reads as 0, unused.
        let ids = (mask.is_some() || weights.is_some()).then(|| &out.edge_ids[..]);

        // Source-node chunks of roughly equal out-slot count. Chunk count is capped
        // by mean degree, as in `transpose`, so the per-chunk histograms (n u32s
        // each) stay within a small multiple of the edge list.
        const PARALLEL_MIN_EDGES: usize = 1 << 16;
        let threads = current_num_threads();
        let n_chunks = if m < PARALLEL_MIN_EDGES || threads <= 1 || in_worker() {
            1
        } else {
            threads.min((m / n.max(1)).max(4))
        };
        let out_offsets: Vec<usize> = match linked {
            None => out.offsets.iter().map(|&o| o as usize).collect(),
            Some(l) => std::iter::once(0)
                .chain(l.nodes().iter().scan(0usize, |acc, &v| {
                    *acc += out.degree(v) as usize;
                    Some(*acc)
                }))
                .collect(),
        };
        let chunks = node_blocks(&out_offsets, n_chunks);
        let ranges: Vec<(usize, usize)> = chunks.windows(2).map(|w| (w[0], w[1])).collect();

        // Pass 1: per-chunk degree histogram; every non-self edge counts toward
        // both endpoints.
        let hist = |&(lo, hi): &(usize, usize)| {
            let mut h = vec![0u32; n];
            for u in lo as u32..hi as u32 {
                let uo = node(u);
                each_slot(out, ids, uo, |v, e| {
                    let v = at(v);
                    if keep(e) && u != v {
                        h[u as usize] += 1;
                        h[v as usize] += 1;
                    }
                });
            }
            h
        };
        let mut hists: Vec<Vec<u32>> = ranges.par_iter().map(hist).collect();
        let mut offsets = vec![0usize; n + 1];
        for u in 0..n {
            offsets[u + 1] = offsets[u] + hists.iter().map(|h| h[u] as usize).sum::<usize>();
        }
        // Each chunk's histogram becomes its cursor into every segment, relative
        // to the segment start (a node's degree is at most `m`, so `u32` holds it).
        let mut running = vec![0u32; n];
        for h in hists.iter_mut() {
            for (slot, run) in h.iter_mut().zip(running.iter_mut()) {
                let cnt = *slot;
                *slot = *run;
                *run += cnt;
            }
        }
        drop(running);

        // Pass 2: scatter each edge into both endpoints' segments, and sum
        // self-loops (a node's own, so chunk-local). Positions are disjoint across
        // chunks (the cursors partition each segment), so writes never overlap;
        // the pointers cross threads as plain addresses, as in `transpose`.
        //
        // Targets and weights go to separate arrays (#352): a `(u32, f64)` pair
        // pads to 16 bytes, two arrays take 12. An unweighted run stores no
        // weights at all: every weight is 1.0, so a coalesced weight is the
        // number of entries a segment has for that neighbour, counted in pass 3.
        let total = offsets[n];
        let mut targets = vec![0u32; total];
        let mut wts: Vec<f64> = vec![0.0; if weights.is_some() { total } else { 0 }];
        let (t_addr, w_addr) = (targets.as_mut_ptr() as usize, wts.as_mut_ptr() as usize);
        let scatter = |(&(lo, hi), mut cur): (&(usize, usize), Vec<u32>)| {
            let mut loops = vec![0.0f64; hi - lo];
            for u in lo as u32..hi as u32 {
                let uo = node(u);
                each_slot(out, ids, uo, |v, e| {
                    if !keep(e) {
                        return;
                    }
                    let v = at(v);
                    let w = weights.map_or(1.0, |ws| ws[e as usize]);
                    if u == v {
                        loops[u as usize - lo] += w;
                        return;
                    }
                    for (a, b) in [(u, v), (v, u)] {
                        let pos = offsets[a as usize] + cur[a as usize] as usize;
                        cur[a as usize] += 1;
                        // SAFETY: `pos < total` and is claimed by exactly one
                        // (chunk, slot); `targets` and `wts` (of length
                        // `total` when weighted) outlive the loop.
                        unsafe {
                            *(t_addr as *mut u32).add(pos) = b;
                            if weights.is_some() {
                                *(w_addr as *mut f64).add(pos) = w;
                            }
                        }
                    }
                });
            }
            loops
        };
        let self_loop: Vec<f64> = ranges
            .par_iter()
            .zip(hists)
            .map(scatter)
            .collect::<Vec<_>>()
            .concat();

        // Pass 3: sort each segment by neighbour id and coalesce parallel edges,
        // writing the coalesced entries to the front of their block, in place.
        let blocks = node_blocks(&offsets, 4 * threads);
        let block_ranges: Vec<(usize, usize)> = blocks.windows(2).map(|w| (w[0], w[1])).collect();
        let lens: Vec<usize>;
        let new_offsets: Vec<usize>;
        // An unweighted run's weights, written at their final places.
        let mut counted: Option<Weights> = None;
        let mut distinct: Option<Vec<u32>> = None;
        let lens_to_offsets = |lens: &[usize]| {
            let mut o = vec![0usize; n + 1];
            for u in 0..n {
                o[u + 1] = o[u] + lens[u];
            }
            o
        };
        if weights.is_some() {
            // Each segment is sorted as `(u32, f64)` pairs in a per-worker
            // scratch buffer (a segment's worth, not the edge list's), with the
            // same unstable sort as ever: the order it leaves parallel edges in
            // is the order their weights are summed, so this keeps every sum
            // bit for bit.
            lens = split_blocks(&mut targets, &offsets, &blocks)
                .into_par_iter()
                .zip(split_blocks(&mut wts, &offsets, &blocks))
                .zip(block_ranges.par_iter())
                .map_init(
                    Vec::new,
                    |scratch: &mut Vec<(u32, f64)>, ((ts, ws), &(lo, hi))| {
                        let base = offsets[lo];
                        let mut lens = Vec::with_capacity(hi - lo);
                        let mut k = 0;
                        for u in lo..hi {
                            let seg = offsets[u] - base..offsets[u + 1] - base;
                            scratch.clear();
                            scratch.extend(
                                ts[seg.clone()].iter().copied().zip(ws[seg].iter().copied()),
                            );
                            scratch.sort_unstable_by_key(|&(v, _)| v);
                            let mut len = 0;
                            for i in 0..scratch.len() {
                                if len > 0 && scratch[len - 1].0 == scratch[i].0 {
                                    scratch[len - 1].1 += scratch[i].1;
                                } else {
                                    scratch[len] = scratch[i];
                                    len += 1;
                                }
                            }
                            // `k` never passes the segment's start, which is read.
                            for &(v, w) in &scratch[..len] {
                                ts[k] = v;
                                ws[k] = w;
                                k += 1;
                            }
                            lens.push(len);
                        }
                        lens
                    },
                )
                .collect::<Vec<_>>()
                .concat();
            new_offsets = lens_to_offsets(&lens);
        } else {
            // Sort, and count the distinct neighbours, and the entries that their
            // edges take as one-byte counts.
            let counts: Vec<(Vec<u32>, Vec<usize>)> = split_blocks(&mut targets, &offsets, &blocks)
                .into_par_iter()
                .zip(block_ranges.par_iter())
                .map(|(ts, &(lo, hi))| {
                    let base = offsets[lo];
                    let (mut each, mut split) =
                        (Vec::with_capacity(hi - lo), Vec::with_capacity(hi - lo));
                    for u in lo..hi {
                        let seg = &mut ts[offsets[u] - base..offsets[u + 1] - base];
                        seg.sort_unstable();
                        let (mut neighbors, mut entries) = (0u32, 0usize);
                        for run in seg.chunk_by(|a, b| a == b) {
                            neighbors += 1;
                            entries += <u8 as Weight>::entries(run.len() as f64);
                        }
                        each.push(neighbors);
                        split.push(entries);
                    }
                    (each, split)
                })
                .collect();
            let neighbors: usize = (counts.iter().flat_map(|c| &c.0))
                .map(|&d| d as usize)
                .sum();
            let entries: usize = counts.iter().flat_map(|c| &c.1).sum();
            let bytes = few_split(entries, neighbors);
            lens = match bytes {
                true => counts.iter().flat_map(|c| &c.1).copied().collect(),
                false => (counts.iter().flat_map(|c| &c.0))
                    .map(|&d| d as usize)
                    .collect(),
            };
            if bytes && entries > neighbors {
                distinct = Some(counts.into_iter().flat_map(|c| c.0).collect());
            }
            new_offsets = lens_to_offsets(&lens);
            // Each run of equal neighbours becomes one entry whose weight is
            // the run's length: the sum of that many 1.0s, exactly. One byte
            // holds it (#450), or for a run longer than 255, several entries do
            // (URSA-249): two nodes with that many edges between them, as in the
            // full Bluesky graph, do not make every other weight take eight.
            let (old, new) = ((offsets.as_slice(), new_offsets.as_slice()), &blocks);
            counted = Some(if bytes {
                let mut ws = vec![0u8; new_offsets[n]];
                write_runs(&mut targets, &mut ws, old, new);
                Weights::Counts(ws)
            } else {
                let mut ws = vec![0.0f64; new_offsets[n]];
                write_runs(&mut targets, &mut ws, old, new);
                Weights::Floats(ws)
            });
        }
        drop(lens);

        // Pass 4: move each block's coalesced entries down to their place in
        // the final CSR, in block order (a block's destination never passes
        // its own start, so nothing unread is overwritten), and give back the
        // tail. The final arrays are the scatter buffers themselves, so the
        // build never holds a second copy of the adjacency.
        let new_total = new_offsets[n];
        for w in blocks.windows(2) {
            let (from, to) = (offsets[w[0]], new_offsets[w[0]]);
            let len = new_offsets[w[1]] - to;
            targets.copy_within(from..from + len, to);
            if weights.is_some() {
                wts.copy_within(from..from + len, to);
            }
        }
        targets.truncate(new_total);
        targets.shrink_to_fit();
        wts.truncate(new_total);
        wts.shrink_to_fit();
        drop(offsets);
        let store = counted.unwrap_or(Weights::Floats(wts));
        let mut graph = Graph::finalize(new_offsets, targets, store, self_loop, false);
        graph.exact = graph.is_exact();
        graph.distinct = distinct;
        graph
    }

    /// Whether every weight and self-loop is a non-negative integer and `m2 <
    /// 2^52`: then each sum `aggregate` forms is of multiples of ½ below
    /// `2^52`, all exact, so its order cannot change a bit. An unweighted
    /// graph always is (its weights count parallel edges).
    fn is_exact(&self) -> bool {
        let whole = |x: &f64| *x >= 0.0 && x.fract() == 0.0;
        self.m2 < (1u64 << 52) as f64
            && match &self.weights {
                Weights::Counts(_) => true,
                Weights::Floats(ws) => ws.par_iter().all(whole),
            }
            && self.self_loop.par_iter().all(whole)
    }

    /// Collapse each community into a super-node: an [`exact`](Graph::exact)
    /// graph by half ([`Graph::collapse_half`]), any other by
    /// [`Graph::collapse`], whose sums run in a fixed order.
    pub(super) fn aggregate(&self, comm: &[u32], c: usize) -> Graph {
        if self.exact {
            return self.collapse_half(comm, c, |v| comm[v as usize]).mirrored();
        }
        self.collapse(comm, c, |v| comm[v as usize])
    }

    /// [`Graph::aggregate`], consuming the graph so that, when it is
    /// [`exact`](Graph::exact), most of it is given back before the
    /// aggregated graph is allocated (#359).
    ///
    /// Each node's segment is first collapsed in place: its neighbours are
    /// relabelled to their communities, edges inside its own community are
    /// folded into its self-loop, and the rest are coalesced, one
    /// entry per neighbouring community, written over the segment's front.
    /// The segments are then moved down (as in `from_topology`'s pass 4) and
    /// the arrays shrunk, so only one entry per (node, neighbouring
    /// community) is held while the aggregated graph is built from them (one
    /// per 255 of weight, for one-byte counts: see [`fold_segments`]). The
    /// sums are grouped differently (per node first), which changes nothing
    /// when every one of them is exact; an inexact graph takes the plain
    /// path, which sums in the one fixed order.
    pub(super) fn aggregate_owned(mut self, comm: &[u32], c: usize) -> Graph {
        if !self.exact {
            // Only the degrees can go first: aggregating never reads them.
            self.k = Vec::new();
            return self.aggregate(comm, c);
        }
        let Graph {
            offsets,
            mut targets,
            mut weights,
            mut self_loop,
            k,
            ..
        } = self;
        drop(k);
        let new_offsets = by_weights!(&mut weights, ws => {
            fold_segments(&offsets, &mut targets, ws, &mut self_loop, comm, c)
        });
        drop(offsets);
        // Neighbours are communities now, and no edge is inside one. (With
        // one-byte counts a community can be listed more than once; see
        // `fold_segments`.)
        let by_node = Graph {
            offsets: new_offsets,
            targets,
            weights,
            self_loop,
            k: Vec::new(),
            m2: 0.0,
            exact: true,
            distinct: None,
        };
        let half = by_node.collapse_half(comm, c, |cv| cv);
        drop(by_node);
        half.mirrored()
    }

    /// The aggregation of a graph whose sums depend on their order: node `u`
    /// joins community `comm[u]`, and a neighbour `v` counts toward community
    /// `label(v)`. The aggregated graph stores `f64` weights.
    ///
    /// Each community's members are visited in ascending node order, summing edge
    /// weights into a dense per-community accumulator; its neighbours come out
    /// sorted by community id. Every float sum therefore runs in a fixed order.
    /// Communities are independent, so contiguous blocks of them are built in
    /// parallel, each worker with one scratch accumulator reused across its
    /// communities.
    ///
    /// Memory (#359): this runs while `self` is still held, so it is sized
    /// exactly rather than grown. A counting pass finds each community's number
    /// of distinct neighbouring communities (and its self-loop), which gives
    /// the final offsets; the adjacency is then written straight into its final
    /// arrays, allocated once at their exact size, with no per-block buffers
    /// and no concatenation. The counting pass costs a second scan of `self`.
    fn collapse(&self, comm: &[u32], c: usize, label: impl Fn(u32) -> u32 + Sync) -> Graph {
        by_weights!(&self.weights, ws => self.collapse_in(ws, comm, c, label))
    }

    /// [`Graph::collapse`] over this graph's weights `store`, one copy per weight
    /// type.
    fn collapse_in<W: Weight>(
        &self,
        store: &[W],
        comm: &[u32],
        c: usize,
        label: impl Fn(u32) -> u32 + Sync,
    ) -> Graph {
        let (start, members) = members_of(comm, c);
        // Contiguous community blocks of roughly equal member count; the dense
        // scratch is per worker, not per block. Only the work split depends on
        // this: every community's result is computed on its own.
        let bounds = node_blocks(&start, 4 * current_num_threads());
        let blocks: Vec<(usize, usize)> = bounds.windows(2).map(|w| (w[0], w[1])).collect();

        // Pass 1: count each community's distinct neighbouring communities, and
        // sum its self-loop (in the same member and adjacency order as ever).
        let counted: Vec<(Vec<usize>, Vec<f64>)> = blocks
            .par_iter()
            .map_init(
                || (vec![false; c], Vec::<u32>::new()),
                |(seen, touched), &(lo, hi)| {
                    let mut lens = Vec::with_capacity(hi - lo);
                    let mut loops = Vec::with_capacity(hi - lo);
                    for cu in lo..hi {
                        let mut self_loop = 0.0f64;
                        for &u in &members[start[cu]..start[cu + 1]] {
                            self_loop += self.self_loop[u as usize];
                            let (nbrs, wts) = self.neighbors(store, u);
                            for (&v, &wt) in nbrs.iter().zip(wts) {
                                let cv = label(v) as usize;
                                if cv == cu {
                                    // Each intra-community edge is seen from both
                                    // endpoints, so halve to land one loop-weight
                                    // per undirected edge.
                                    self_loop += wt.get() / 2.0;
                                } else if !std::mem::replace(&mut seen[cv], true) {
                                    touched.push(cv as u32);
                                }
                            }
                        }
                        for &cv in touched.iter() {
                            seen[cv as usize] = false;
                        }
                        lens.push(touched.len());
                        touched.clear();
                        loops.push(self_loop);
                    }
                    (lens, loops)
                },
            )
            .collect();
        let mut offsets = Vec::with_capacity(c + 1);
        offsets.push(0usize);
        let mut self_loop = Vec::with_capacity(c);
        for (lens, loops) in counted {
            for len in lens {
                offsets.push(offsets.last().unwrap() + len);
            }
            self_loop.extend(loops);
        }

        // Pass 2: sum each community's edge weights per neighbouring community
        // and write them, sorted by community id, into its exact place.
        let total = offsets[c];
        let mut targets = vec![0u32; total];
        let mut weights = vec![0.0f64; total];
        split_blocks(&mut targets, &offsets, &bounds)
            .into_par_iter()
            .zip(split_blocks(&mut weights, &offsets, &bounds))
            .zip(blocks.par_iter())
            .for_each_init(
                || (vec![0.0f64; c], vec![false; c], Vec::<u32>::new()),
                |(acc, seen, touched), ((ts, ws), &(lo, hi))| {
                    let mut k = 0;
                    for cu in lo..hi {
                        for &u in &members[start[cu]..start[cu + 1]] {
                            let (nbrs, wts) = self.neighbors(store, u);
                            for (&v, &wt) in nbrs.iter().zip(wts) {
                                let cv = label(v) as usize;
                                if cv != cu {
                                    if !std::mem::replace(&mut seen[cv], true) {
                                        touched.push(cv as u32);
                                    }
                                    acc[cv] += wt.get();
                                }
                            }
                        }
                        touched.sort_unstable();
                        for &cv in touched.iter() {
                            seen[cv as usize] = false;
                            ts[k] = cv;
                            ws[k] = std::mem::take(&mut acc[cv as usize]);
                            k += 1;
                        }
                        touched.clear();
                    }
                    debug_assert_eq!(k, ts.len());
                },
            );
        let weights = Weights::Floats(weights);
        Graph::finalize(offsets, targets, weights, self_loop, self.exact)
    }

    fn finalize(
        offsets: Vec<usize>,
        targets: Vec<u32>,
        weights: Weights,
        self_loop: Vec<f64>,
        exact: bool,
    ) -> Graph {
        let k: Vec<f64> = by_weights!(&weights, ws => {
            (0..self_loop.len())
                .into_par_iter()
                .map(|i| {
                    let seg = &ws[offsets[i]..offsets[i + 1]];
                    seg.iter().map(|w| w.get()).sum::<f64>() + 2.0 * self_loop[i]
                })
                .collect()
        });
        let m2 = k.iter().sum();
        Graph {
            offsets,
            targets,
            weights,
            self_loop,
            k,
            m2,
            exact,
            distinct: None,
        }
    }

    /// The aggregation of an [`exact`](Graph::exact) graph, `label` as
    /// [`Graph::collapse`]'s: each community's edges to those before it only.
    ///
    /// Memory (URSA-249): the weights of an exact graph add up to the same
    /// from either end, so half of the aggregated adjacency says all of it, and
    /// `self` can go before the other half is written ([`Half::mirrored`]).
    /// The weights are whole numbers, on a large graph nearly all of them small,
    /// so they are [`Weights::Counts`] unless splitting the larger ones would
    /// take many more entries.
    fn collapse_half(&self, comm: &[u32], c: usize, label: impl Fn(u32) -> u32 + Sync) -> Half {
        by_weights!(&self.weights, ws => self.collapse_half_in(ws, comm, c, label))
    }

    fn collapse_half_in<W: Weight>(
        &self,
        store: &[W],
        comm: &[u32],
        c: usize,
        label: impl Fn(u32) -> u32 + Sync,
    ) -> Half {
        let (start, members) = members_of(comm, c);
        let bounds = node_blocks(&start, 4 * current_num_threads());
        let blocks: Vec<(usize, usize)> = bounds.windows(2).map(|w| (w[0], w[1])).collect();
        // The weight from community `cu` into each before it, for those met,
        // and (returned) its self-loop.
        let weigh = |into: &mut [f64], met: &mut Vec<u32>, cu: usize| {
            let mut self_loop = 0.0f64;
            for &u in &members[start[cu]..start[cu + 1]] {
                self_loop += self.self_loop[u as usize];
                let (nbrs, wts) = self.neighbors(store, u);
                for (&v, &wt) in nbrs.iter().zip(wts) {
                    let cv = label(v);
                    match (cv as usize).cmp(&cu) {
                        std::cmp::Ordering::Less => {
                            tally(&mut into[cv as usize], met, cv, wt.get())
                        }
                        // Seen from both ends.
                        std::cmp::Ordering::Equal => self_loop += wt.get() / 2.0,
                        std::cmp::Ordering::Greater => {}
                    }
                }
            }
            self_loop
        };

        // Pass 1: how many communities before it each has edges to, how many
        // entries these take as counts, and its self-loop.
        type Counted = (Vec<(u32, usize)>, Vec<f64>, bool);
        let counted: Vec<Counted> = blocks
            .par_iter()
            .map_init(
                || (vec![UNMET; c], Vec::<u32>::new()),
                |(into, met), &(lo, hi)| {
                    let mut lens = Vec::with_capacity(hi - lo);
                    let mut loops = Vec::with_capacity(hi - lo);
                    let mut zero = false;
                    for cu in lo..hi {
                        loops.push(weigh(into, met, cu));
                        let (mut distinct, mut split) = (0u32, 0usize);
                        for cv in met.drain(..) {
                            let w = std::mem::replace(&mut into[cv as usize], UNMET);
                            zero |= w == 0.0;
                            distinct += 1;
                            split += <u8 as Weight>::entries(w);
                        }
                        lens.push((distinct, split));
                    }
                    (lens, loops, zero)
                },
            )
            .collect();
        let sizes = || counted.iter().flat_map(|(lens, ..)| lens);
        let distinct: usize = sizes().map(|l| l.0 as usize).sum();
        let split: usize = sizes().map(|l| l.1).sum();
        // A count is never 0: local moving takes one for an edge of some weight.
        let counts = few_split(split, distinct) && !counted.iter().any(|b| b.2);
        let mut offsets = Vec::with_capacity(c + 1);
        offsets.push(0usize);
        for &(distinct, split) in sizes() {
            let len = if counts { split } else { distinct as usize };
            offsets.push(offsets.last().unwrap() + len);
        }
        let self_loop: Vec<f64> = counted
            .into_iter()
            .flat_map(|(_, loops, _)| loops)
            .collect();

        // Pass 2: the same sums, written sorted by community id.
        let mut targets = vec![0u32; offsets[c]];
        let weights = if counts {
            let mut ws = vec![0u8; offsets[c]];
            write_half(&mut targets, &mut ws, &offsets, &bounds, &weigh);
            Weights::Counts(ws)
        } else {
            let mut ws = vec![0.0f64; offsets[c]];
            write_half(&mut targets, &mut ws, &offsets, &bounds, &weigh);
            Weights::Floats(ws)
        };
        Half {
            offsets,
            targets,
            weights,
            self_loop,
            split: counts && split > distinct,
        }
    }
}

/// Whether [`Weights::Counts`] that take `entries` entries for `neighbors`
/// neighbours, the larger weights in several, are worth it over `f64`s.
fn few_split(entries: usize, neighbors: usize) -> bool {
    entries <= neighbors + neighbors / 4
}

/// [`Graph::collapse_half`]'s second pass: each community's weights (`weigh`)
/// into those before it, sorted by community, at its place under `offsets`.
/// The blocks of communities (`bounds`) run in parallel.
fn write_half<W: Weight>(
    targets: &mut [u32],
    weights: &mut [W],
    offsets: &[usize],
    bounds: &[usize],
    weigh: &(impl Fn(&mut [f64], &mut Vec<u32>, usize) -> f64 + Sync),
) {
    let blocks: Vec<(usize, usize)> = bounds.windows(2).map(|w| (w[0], w[1])).collect();
    split_blocks(targets, offsets, bounds)
        .into_par_iter()
        .zip(split_blocks(weights, offsets, bounds))
        .zip(blocks.par_iter())
        .for_each_init(
            || (vec![UNMET; offsets.len() - 1], Vec::<u32>::new()),
            |(into, met), ((ts, ws), &(lo, hi))| {
                let mut k = 0;
                for cu in lo..hi {
                    weigh(into, met, cu);
                    met.sort_unstable();
                    for cv in met.drain(..) {
                        let mut w = std::mem::replace(&mut into[cv as usize], UNMET);
                        for _ in 0..W::entries(w) {
                            ts[k] = cv;
                            ws[k] = W::take(&mut w);
                            k += 1;
                        }
                    }
                }
                debug_assert_eq!(k, ts.len());
            },
        );
}

/// An [`exact`](Graph::exact) aggregated graph with each edge listed at the
/// later of its ends only: see [`Graph::collapse_half`].
struct Half {
    offsets: Vec<usize>,
    /// Each node's neighbours before it, ascending.
    targets: Vec<u32>,
    weights: Weights,
    self_loop: Vec<f64>,
    /// Whether some neighbour takes several entries ([`Graph::distinct`]).
    split: bool,
}

impl Half {
    /// The whole graph: each edge at both of its ends.
    fn mirrored(self) -> Graph {
        let Half {
            offsets,
            targets,
            weights,
            self_loop,
            split,
        } = self;
        let (offsets, targets, weights) = match weights {
            Weights::Counts(ws) => {
                let (offsets, targets, ws) = mirror(offsets, targets, ws);
                (offsets, targets, Weights::Counts(ws))
            }
            Weights::Floats(ws) => {
                let (offsets, targets, ws) = mirror(offsets, targets, ws);
                (offsets, targets, Weights::Floats(ws))
            }
        };
        let mut graph = Graph::finalize(offsets, targets, weights, self_loop, true);
        graph.distinct = split.then(|| {
            (0..graph.n())
                .into_par_iter()
                .map(|u| {
                    let own = &graph.targets[graph.offsets[u]..graph.offsets[u + 1]];
                    own.chunk_by(|a, b| a == b).count() as u32
                })
                .collect()
        });
        graph
    }
}

/// The adjacency that lists each edge at both ends, from `(offsets, targets,
/// weights)` that lists it at the later one: sorted segments, as those given.
///
/// A segment is the one given, all of it before the node, and then the nodes
/// after it that list it, which come in order when these are taken in order.
/// Contiguous blocks of nodes are filled in parallel, each reading the part of
/// every later segment that falls in it.
fn mirror<W: Weight + Default>(
    offsets: Vec<usize>,
    targets: Vec<u32>,
    weights: Vec<W>,
) -> (Vec<usize>, Vec<u32>, Vec<W>) {
    let n = offsets.len() - 1;
    let threads = current_num_threads().max(1);
    // How often each node is listed, counted over blocks of segments.
    let parts = node_blocks(&offsets, threads);
    let parts: Vec<(usize, usize)> = parts.windows(2).map(|w| (w[0], w[1])).collect();
    let hists: Vec<Vec<u32>> = parts
        .par_iter()
        .map(|&(lo, hi)| {
            let mut listed = vec![0u32; n];
            for &v in &targets[offsets[lo]..offsets[hi]] {
                listed[v as usize] += 1;
            }
            listed
        })
        .collect();
    let mut whole = vec![0usize; n + 1];
    for v in 0..n {
        let listed: usize = hists.iter().map(|h| h[v] as usize).sum();
        whole[v + 1] = whole[v] + (offsets[v + 1] - offsets[v]) + listed;
    }
    drop(hists);

    let mut ts = vec![0u32; whole[n]];
    let mut ws = vec![W::default(); whole[n]];
    let bounds = node_blocks(&whole, threads);
    let blocks: Vec<(usize, usize)> = bounds.windows(2).map(|w| (w[0], w[1])).collect();
    split_blocks(&mut ts, &whole, &bounds)
        .into_par_iter()
        .zip(split_blocks(&mut ws, &whole, &bounds))
        .zip(blocks.par_iter())
        .for_each(|((ts, ws), &(lo, hi))| {
            let base = whole[lo];
            let mut next: Vec<usize> = Vec::with_capacity(hi - lo);
            for u in lo..hi {
                let (from, to) = (offsets[u]..offsets[u + 1], whole[u] - base);
                next.push(to + from.len());
                ts[to..to + from.len()].copy_from_slice(&targets[from.clone()]);
                ws[to..to + from.len()].copy_from_slice(&weights[from]);
            }
            for u in lo + 1..n {
                let own = &targets[offsets[u]..offsets[u + 1]];
                if own.last().is_none_or(|&v| (v as usize) < lo) {
                    continue;
                }
                let first = own.partition_point(|&v| (v as usize) < lo);
                for (i, &v) in own.iter().enumerate().skip(first) {
                    if v as usize >= hi {
                        break;
                    }
                    let at = &mut next[v as usize - lo];
                    ts[*at] = u as u32;
                    ws[*at] = weights[offsets[u] + i];
                    *at += 1;
                }
            }
        });
    (whole, ts, ws)
}

/// The members of each of the communities `comm` (`0..c`), ascending: community
/// `cu` has `members[start[cu]..start[cu + 1]]` of the `(start, members)`
/// returned. A counting sort.
fn members_of(comm: &[u32], c: usize) -> (Vec<usize>, Vec<u32>) {
    let mut start = vec![0usize; c + 1];
    for &cu in comm {
        start[cu as usize + 1] += 1;
    }
    for i in 0..c {
        start[i + 1] += start[i];
    }
    let mut members = vec![0u32; comm.len()];
    let mut cursor = start[..c].to_vec();
    for (u, &cu) in comm.iter().enumerate() {
        members[cursor[cu as usize]] = u as u32;
        cursor[cu as usize] += 1;
    }
    (start, members)
}

/// Relabel community ids (each `< comm.len()`) to a contiguous `0..k` by first
/// appearance.
pub(super) fn renumber(comm: &[u32]) -> Vec<u32> {
    let mut map = vec![u32::MAX; comm.len()];
    let mut next = 0u32;
    comm.iter()
        .map(|&c| {
            let slot = &mut map[c as usize];
            if *slot == u32::MAX {
                *slot = next;
                next += 1;
            }
            *slot
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::super::leiden::{leiden, LeidenObjective};

    use super::*;

    /// The compact run (#326) gives the full run's labels, values and order:
    /// unweighted and weighted, masked and not, over several seeds.
    #[test]
    fn compact_runs_give_the_full_labels() {
        use crate::algo::linked::testing::{sparse, weights, CASES};
        for &(seed, n, m) in CASES {
            let (t, mask) = sparse(seed, n, m);
            let w = weights(seed, m);
            for mask in [None, Some(&mask)] {
                let linked = Linked::of(&t, mask);
                if linked.len() == 0 || linked.n_isolated() == 0 {
                    continue;
                }
                // Levels that end with the queue, and levels stopped mid-way
                // by the gain threshold or the work budget, whose stopping
                // point counts the isolated nodes' visits. Then parallel
                // levels (#387), whole and stopped after one or two sweeps.
                let short = |threshold, max_sweeps, sweep| Pace {
                    threshold,
                    max_sweeps,
                    sweep: Some(sweep),
                    parallel: false,
                };
                let par = |threshold, max_sweeps| Pace {
                    threshold,
                    max_sweeps,
                    sweep: None,
                    parallel: true,
                };
                let paces = [
                    PACE,
                    par(SWEEP_GAIN_THRESHOLD, MAX_SWEEPS),
                    short(1e-2, 64, n / 3 + 1),
                    short(-1.0, 2, n / 2 + 3),
                    short(-1.0, 3, 7),
                    par(1e-2, 64),
                    par(-1.0, 1),
                    par(-1.0, 2),
                ];
                for s in [None, Some(1), Some(77)] {
                    for (ws, res) in [(None, 1.0), (Some(w.as_slice()), 1.0), (None, 0.3)] {
                        for pace in paces.into_iter().take(if n > 5000 { 2 } else { 8 }) {
                            let full = louvain_over(&t, ws, mask, res, s, None, pace);
                            let compact =
                                louvain_over(&t, ws, mask, res, s, Some(linked.clone()), pace);
                            assert_eq!(
                                compact,
                                full,
                                "graph {seed}, masked {}, seed {s:?}, weighted {}, {pace:?}",
                                mask.is_some(),
                                ws.is_some()
                            );
                        }
                    }
                }
            }
        }
    }

    /// Two 4-cliques {0,1,2,3} and {4,5,6,7} joined by a single bridge 3-4.
    fn two_cliques() -> Topology {
        let mut src = Vec::new();
        let mut dst = Vec::new();
        for &(a, b) in &[
            (0, 1),
            (0, 2),
            (0, 3),
            (1, 2),
            (1, 3),
            (2, 3),
            (4, 5),
            (4, 6),
            (4, 7),
            (5, 6),
            (5, 7),
            (6, 7),
            (3, 4), // bridge
        ] {
            src.push(a);
            dst.push(b);
        }
        Topology::build(8, src, dst)
    }

    #[test]
    fn weighted_runs_are_reproducible_with_inexact_weights() {
        // Irrational-ish weights make float sums order-sensitive, so this pins the
        // aggregation order: every run must agree exactly.
        let n = 600u32;
        let (mut src, mut dst, mut w) = (Vec::new(), Vec::new(), Vec::new());
        for i in 0..6000u32 {
            let a = (i * 7) % n;
            let b = (a + 1 + (i * 13) % 40) % n; // local structure -> real communities
            src.push(a);
            dst.push(b);
            w.push(((i % 97) as f64 + 1.0).sqrt() / 3.0);
        }
        let t = Topology::build(n as usize, src, dst);
        let first = louvain_weighted(&t, &w, None, 1.0, Some(5), false);
        assert!(
            first.iter().max().unwrap() > &0,
            "found more than one community"
        );
        for _ in 0..5 {
            assert_eq!(louvain_weighted(&t, &w, None, 1.0, Some(5), false), first);
        }
    }

    #[test]
    fn recovers_two_communities() {
        let t = two_cliques();
        let comm = louvain(&t, None, 1.0, Some(1), false);
        assert!(comm[0] == comm[1] && comm[1] == comm[2] && comm[2] == comm[3]);
        assert!(comm[4] == comm[5] && comm[5] == comm[6] && comm[6] == comm[7]);
        assert_ne!(comm[0], comm[4]);
        // Contiguous labels: exactly two communities.
        let max = *comm.iter().max().unwrap();
        assert_eq!(max, 1);
    }

    #[test]
    fn deterministic_given_a_seed() {
        let t = two_cliques();
        assert_eq!(
            louvain(&t, None, 1.0, Some(5), false),
            louvain(&t, None, 1.0, Some(5), false)
        );
    }

    /// A traced run (`ursa.notices = 'all'`) says one line per level and
    /// gives the same labels; the modularity it reports is the partition's.
    #[test]
    fn tracing_says_each_level_and_changes_nothing() {
        use std::cell::RefCell;
        use std::rc::Rc;
        let (src, dst, _) = random_edges(300, 1500);
        let t = Topology::build(300, src.clone(), dst.clone());
        for parallel in [false, true] {
            let plain = louvain(&t, None, 1.0, Some(3), parallel);
            let said = Rc::new(RefCell::new(Vec::<String>::new()));
            let kept = Rc::clone(&said);
            let traced = super::trace::traced(
                Box::new(move |l| kept.borrow_mut().push(l.to_string())),
                || louvain(&t, None, 1.0, Some(3), parallel),
            );
            assert_eq!(plain, traced);
            let said = said.borrow();
            assert!(said[0].starts_with("louvain: working graph of 300 nodes"));
            assert!(
                said[1].starts_with("louvain level 0: 300 nodes"),
                "{}",
                said[1]
            );
            assert_eq!(said[1].contains(" moves, "), !parallel, "{}", said[1]);
            let last = said.last().unwrap();
            let q: f64 = last
                .split("modularity ")
                .nth(1)
                .and_then(|r| r.split(',').next())
                .unwrap()
                .parse()
                .unwrap();
            assert!(
                (q - modularity(&src, &dst, None, &plain)).abs() < 1e-5,
                "{last}"
            );
        }
    }

    /// Unsaid, `parallel` follows the edge count alone: serial below
    /// [`PARALLEL_FROM_EDGES`], parallel from it.
    #[test]
    fn parallel_is_the_default_from_ten_million_edges() {
        assert!(!louvain_parallel_by_default(&two_cliques()));
        let edges = |m: usize| Topology::build(2, vec![0; m], vec![1; m]);
        assert!(!louvain_parallel_by_default(&edges(
            PARALLEL_FROM_EDGES - 1
        )));
        assert!(louvain_parallel_by_default(&edges(PARALLEL_FROM_EDGES)));
    }

    #[test]
    fn no_edges_is_all_singletons() {
        let t = Topology::build(3, vec![], vec![]);
        assert_eq!(louvain(&t, None, 1.0, None, false), vec![0, 1, 2]);
    }

    #[test]
    fn empty_graph_is_empty() {
        let t = Topology::build(0, vec![], vec![]);
        assert!(louvain(&t, None, 1.0, None, false).is_empty());
    }

    #[test]
    fn weighted_uniform_matches_unweighted() {
        // Unit weights on every edge reproduce the unweighted partition.
        let t = two_cliques();
        let ones = vec![1.0; t.n_edges()];
        assert_eq!(
            louvain_weighted(&t, &ones, None, 1.0, Some(1), false),
            louvain(&t, None, 1.0, Some(1), false)
        );
    }

    #[test]
    fn weighted_can_reassign_the_bridge_endpoints() {
        // Two triangles {0,1,2} and {3,4,5} joined by 2-3. With the bridge weighted
        // far heavier than the intra-triangle edges, 2 and 3 bind together.
        // edges: 0-1,1-2,2-0 (triangle A), 3-4,4-5,5-3 (triangle B), 2-3 (bridge)
        let src = vec![0, 1, 2, 3, 4, 5, 2];
        let dst = vec![1, 2, 0, 4, 5, 3, 3];
        let t = Topology::build(6, src, dst);
        let heavy_bridge = vec![1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 50.0];
        let comm = louvain_weighted(&t, &heavy_bridge, None, 1.0, Some(1), false);
        assert_eq!(comm[2], comm[3], "a heavy bridge binds its endpoints");
    }

    /// A deterministic pseudo-random graph with inexact weights (an LCG, so no RNG
    /// dependency): enough edges to take `from_topology`'s parallel path, with
    /// parallel edges, opposite edges and self-loops.
    #[cfg(feature = "rayon")]
    fn random_weighted(n: u32, m: usize) -> (Topology, Vec<f64>) {
        let (src, dst, w) = random_edges(n, m);
        (Topology::build(n as usize, src, dst), w)
    }

    /// Every array of a graph, floats as bits, and a neighbour listed in several
    /// entries ([`Graph::distinct`]) as one: the graph, however it is stored.
    type Bits = (Vec<usize>, Vec<u32>, Vec<u64>, Vec<u64>, Vec<u64>, u64);
    fn graph_bits(g: &Graph) -> Bits {
        let b = |xs: &[f64]| xs.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
        let weights = g.weight_values();
        let (mut offsets, mut targets, mut sums) = (vec![0], Vec::new(), Vec::<f64>::new());
        for u in 0..g.n() {
            let first = targets.len();
            let own = g.offsets[u]..g.offsets[u + 1];
            for (&v, &w) in g.targets[own.clone()].iter().zip(&weights[own]) {
                if targets.len() > first && targets.last() == Some(&v) {
                    assert!(g.distinct.is_some(), "a neighbour listed twice");
                    *sums.last_mut().unwrap() += w;
                } else {
                    targets.push(v);
                    sums.push(w);
                }
            }
            assert_eq!(g.degree(u as u32), targets.len() - first);
            offsets.push(targets.len());
        }
        assert_eq!(g.n_slots(), targets.len());
        (
            offsets,
            targets,
            b(&sums),
            b(&g.self_loop),
            b(&g.k),
            g.m2.to_bits(),
        )
    }

    /// Aggregating an exact graph by half (URSA-249) gives the graph the plain
    /// aggregation does, whether its weights fit one-byte counts, take several,
    /// or stay `f64`s, and the next level's run is the same on either.
    #[test]
    fn aggregating_by_half_is_exact() {
        let n = 3000u32;
        let (src, dst, w) = random_edges(n, 60_000);
        let m = src.len();
        let t = Topology::build(n as usize, src, dst);
        let small: Vec<f64> = w.iter().map(|x| 1.0 + x.floor() % 3.0).collect();
        let zeros: Vec<f64> = (0..m).map(|e| (e % 3) as f64).collect();
        let some_large: Vec<f64> = (0..m)
            .map(|e| if e % 50 == 0 { 700.0 } else { 1.0 })
            .collect();
        let large: Vec<f64> = (0..m).map(|e| 1e6 + e as f64).collect();
        let (mut one_each, mut several, mut floats) = (0, 0, 0);
        for weights in [
            None,
            Some(&small),
            Some(&zeros),
            Some(&some_large),
            Some(&large),
        ] {
            let build = || Graph::from_topology(&t, weights.map(|w| &w[..]), None, None);
            let mut next = stream(7);
            let partitions: [Vec<u32>; 5] = [
                (0..n).collect(),
                (0..n).map(|u| u / 2).collect(),
                renumber(&(0..n).map(|_| next() as u32 % 900).collect::<Vec<_>>()),
                (0..n).map(|u| u % 7).collect(),
                vec![0; n as usize],
            ];
            for comm in partitions {
                let c = *comm.iter().max().unwrap() as usize + 1;
                let want = build().collapse(&comm, c, |v| comm[v as usize]);
                assert!(want.exact);
                for got in [
                    build().aggregate(&comm, c),
                    build().aggregate_owned(&comm, c),
                ] {
                    assert!(got.exact);
                    assert!(graph_bits(&got) == graph_bits(&want));
                    match (&got.weights, &got.distinct) {
                        (Weights::Counts(_), None) => one_each += 1,
                        (Weights::Counts(_), Some(_)) => several += 1,
                        (Weights::Floats(_), _) => floats += 1,
                    }
                    let run = |g| one_level_counted(g, 1.0, 5, None, PACE);
                    assert_eq!(run(&got), run(&want));
                    let run = |g| one_level_parallel(g, 1.0, 5, None, PACE);
                    assert_eq!(run(&got), run(&want));
                    assert_eq!(
                        level_from(&got, 1.0, 5, (0..c as u32).collect()),
                        level_from(&want, 1.0, 5, (0..c as u32).collect())
                    );
                }
            }
        }
        assert!(one_each > 0 && several > 0 && floats > 0);
    }

    /// Local moving as it was before it looked ahead (URSA-249): the nodes one
    /// by one.
    fn one_by_one<W: Weight>(
        graph: &Graph,
        ws: &[W],
        resolution: f64,
        seed: u64,
        level: Option<&Linked>,
        pace: Pace,
    ) -> (Vec<u32>, Moving) {
        let n = graph.n();
        let n_full = level.map_or(n, Linked::n);
        let mut moves = 0usize;
        let mut comm: Vec<u32> = (0..n as u32).collect();
        let mut tot: Vec<f64> = graph.k.clone(); // Σ weighted-degree of each community
                                                 // The visit order, and with `level`, the isolated visits before each of its
                                                 // nodes and after the last.
        let (order, gaps, tail) = match level {
            None => (shuffled_order(n, seed), Vec::new(), 0),
            Some(l) => l.compact_order(&shuffled_order(n_full, seed)),
        };
        let first_visits = order.len();
        let mut visits = 0usize;
        let mut visits_done = 0usize;
        let mut queue: VecDeque<u32> = order.into();
        let mut queued = vec![true; n];
        // Weight from the current node into each neighbouring community, dense over
        // community ids (`< n`), plus the communities touched for this node. Summed in
        // adjacency order, exactly as a map entry would be, and reset after each node.
        let mut weight_to = vec![0.0f64; n];
        let mut seen = vec![false; n];
        let mut touched: Vec<u32> = Vec::new();
        // The touched communities a move to could beat staying, with their gains.
        let mut better: Vec<(u32, f64)> = Vec::new();

        // Work is counted in adjacency slots visited (plus one per node visit), so a
        // sweep is `n + 2m` slots whatever the order in which nodes are visited.
        let sweep = pace.sweep.unwrap_or(n_full + graph.n_slots()).max(1);
        let budget = sweep.saturating_mul(pace.max_sweeps);
        let (mut work, mut next_check) = (0usize, sweep);
        // Raw gain (in `best_gain - stay` units) accumulated since the last check;
        // `· 2 / m2` converts it to a modularity difference.
        let mut gain = 0.0f64;

        'visits: while let Some(u) = queue.pop_front() {
            // The isolated nodes the full level visits just before this one: each
            // adds one to `work`, and the check below runs after each, so each
            // check falls on the first of them to reach `next_check`.
            if level.is_some() {
                let run = match visits.cmp(&first_visits) {
                    std::cmp::Ordering::Less => gaps[visits] as usize,
                    std::cmp::Ordering::Equal => tail as usize,
                    std::cmp::Ordering::Greater => 0,
                };
                visits += 1;
                let end = work + run;
                while end >= next_check {
                    // The visit that brings `work` to `next_check` runs the check.
                    let at = next_check;
                    if gain * 2.0 / graph.m2 < pace.threshold || at >= budget {
                        break 'visits;
                    }
                    gain = 0.0;
                    next_check = at + sweep;
                }
                work = end;
            }
            queued[u as usize] = false;
            visits_done += 1;
            // The visit order is random, so each visit starts with cache misses:
            // ask for the next node's adjacency, and for the one after it its
            // place in the adjacency, community and degree (#268).
            if let Some(&next) = queue.get(1) {
                prefetch(&graph.offsets, next as usize);
                prefetch(&comm, next as usize);
                prefetch(&graph.k, next as usize);
            }
            if let Some(&next) = queue.front() {
                let s = graph.offsets[next as usize];
                if s < graph.targets.len() {
                    prefetch(&graph.targets, s);
                    prefetch(ws, s);
                }
            }
            let ci = comm[u as usize];
            let ku = graph.k[u as usize];
            let (nbrs, wts) = graph.neighbors(ws, u);
            work += graph.degree(u) + 1;

            // Weight from u into each neighbouring community. Each slot reads a
            // neighbour's community, then that community's entries, all at
            // random: ask for the community `PREFETCH` slots ahead, for its
            // entries half as far ahead (by then the community has arrived), and
            // for the total of each community met, which the scan below reads.
            for (i, (&v, &w)) in nbrs.iter().zip(wts).enumerate() {
                if let Some(&ahead) = nbrs.get(i + PREFETCH) {
                    prefetch(&comm, ahead as usize);
                }
                if let Some(&ahead) = nbrs.get(i + PREFETCH / 2) {
                    let c = comm[ahead as usize] as usize;
                    prefetch(&weight_to, c);
                    prefetch(&seen, c);
                }
                let c = comm[v as usize];
                if !std::mem::replace(&mut seen[c as usize], true) {
                    touched.push(c);
                    prefetch(&tot, c as usize);
                }
                weight_to[c as usize] += w.get();
            }

            // Tentatively remove u from its community.
            tot[ci as usize] -= ku;

            // Gain of staying in ci (the baseline every move must strictly beat).
            let stay = weight_to[ci as usize] - resolution * tot[ci as usize] * ku / graph.m2;
            // Neighbour communities are scanned in ascending-id order, never in
            // the order they were met: with the epsilon, "tie" is non-transitive,
            // so scan order could change the partition. Ascending order with a
            // strict improvement (> best + eps) keeps the smallest id on a tie
            // (it's seen first) without letting chained near-ties drag the anchor.
            //
            // The best gain so far never drops below `stay`, so a community whose
            // gain is not above `stay + eps` can never be taken, wherever it falls
            // in the scan, and leaves the scan's state as it was. So only the
            // others (usually none, or one or two) are kept, sorted and scanned:
            // the same comparisons on the same values, in the same order, give
            // the same choice as scanning every touched community (#268).
            let bar = stay + 1e-12;
            for &c in &touched {
                let w_in = std::mem::take(&mut weight_to[c as usize]);
                seen[c as usize] = false;
                if c == ci {
                    continue;
                }
                let gain = w_in - resolution * tot[c as usize] * ku / graph.m2;
                if gain > bar {
                    better.push((c, gain));
                }
            }
            touched.clear();
            if better.len() > 1 {
                better.sort_unstable_by_key(|&(c, _)| c);
            }
            let mut best_c = ci;
            let mut best_gain = stay;
            for &(c, gain) in &better {
                if gain > best_gain + 1e-12 {
                    best_gain = gain;
                    best_c = c;
                }
            }
            better.clear();

            // Commit (re-insert into the chosen community).
            tot[best_c as usize] += ku;
            comm[u as usize] = best_c;
            if best_c != ci {
                gain += best_gain - stay;
                moves += 1;
                for &v in nbrs {
                    if !queued[v as usize] && comm[v as usize] != best_c {
                        queued[v as usize] = true;
                        queue.push_back(v);
                    }
                }
            }

            if work >= next_check {
                if gain * 2.0 / graph.m2 < pace.threshold || work >= budget {
                    break;
                }
                gain = 0.0;
                next_check = work + sweep;
            }
        }
        // The scratch goes before renumbering allocates its own map.
        drop((tot, queue, queued, weight_to, seen));
        let moving = Moving {
            visits: visits_done,
            moves,
            work,
            sweep,
        };
        (renumber(&comm), moving)
    }

    /// Local moving that looks ahead makes the moves, and the counts, of
    /// visiting the nodes one by one, however the work is cut, with isolated
    /// nodes or without, stopped by any pace, whatever the weights.
    #[test]
    fn looking_ahead_changes_nothing() {
        let (mut stopped, mut moves) = (0, 0);
        for case in 0..10u64 {
            let mut next = stream(case + 50);
            let n = 30 + (next() % 500) as u32;
            let m = n as usize * (1 + next() as usize % 20);
            // Half of the edges at a few hubs, the others near one another;
            // the last third of the nodes has none.
            let linked = n * 2 / 3;
            let (src, dst): (Vec<u32>, Vec<u32>) = (0..m)
                .map(|_| {
                    let u = next() as u32 % if next().is_multiple_of(2) { 5 } else { linked };
                    let v = match next() % 4 {
                        0 => next() as u32 % linked,
                        _ => (u / 12 * 12 + next() as u32 % 12) % linked,
                    };
                    (u * 3 % n, v * 3 % n)
                })
                .unzip();
            let t = Topology::build(n as usize, src, dst);
            let whole: Vec<f64> = (0..m).map(|_| (1 + next() % 4) as f64).collect();
            let zeros: Vec<f64> = (0..m)
                .map(|_| (next() % 8).saturating_sub(5) as f64)
                .collect();
            let rough: Vec<f64> = whole.iter().map(|w| w.sqrt() / 3.0).collect();
            for weights in [None, Some(&whole), Some(&zeros), Some(&rough)] {
                let weights = weights.map(|w| &w[..]);
                let linked = Linked::of(&t, None);
                for level in [None, Some(&linked)] {
                    let g = Graph::from_topology(&t, weights, None, level);
                    let n_full = level.map_or(g.n(), Linked::n);
                    let paces = [
                        PACE,
                        Pace {
                            sweep: Some(3),
                            threshold: 0.0,
                            ..PACE
                        },
                        Pace {
                            sweep: Some(n_full / 5),
                            max_sweeps: 6,
                            ..PACE
                        },
                        Pace {
                            sweep: Some(n_full * 2),
                            threshold: 1e-2,
                            ..PACE
                        },
                    ];
                    for (pace, resolution) in paces.into_iter().zip([4.0, 0.2, 2.5, 12.0]) {
                        by_weights!(&g.weights, ws => {
                            let one = one_by_one(&g, ws, resolution, case, level, pace);
                            moves += one.1.moves;
                            stopped += usize::from(one.1.work > 0 && one.1.visits < g.n());
                            for (slots, nodes) in [(1, 1), (40, 1000), (1 << 20, 7), (1 << 20, 1 << 20)] {
                                for from in [0, 60, usize::MAX] {
                                    let share = Share { slots, nodes, from };
                                    let got = one_level_in(&g, ws, resolution, case, level, pace, share);
                                    assert_eq!(got.0, one.0);
                                    assert_eq!(
                                        (got.1.visits, got.1.moves),
                                        (one.1.visits, one.1.moves)
                                    );
                                }
                            }
                        });
                    }
                }
            }
        }
        assert!(moves > 1000 && stopped > 10, "{moves} {stopped}");
    }

    /// A seeded stream of numbers.
    fn stream(mut state: u64) -> impl FnMut() -> u64 {
        move || super::super::linked::testing::next(&mut state) >> 1
    }

    /// The consuming aggregation (#359) collapses each node's segment in place
    /// before aggregating, which regroups the sums: for an exact graph
    /// (integer weights) it must give the plain aggregation's graph bit for
    /// bit, over Louvain's own partition and over coarse and fine ones, at
    /// every level; an inexact graph must take the plain path.
    #[test]
    fn aggregating_in_place_is_exact() {
        let n = 5000u32;
        let (src, dst, w) = random_edges(n, 120_000);
        let t = Topology::build(n as usize, src.clone(), dst.clone());
        let whole: Vec<f64> = w.iter().map(|x| (x * 7.0).round()).collect();
        let keep: Vec<bool> = (0..src.len()).map(|e| e % 5 != 2).collect();
        let mask = EdgeMask::from_bools(&keep);
        assert!(!Graph::from_topology(&t, Some(&w), None, None).exact);
        for weights in [None, Some(whole.as_slice())] {
            for mask in [None, Some(&mask)] {
                let build = || Graph::from_topology(&t, weights, mask, None);
                assert!(build().exact);
                let louvain = one_level(&build(), 1.0, 1, None, PACE);
                let partitions: [Vec<u32>; 3] = [
                    louvain,
                    (0..n).map(|u| u / 7).collect(),
                    (0..n).map(|u| u % 3).collect(),
                ];
                for comm in partitions {
                    let c = *comm.iter().max().unwrap() as usize + 1;
                    let want = build().aggregate(&comm, c);
                    let got = build().aggregate_owned(&comm, c);
                    assert!(got.exact);
                    assert!(graph_bits(&got) == graph_bits(&want));
                    // The next level down, too.
                    let next = one_level(&want, 1.0, 1, None, PACE);
                    let c2 = *next.iter().max().unwrap() as usize + 1;
                    let want2 = want.aggregate(&next, c2);
                    assert!(graph_bits(&got.aggregate_owned(&next, c2)) == graph_bits(&want2));
                }
            }
        }
    }

    /// An unweighted level 0 stores its parallel-edge counts in one byte (#450),
    /// those past 255 in several entries (URSA-249), and falls back to `f64`s
    /// when that takes many; each way the graph and the run are the ones unit
    /// weights give.
    #[test]
    fn unweighted_counts_take_one_byte() {
        let is_counts = |t: &Topology| {
            let g = Graph::from_topology(t, None, None, None);
            matches!(g.weights, Weights::Counts(_))
        };
        assert!(is_counts(&two_cliques()));
        // A ring of 40 nodes, with `extra` more edges between nodes 0 and 1,
        // some of them reversed.
        let ring = |extra: u32| {
            let (mut src, mut dst): (Vec<u32>, Vec<u32>) = ((0..40).collect(), Vec::new());
            dst.extend((1..40).chain([0]));
            for i in 0..extra {
                src.push(i % 2);
                dst.push(1 - i % 2);
            }
            Topology::build(40, src, dst)
        };
        for (extra, counts, split) in [
            (254, true, false),
            (255, true, true),
            (509, true, true),
            (600, true, true),
            (9_000, false, false),
        ] {
            let t = ring(extra);
            assert_eq!(is_counts(&t), counts, "{extra} parallel edges");
            let ones = vec![1.0; t.n_edges()];
            let g = Graph::from_topology(&t, None, None, None);
            assert_eq!(g.distinct.is_some(), split, "{extra} parallel edges");
            let floats = Graph::from_topology(&t, Some(&ones), None, None);
            assert!(graph_bits(&g) == graph_bits(&floats));
            let run = |g| one_level_counted(g, 1.0, 5, None, PACE);
            assert_eq!(run(&g), run(&floats));
            for parallel in [false, true] {
                assert_eq!(
                    leiden(&t, None, None, LeidenObjective::Modularity, 1.0, Some(3)),
                    leiden(
                        &t,
                        Some(&ones),
                        None,
                        LeidenObjective::Modularity,
                        1.0,
                        Some(3)
                    )
                );
                assert_eq!(
                    louvain(&t, None, 1.0, Some(3), parallel),
                    louvain_weighted(&t, &ones, None, 1.0, Some(3), parallel)
                );
            }
        }
    }

    /// Aggregating one-byte counts in place: a node with more than 255 edges
    /// into one community lists it more than once (#450), and the aggregated
    /// graph is still the plain aggregation's, bit for bit, as is the run.
    #[test]
    fn aggregating_counts_past_a_byte_is_exact() {
        // A hub joined to 1,000 nodes (to some twice), which form a path.
        let n = 1001u32;
        let (mut src, mut dst) = (Vec::new(), Vec::new());
        for i in 1..n {
            src.push(0);
            dst.push(i);
            if i % 7 == 0 {
                src.push(i);
                dst.push(0);
            }
            if i + 1 < n {
                src.push(i);
                dst.push(i + 1);
            }
        }
        let t = Topology::build(n as usize, src, dst);
        let build = || Graph::from_topology(&t, None, None, None);
        assert!(matches!(build().weights, Weights::Counts(_)));
        let partitions: [Vec<u32>; 3] = [
            (0..n).map(|u| u32::from(u > 0)).collect(),
            (0..n).map(|u| u32::from(u > 0) * (1 + u % 2)).collect(),
            one_level(&build(), 1.0, 1, None, PACE),
        ];
        for comm in partitions {
            let c = *comm.iter().max().unwrap() as usize + 1;
            let want = build().collapse(&comm, c, |v| comm[v as usize]);
            assert!(matches!(want.weights, Weights::Floats(_)));
            for got in [
                build().aggregate(&comm, c),
                build().aggregate_owned(&comm, c),
            ] {
                assert!(graph_bits(&got) == graph_bits(&want));
            }
        }
        let ones = vec![1.0; t.n_edges()];
        for parallel in [false, true] {
            assert_eq!(
                louvain(&t, None, 1.0, Some(2), parallel),
                louvain_weighted(&t, &ones, None, 1.0, Some(2), parallel)
            );
        }
    }

    /// The edge list behind [`random_weighted`]: sources, targets, weights.
    fn random_edges(n: u32, m: usize) -> (Vec<u32>, Vec<u32>, Vec<f64>) {
        let mut state: u64 = 0x2545_F491_4F6C_DD1D;
        let mut next = move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as u32
        };
        let (mut src, mut dst, mut w) = (Vec::new(), Vec::new(), Vec::new());
        for i in 0..m {
            let a = next() % n;
            // Mostly local edges (real communities), some long-range.
            let b = if i % 4 == 0 {
                next() % n
            } else {
                (a + next() % 30) % n
            };
            src.push(a);
            dst.push(b);
            w.push(((i % 89) as f64 + 1.0).sqrt() / 7.0);
        }
        (src, dst, w)
    }

    /// Modularity (γ = 1) of `comm` over the symmetrised edge list, computed
    /// from the edges themselves, not from Louvain's working graph.
    fn modularity(src: &[u32], dst: &[u32], w: Option<&[f64]>, comm: &[u32]) -> f64 {
        let k = comm.iter().max().map_or(0, |&c| c as usize + 1);
        let (mut tot, mut intra, mut m2) = (vec![0.0f64; k], 0.0f64, 0.0f64);
        for (i, (&s, &d)) in src.iter().zip(dst).enumerate() {
            let wt = w.map_or(1.0, |w| w[i]);
            let (cs, cd) = (comm[s as usize] as usize, comm[d as usize] as usize);
            tot[cs] += wt;
            tot[cd] += wt;
            m2 += 2.0 * wt;
            if cs == cd {
                intra += 2.0 * wt;
            }
        }
        intra / m2 - tot.iter().map(|t| (t / m2) * (t / m2)).sum::<f64>()
    }

    /// FNV-1a over a sequence of words.
    fn fnv(words: impl IntoIterator<Item = u64>) -> u64 {
        words.into_iter().fold(0xcbf2_9ce4_8422_2325, |h, x| {
            (h ^ x).wrapping_mul(0x100_0000_01b3)
        })
    }

    /// Exact results, pinned (#352): the community count, modularity bits and
    /// a hash of the labels for fixed seeds, unweighted and weighted, masked
    /// and not, on a graph big enough for the parallel build; and a hash of
    /// the level-0 working graph. A change to how the working graph is built
    /// or stored must leave every one of these bit for bit as it is.
    #[test]
    fn results_are_pinned() {
        let n = 5000u32;
        let (src, dst, w) = random_edges(n, 120_000);
        let t = Topology::build(n as usize, src.clone(), dst.clone());
        let keep: Vec<bool> = (0..src.len()).map(|e| e % 5 != 2).collect();
        let mask = EdgeMask::from_bools(&keep);
        fn kept<T: Copy>(xs: &[T], keep: &[bool]) -> Vec<T> {
            xs.iter().zip(keep).filter(|p| *p.1).map(|p| *p.0).collect()
        }
        let masked_edges = (kept(&src, &keep), kept(&dst, &keep), kept(&w, &keep));
        let mut got = Vec::new();
        for masked in [false, true] {
            let (s, d, ww) = if masked {
                (&masked_edges.0, &masked_edges.1, &masked_edges.2)
            } else {
                (&src, &dst, &w)
            };
            let mask = masked.then_some(&mask);
            for weighted in [false, true] {
                for seed in [1u64, 9] {
                    let comm = if weighted {
                        louvain_weighted(&t, &w, mask, 1.0, Some(seed), false)
                    } else {
                        louvain(&t, mask, 1.0, Some(seed), false)
                    };
                    let q = modularity(s, d, weighted.then_some(ww.as_slice()), &comm);
                    let k = comm.iter().max().unwrap() + 1;
                    let h = fnv(comm.iter().map(|&c| u64::from(c)));
                    got.push((masked, weighted, seed, k, q.to_bits(), h));
                }
                let g = Graph::from_topology(&t, weighted.then_some(w.as_slice()), mask, None);
                let h = fnv(g
                    .offsets
                    .iter()
                    .map(|&o| o as u64)
                    .chain(g.targets.iter().map(|&v| u64::from(v)))
                    .chain(g.weight_values().iter().map(|x| x.to_bits()))
                    .chain(g.self_loop.iter().map(|x| x.to_bits()))
                    .chain(g.k.iter().map(|x| x.to_bits()))
                    .chain([g.m2.to_bits()]));
                got.push((masked, weighted, 0, 0, 0, h));
            }
        }
        // (masked, weighted, seed, communities, modularity bits, labels hash);
        // seed 0 rows are the level-0 graph's hash.
        let want: &[(bool, bool, u64, u32, u64, u64)] = &[
            (
                false,
                false,
                1,
                20,
                4604229447551481594,
                2248463203008460393,
            ),
            (false, false, 9, 21, 4604228329304253869, 613740474174045293),
            (false, false, 0, 0, 0, 5059561701017657901),
            (false, true, 1, 20, 4604229012191403382, 6018945348175921665),
            (
                false,
                true,
                9,
                21,
                4604228104913520882,
                17737549763898365559,
            ),
            (false, true, 0, 0, 0, 6124457408852198281),
            (
                true,
                false,
                1,
                21,
                4604241415289548926,
                16938039130672030744,
            ),
            (true, false, 9, 21, 4604237435839331312, 9774245703022877507),
            (true, false, 0, 0, 0, 318761951090822375),
            (true, true, 1, 21, 4604240838659378926, 753696038131262450),
            (true, true, 9, 21, 4604232695396470159, 7947206719753406432),
            (true, true, 0, 0, 0, 8722660127737123802),
        ];
        assert_eq!(got, want);
    }

    #[test]
    fn recovers_a_ring_of_cliques() {
        // Eight 5-cliques, each joined to the next by one edge: the textbook
        // modularity optimum is one community per clique.
        let (k, size) = (8u32, 5u32);
        let (mut src, mut dst) = (Vec::new(), Vec::new());
        for c in 0..k {
            for a in 0..size {
                for b in a + 1..size {
                    src.push(c * size + a);
                    dst.push(c * size + b);
                }
            }
            src.push(c * size);
            dst.push(((c + 1) % k) * size + 1);
        }
        let t = Topology::build((k * size) as usize, src, dst);
        for seed in 0..5 {
            let comm = louvain(&t, None, 1.0, Some(seed), false);
            for u in 0..(k * size) as usize {
                assert_eq!(comm[u], comm[u - u % size as usize], "seed {seed}");
            }
            assert_eq!(*comm.iter().max().unwrap(), k - 1, "seed {seed}");
        }
    }

    #[test]
    fn parallel_recovers_cliques() {
        let t = two_cliques();
        for seed in 0..5 {
            let comm = louvain(&t, None, 1.0, Some(seed), true);
            assert_eq!(comm, vec![0, 0, 0, 0, 1, 1, 1, 1], "seed {seed}");
        }
        // A ring of eight 5-cliques, as above.
        let (k, size) = (8u32, 5u32);
        let (mut src, mut dst) = (Vec::new(), Vec::new());
        for c in 0..k {
            for a in 0..size {
                for b in a + 1..size {
                    src.push(c * size + a);
                    dst.push(c * size + b);
                }
            }
            src.push(c * size);
            dst.push(((c + 1) % k) * size + 1);
        }
        let t = Topology::build((k * size) as usize, src, dst);
        for seed in 0..5 {
            let comm = louvain(&t, None, 1.0, Some(seed), true);
            for u in 0..(k * size) as usize {
                assert_eq!(comm[u], comm[u - u % size as usize], "seed {seed}");
            }
            assert_eq!(*comm.iter().max().unwrap(), k - 1, "seed {seed}");
        }
    }

    /// Two single nodes deciding in the same run must not swap: on many
    /// disjoint edges, every pair of nodes still ends up together, and a
    /// level stops (the work stays bounded) rather than running every sweep.
    #[test]
    fn parallel_single_nodes_do_not_swap() {
        let pairs = 10_000u32;
        let src: Vec<u32> = (0..pairs).map(|i| 2 * i).collect();
        let dst: Vec<u32> = (0..pairs).map(|i| 2 * i + 1).collect();
        let t = Topology::build(2 * pairs as usize, src, dst);
        let comm = louvain(&t, None, 1.0, Some(3), true);
        for i in 0..pairs as usize {
            assert_eq!(comm[2 * i], comm[2 * i + 1]);
        }
        assert_eq!(*comm.iter().max().unwrap(), pairs - 1);
        // One level of local moving: each pair merges in the first sweep, as
        // the guard lets exactly one of its nodes move.
        let g = Graph::from_topology(&t, None, None, None);
        let pace = Pace {
            max_sweeps: 1,
            parallel: true,
            ..PACE
        };
        let level = one_level_parallel(&g, 1.0, 3, None, pace);
        assert_eq!(*level.iter().max().unwrap(), pairs - 1);
    }

    /// The table and the dense array sum the same weights to the same bits,
    /// and leave no trace for the next node.
    #[test]
    fn tally_table_and_dense_agree() {
        let sums = |tally: &mut Tally, n: usize| {
            let mut out = Vec::new();
            for round in 0..3u32 {
                tally.begin(30, n);
                for i in 0..30u32 {
                    let c = (i * 7 + round) % 23;
                    tally.add(c, f64::from(i + 1).sqrt() / 3.0, i);
                }
                tally.touched.sort_unstable_by_key(|&(c, _, _)| c);
                out.push(
                    tally
                        .touched
                        .iter()
                        .map(|&(c, slot, v)| (c, tally.vals[slot as usize].to_bits(), v))
                        .collect::<Vec<_>>(),
                );
                tally.end();
            }
            out
        };
        let (mut table, mut dense) = (Tally::default(), Tally::default());
        let hashed = sums(&mut table, 1 << 20);
        assert_ne!(table.shift, 0, "a table");
        assert_eq!(hashed, sums(&mut dense, 50));
        assert_eq!(dense.shift, 0, "dense");
        assert!(table.keys.iter().chain(&dense.keys).all(|&k| k == EMPTY));
    }

    /// The parallel run's scratch is a hash table for most nodes and a dense
    /// array for a hub; both sum in adjacency order, so a star (one hub) with
    /// inexact weights gives the same result as ever, run after run.
    #[test]
    fn parallel_runs_are_reproducible_with_hubs() {
        let n = 3000u32;
        let (mut src, mut dst, mut w) = (Vec::new(), Vec::new(), Vec::new());
        for i in 1..n {
            src.push(0);
            dst.push(i);
            w.push((f64::from(i % 97) + 1.0).sqrt() / 3.0);
            src.push(i);
            dst.push(1 + (i * 7 + 3) % (n - 1));
            w.push((f64::from(i % 89) + 1.0).sqrt() / 7.0);
        }
        let t = Topology::build(n as usize, src, dst);
        let first = louvain_weighted(&t, &w, None, 1.0, Some(5), true);
        assert!(*first.iter().max().unwrap() > 0);
        for _ in 0..3 {
            assert_eq!(louvain_weighted(&t, &w, None, 1.0, Some(5), true), first);
        }
    }

    #[cfg(feature = "rayon")]
    #[test]
    fn working_graph_is_identical_on_any_thread_count() {
        // The chunked histogram/scatter must hand every segment its entries in row
        // order whatever the chunking, so the coalesced weights match bit for bit.
        let (t, w) = random_weighted(5000, 120_000);
        let build = |threads: usize| {
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .unwrap();
            pool.install(|| {
                let g = Graph::from_topology(&t, Some(&w), None, None);
                let comm: Vec<u32> = (0..g.n() as u32).map(|u| u / 7).collect();
                let agg = g.aggregate(&comm, g.n().div_ceil(7));
                (g, agg)
            })
        };
        let bits = |g: &Graph| {
            (
                g.offsets.clone(),
                g.targets.clone(),
                g.weight_values()
                    .iter()
                    .map(|x| x.to_bits())
                    .collect::<Vec<_>>(),
                g.self_loop.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                g.k.iter().map(|x| x.to_bits()).collect::<Vec<_>>(),
                g.m2.to_bits(),
            )
        };
        let (g1, a1) = build(1);
        for threads in [2, 3, 8] {
            let (g, a) = build(threads);
            assert!(
                bits(&g) == bits(&g1),
                "level-0 graph diverged at {threads} threads"
            );
            assert!(
                bits(&a) == bits(&a1),
                "aggregate diverged at {threads} threads"
            );
        }
        // Coalescing: segments are strictly sorted (parallel edges merged).
        for u in 0..g1.n() as u32 {
            let seg = &g1.targets[g1.offsets[u as usize]..g1.offsets[u as usize + 1]];
            assert!(seg.windows(2).all(|p| p[0] < p[1]));
        }
    }

    /// The graphs of the level tests, each with a weight per edge.
    fn level_cases(mut f: impl FnMut(&Topology, Option<&[f64]>, Option<&EdgeMask>, bool)) {
        use crate::algo::linked::testing::{sparse, CASES};
        for &(seed, n, m) in CASES {
            let (t, mask) = sparse(seed, n, m);
            let w: Vec<f64> = (0..t.n_edges()).map(|e| (e * 7 % 5) as f64).collect();
            for weights in [None, Some(w.as_slice())] {
                for mask in [None, Some(&mask)] {
                    for parallel in [false, true] {
                        f(&t, weights, mask, parallel);
                    }
                }
            }
        }
    }

    fn score(
        t: &Topology,
        weights: Option<&[f64]>,
        mask: Option<&EdgeMask>,
        labels: &[u32],
    ) -> f64 {
        let k = labels.iter().max().map_or(0, |&m| m as usize + 1);
        crate::algo::community_totals(t, weights, mask, labels, k)
            .modularity(1.0)
            .unwrap_or(0.0)
    }

    /// The levels nest, score no lower from one to the next, and end at the
    /// run's own labels.
    #[test]
    fn levels_end_at_the_result() {
        let mut most = 0;
        level_cases(|t, weights, mask, parallel| {
            let levels = louvain_levels(t, weights, mask, 1.0, Some(5), parallel, None);
            most = most.max(levels.len());
            let last = louvain_impl(t, weights, mask, 1.0, Some(5), parallel);
            assert_eq!(levels.labels(levels.len() - 1), last);
            assert_eq!(levels.labels(usize::MAX), last);
            for level in 1..levels.len() {
                let (fine, coarse) = (levels.labels(level - 1), levels.labels(level));
                assert_ne!(fine, coarse);
                assert_eq!(renumber(&coarse), coarse);
                let mut inside = HashMap::new();
                for (f, c) in fine.iter().zip(&coarse) {
                    assert_eq!(inside.entry(f).or_insert(c), &c);
                }
                if !parallel {
                    let q = |l: &[u32]| score(t, weights, mask, l);
                    assert!(q(&coarse) >= q(&fine) - 1e-12);
                }
            }
        });
        assert!(most >= 3, "{most} levels");
    }

    #[test]
    fn a_run_from_a_partition_scores_no_lower() {
        level_cases(|t, weights, mask, parallel| {
            let n = t.n_nodes();
            let own = louvain_impl(t, weights, mask, 1.0, Some(9), false);
            let given: [Vec<Option<u32>>; 4] = [
                own.iter().map(|&c| Some(c + 7)).collect(),
                (0..n as u32).map(|v| Some(v % 10)).collect(),
                (0..n as u32)
                    .map(|v| (v % 3 > 0).then_some(v / 50))
                    .collect(),
                vec![None; n],
            ];
            for given in &given {
                let run = |parallel| {
                    louvain_levels(t, weights, mask, 1.0, Some(5), parallel, Some(given))
                };
                let levels = run(parallel);
                let start = start_of(given.iter().copied());
                let mut before = score(t, weights, mask, &start);
                for level in 0..levels.len() {
                    let labels = levels.labels(level);
                    let q = score(t, weights, mask, &labels);
                    assert!(q >= before - 1e-12, "level {level}: {before} to {q}");
                    before = q;
                }
            }
        });
    }

    #[test]
    fn communities_keep_their_numbers() {
        let keep = |labels: &[u32], initial: &[Option<u32>]| {
            let mut labels = labels.to_vec();
            keep_community_numbers(&mut labels, initial);
            labels
        };
        let (a, b) = (Some(8), Some(3));
        // Two that split: the larger part keeps the number.
        assert_eq!(keep(&[0, 1, 1, 2], &[a, a, a, b]), [9, 8, 8, 3]);
        // Two that merge: the number of most of the nodes. A new node's
        // community gets a new one.
        assert_eq!(keep(&[0, 0, 0, 1], &[b, a, a, None]), [8, 8, 8, 9]);
        // Each takes the one it shares most with, and a tie goes to the first.
        assert_eq!(keep(&[0, 0, 1, 1], &[a, b, a, b]), [3, 3, 8, 8]);
        assert_eq!(keep(&[0, 1, 2], &[None, None, None]), [0, 1, 2]);
        let top = Some(u32::MAX);
        assert_eq!(keep(&[0, 1, 2], &[Some(0), top, None]), [0, u32::MAX, 1]);
        assert_eq!(keep(&[], &[]), Vec::<u32>::new());
    }

    /// Numbers found by table and by sorting (URSA-249) are those of the hash
    /// maps before, small or far apart.
    #[test]
    fn numbers_by_table_are_those_by_map() {
        for case in 0..10u64 {
            let mut next = stream(case);
            let n = next() as usize % 300;
            let (spread, kinds) = ([1, 1000, 90_000_000][case as usize % 3], 1 + next() % 40);
            let given: Vec<Option<u32>> = (0..n)
                .map(|_| (!next().is_multiple_of(9)).then(|| (next() % kinds * spread) as u32))
                .collect();
            let mut number: HashMap<u32, u32> = HashMap::new();
            let mut fresh = 0;
            let want: Vec<u32> = (given.iter())
                .map(|c| {
                    let new = fresh;
                    let c = c.map_or(new, |c| *number.entry(c).or_insert(new));
                    fresh += u32::from(c == new);
                    c
                })
                .collect();
            assert_eq!(start_of(given.iter().copied()), want);

            let labels = renumber(&(0..n).map(|_| next() as u32 % n as u32).collect::<Vec<_>>());
            let mut kept = labels.clone();
            keep_community_numbers(&mut kept, &given);
            // The pairs by hand: most shared nodes, then community, then number.
            let mut shared: HashMap<(u32, u32), u32> = HashMap::new();
            for (&c, i) in labels.iter().zip(&given) {
                if let Some(i) = *i {
                    *shared.entry((c, i)).or_default() += 1;
                }
            }
            let mut pairs: Vec<_> = shared
                .iter()
                .map(|(&(c, i), &k)| (Reverse(k), c, i))
                .collect();
            pairs.sort_unstable();
            let mut name: HashMap<u32, u32> = HashMap::new();
            let mut taken = HashSet::new();
            for (_, c, i) in pairs {
                if !name.contains_key(&c) && taken.insert(i) {
                    name.insert(c, i);
                }
            }
            let used: HashSet<u32> = given.iter().flatten().copied().collect();
            let mut free = used.iter().max().map_or(0, |&m| m + 1)..;
            for c in 0..labels.iter().max().map_or(0, |&c| c + 1) {
                name.entry(c).or_insert_with(|| free.next().unwrap());
            }
            let want: Vec<u32> = labels.iter().map(|c| name[c]).collect();
            assert_eq!(kept, want);
        }
    }
}
