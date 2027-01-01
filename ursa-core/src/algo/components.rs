//! Connected components: weak (union-find over the undirected view) and strong
//! (mutual reachability over out-edges).
//!
//! Both kernels have a serial form and a parallel form (#383), run when there
//! is a pool of threads and enough edges to share. The serial forms are the
//! reference:
//!
//! - **Weak**: union-find with path halving and union by rank, over the edges
//!   in CSR order (`union(u, v)` for each out-edge `u -> v`). A component's
//!   label is its union-find root.
//! - **Strong**: iterative Tarjan (an explicit DFS stack, so deep graphs don't
//!   overflow the native call stack), from each unvisited node in id order. A
//!   component's label is its Tarjan root: the member the DFS reached first.
//!
//! Neither root is the component's smallest id, and both depend on the order
//! of the work. The labels the public kernels return are canonical instead
//! (#150): each component is relabelled, in one linear pass, by the smallest
//! original id among its nodes ([`Topology::original_ids`]), so they depend
//! on the partition alone and survive a locality relabel of the nodes (#172).
//!
//! So a parallel form does not have to find the serial form's roots, only
//! its partition, each component labelled by any one of its members (the
//! canonical pass reads a label as a node). Neither has a serial part
//! (URSA-67):
//!
//! - **Weak** ([`weak_parallel`]): one union-find shared by every thread
//!   ([`SharedSets`]), a parent per node in an atomic. The threads share the
//!   nodes in blocks of about equal out-degree and join the two ends of every
//!   out-edge. A join finds the two roots and hooks the higher under the
//!   lower with a compare-exchange, which fails, and the join starts again,
//!   if another thread hooked that root first. Then each node's root is read
//!   in parallel. Every edge is joined, in whatever order, so the sets are
//!   the weak components. Only out-edges are read: no transpose is needed,
//!   and none is built. (Afforest's shortcut, to skip the edges of the nodes
//!   already in the largest component, is sound only when the in-edges of
//!   the other nodes are read too, so it is not taken.)
//! - **Strong** ([`strong_parallel`]): the components are found in parallel,
//!   by trimming (a node with no in-edge, or no out-edge, from an unassigned
//!   node is a component of its own) and colouring (each node takes the
//!   smallest id that reaches it; the nodes of a colour that reach back to
//!   the node of that id are its component), round after round. A component
//!   is named by a member: a trimmed node by itself, a coloured component by
//!   the node its colour is the id of. A colour moves an edge at a time, so
//!   where paths are long (a road network, a grid, a long cycle) a round
//!   costs many passes over the nodes, and serial Tarjan's one is sooner. So
//!   what is left goes to Tarjan, which names a component by its root among
//!   the nodes left, when a short search says that paths are long
//!   ([`paths_are_long`]), or once a round has cost several passes (URSA-231).

use std::sync::atomic::{
    AtomicU32, AtomicU64,
    Ordering::{AcqRel, Acquire, Relaxed},
};

use super::linked::Linked;
use crate::blocks::Blocks;
use crate::parallel::*;
use crate::topology::{Adjacency, EdgeMask, NeighborCursor, Topology};

/// The fewest edges a components kernel takes its parallel form for. Below it
/// the fixed costs (an atomic or two per node, the tasks) are not worth it.
/// Results are the same either way.
const PARALLEL_MIN_EDGES: usize = 1 << 16;

/// Whether to take the parallel forms: a pool of more than one thread and
/// enough edges to share. Never without the `rayon` feature.
fn parallel(n_edges: usize) -> bool {
    current_num_threads() > 1 && n_edges >= PARALLEL_MIN_EDGES
}

/// The linked nodes a components kernel runs over, when enough nodes are
/// isolated to be worth it (#326). An isolated node is a component of its own,
/// labelled by itself, in either kernel: with the compact ids in node order,
/// every union (weak) and every discovery-order comparison (strong) is the
/// full run's, so a compact run's labels, mapped back to nodes, are too.
fn linked_nodes(topo: &Topology, mask: Option<&EdgeMask>) -> Option<Linked> {
    let linked = Linked::of(topo, mask);
    linked.worth_it().then_some(linked)
}

struct DisjointSet {
    parent: Vec<u32>,
    rank: Vec<u8>,
}

impl DisjointSet {
    fn new(n: usize) -> Self {
        DisjointSet {
            parent: (0..n as u32).collect(),
            rank: vec![0; n],
        }
    }

    fn find(&mut self, mut x: u32) -> u32 {
        // Path compression by halving.
        while self.parent[x as usize] != x {
            let gp = self.parent[self.parent[x as usize] as usize];
            self.parent[x as usize] = gp;
            x = gp;
        }
        x
    }

    fn union(&mut self, a: u32, b: u32) {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra == rb {
            return;
        }
        let (ra_rank, rb_rank) = (self.rank[ra as usize], self.rank[rb as usize]);
        let (small, big) = if ra_rank < rb_rank {
            (ra, rb)
        } else {
            (rb, ra)
        };
        self.parent[small as usize] = big;
        if ra_rank == rb_rank {
            self.rank[big as usize] += 1;
        }
    }
}

/// The graph a parallel components kernel walks: the out-CSR under `mask`, in
/// compact ids over `linked` when given.
#[derive(Clone, Copy)]
struct View<'a> {
    out: &'a Adjacency,
    mask: Option<&'a EdgeMask>,
    linked: Option<&'a Linked>,
    /// The node count: compact when `linked` is given.
    n: usize,
}

impl<'a> View<'a> {
    fn new(topo: &'a Topology, mask: Option<&'a EdgeMask>, linked: Option<&'a Linked>) -> Self {
        View {
            out: topo.out(),
            mask,
            linked,
            n: linked.map_or(topo.n_nodes(), Linked::len),
        }
    }

    /// The node of (compact) node `u`.
    #[inline]
    fn node(&self, u: u32) -> u32 {
        self.linked.map_or(u, |l| l.nodes()[u as usize])
    }

    /// The (compact) node of node `v`.
    #[inline]
    fn at(&self, v: u32) -> u32 {
        self.linked.map_or(v, |l| l.compact(v))
    }

    /// The first CSR slot of (compact) node `u`; for `u == n`, the slot count.
    /// The slots of `u` are `slot(u)..slot(u + 1)`: an isolated node between
    /// two compact ones has none.
    #[inline]
    fn slot(&self, u: u32) -> usize {
        if u as usize == self.n {
            *self.out.offsets.last().unwrap_or(&0) as usize
        } else {
            self.out.offsets[self.node(u) as usize] as usize
        }
    }

    /// Calls `f` with each (compact) out-neighbour of `u` along an edge the
    /// mask keeps, self-loops included, in CSR order.
    #[inline]
    fn each(&self, u: u32, mut f: impl FnMut(u32)) {
        let uo = self.node(u);
        match self.mask {
            None => self.out.for_each_neighbor(uo, |v| f(self.at(v))),
            Some(m) => self.out.for_each_neighbor_row(uo, |v, e| {
                if m.keep(e) {
                    f(self.at(v));
                }
            }),
        }
    }

    /// The (compact) nodes in blocks of about equal out-degree, for a loop
    /// over every node (see [`Blocks`]: after the in-degree relabel the
    /// heavy nodes are contiguous).
    fn blocks(&self) -> Blocks {
        Blocks::new(self.n, |u| self.slot(u as u32) as u64)
    }

    /// The (compact) nodes of `list` in blocks of about equal out-degree.
    fn list_blocks(&self, list: &[u32]) -> Blocks {
        Blocks::of_costs(list.len(), |i| {
            u64::from(self.out.degree(self.node(list[i])))
        })
    }

    /// Whether `f` holds for some out-neighbour of `u`, as [`View::each`].
    #[inline]
    fn any(&self, u: u32, mut f: impl FnMut(u32) -> bool) -> bool {
        let uo = self.node(u);
        match self.mask {
            None => self.out.any_neighbor(uo, |v| f(self.at(v))),
            Some(m) => {
                let ids = self.out.edge_ids(uo);
                let mut k = 0;
                self.out.any_neighbor(uo, |v| {
                    let e = ids[k];
                    k += 1;
                    m.keep(e) && f(self.at(v))
                })
            }
        }
    }
}

/// A bitset shared between threads.
///
/// Setting and clearing a bit are `AcqRel`, and reading one is `Acquire`: a
/// bit is a flag for a value kept elsewhere (a node's colour), and whoever
/// takes the flag down must then see the value that was written before it
/// went up. One thread lowers a colour and then sets the node's bit; another
/// clears the bit and then reads the colour. With `Relaxed`, the two writes
/// of the first may reach the second out of order on a machine that does not
/// keep stores in order (ARM; x86 does), so that it reads the old colour with
/// the bit already down, and the new colour is never passed on: a component
/// comes out split (URSA-250).
struct Bits(Vec<AtomicU64>);

impl Bits {
    fn new(n: usize) -> Self {
        Bits((0..n.div_ceil(64)).map(|_| AtomicU64::new(0)).collect())
    }

    #[inline]
    fn get(&self, i: usize) -> bool {
        self.0[i >> 6].load(Acquire) >> (i & 63) & 1 == 1
    }

    /// Sets bit `i`; whether it was set before.
    #[inline]
    fn set(&self, i: usize) -> bool {
        let bit = 1u64 << (i & 63);
        self.0[i >> 6].fetch_or(bit, AcqRel) & bit != 0
    }

    #[inline]
    fn clear(&self, i: usize) {
        self.0[i >> 6].fetch_and(!(1u64 << (i & 63)), AcqRel);
    }
}

/// Weak connected component label per node, dense-indexed. A component's
/// label is the smallest **original** id among its nodes (see
/// [`Topology::original_ids`]): its first node in first-seen order, which is
/// its smallest dense id when the nodes were not relabelled. Labels are not
/// contiguous `0..k`. They depend only on the partition and the original
/// numbering, never on the order the kernel did its work in, nor on a
/// locality relabel (#150, #172).
pub fn connected_components_weak(topo: &Topology, mask: Option<&EdgeMask>) -> Vec<u32> {
    // In parallel over every node: finding the linked ones is a pass over the
    // edges, as long as the kernel's own, and an isolated node costs it a
    // parent and one look (URSA-249).
    let mut labels = if parallel(topo.n_edges()) {
        weak_parallel(topo, mask, None)
    } else {
        weak_over(topo, mask, linked_nodes(topo, mask).as_ref())
    };
    topo.canonical_labels(&mut labels);
    labels
}

/// The weak components of `topo` without the nodes `keep` does not keep
/// (`keep[v]`, one flag per dense node), every edge at one of them, and the
/// edges `within` does not keep: [`connected_components_weak`] over
/// [`without_nodes`](super::without_nodes)'s graph, each label the parent's
/// original id of the component's first node, with no copy of the graph
/// (URSA-249). A node not kept is labelled by itself.
///
/// The kernel's loop passes over the nodes left out, and over the edges to
/// them: a bit per node, and no edge id read unless `within` is given.
pub fn connected_components_weak_without(
    topo: &Topology,
    keep: &[bool],
    within: Option<&EdgeMask>,
) -> Vec<u32> {
    assert_eq!(keep.len(), topo.n_nodes(), "one flag per node");
    let kept = Bits(
        keep.par_chunks(64)
            .map(|c| {
                let bits = c.iter().enumerate();
                AtomicU64::new(bits.fold(0, |w, (i, &k)| w | u64::from(k) << i))
            })
            .collect(),
    );
    let mut labels = weak_joined(topo, within, None, |v| kept.get(v as usize));
    topo.canonical_labels(&mut labels);
    labels
}

/// [`connected_components_weak`], serially, compact over `linked` when given.
fn weak_over(topo: &Topology, mask: Option<&EdgeMask>, linked: Option<&Linked>) -> Vec<u32> {
    let width = linked.map_or(topo.n_nodes(), Linked::len);
    let node = |u: u32| linked.map_or(u, |l| l.nodes()[u as usize]);
    let at = |v: u32| linked.map_or(v, |l| l.compact(v));
    let mut ds = DisjointSet::new(width);
    let out = topo.out();
    for u in 0..width as u32 {
        let uo = node(u);
        match mask {
            None => out.for_each_neighbor(uo, |v| ds.union(u, at(v))),
            // Subgraph: only kept edges connect their endpoints.
            Some(m) => out.for_each_neighbor_row(uo, |v, e| {
                if m.keep(e) {
                    ds.union(u, at(v));
                }
            }),
        }
    }
    let labels: Vec<u32> = (0..width as u32).map(|u| ds.find(u)).collect();
    match linked {
        None => labels,
        Some(l) => l.expand_labels(&labels),
    }
}

/// A union-find shared between threads: each node's parent, a root its own.
///
/// A parent's id is below its child's: a join hooks the higher of two roots
/// under the lower, and path halving moves a node up to an ancestor. So the
/// parents never form a cycle, whatever the threads do, and a tree's root is
/// its smallest node. A node that has a parent is never a root again, and
/// only a root is hooked, so two nodes once in the same tree stay in one.
///
/// `Relaxed` is enough. A parent read late is still an ancestor. The one
/// step that must not act on old news, hooking a root, is a compare-exchange
/// on that root's own parent, which sees its latest value. The final reads
/// come after the loop's threads have joined.
pub(super) struct SharedSets(Vec<AtomicU32>);

impl SharedSets {
    pub(super) fn new(n: usize) -> Self {
        SharedSets((0..n as u32).into_par_iter().map(AtomicU32::new).collect())
    }

    /// The root of `x`'s tree as this thread sees it, halving the path. (It
    /// may have been hooked since: [`SharedSets::join`] checks.)
    #[inline]
    pub(super) fn root(&self, mut x: u32) -> u32 {
        loop {
            let p = self.0[x as usize].load(Relaxed);
            if p == x {
                return x;
            }
            let gp = self.0[p as usize].load(Relaxed);
            // Another thread's store may land after this one and put back an
            // older ancestor: still an ancestor, so only a longer path.
            if gp != p {
                self.0[x as usize].store(gp, Relaxed);
            }
            x = gp;
        }
    }

    /// Joins the sets of `a` and `b`. Returns a node above both in the one
    /// tree: the place to start the next join of `a` from.
    #[inline]
    fn join(&self, a: u32, b: u32) -> u32 {
        self.join_by(a, b, |_| {})
    }

    /// [`SharedSets::join`], calling `hooked` with the root that this join put
    /// under another one, if it did: each node at most once over all joins, and
    /// over all threads.
    #[inline]
    pub(super) fn join_by(&self, mut a: u32, mut b: u32, hooked: impl FnOnce(u32)) -> u32 {
        loop {
            a = self.root(a);
            b = self.root(b);
            if a == b {
                return a;
            }
            let (lo, hi) = if a < b { (a, b) } else { (b, a) };
            // Hook `hi` under `lo` only if `hi` is still a root. If it is
            // not, another thread hooked it: look for the roots again, from
            // here. (`lo` may have been hooked meanwhile; it is in its tree
            // all the same.)
            if self.0[hi as usize]
                .compare_exchange(hi, lo, Relaxed, Relaxed)
                .is_ok()
            {
                hooked(hi);
                return lo;
            }
        }
    }
}

/// [`connected_components_weak`] in parallel, compact over `linked` when
/// given: the partition of [`weak_over`], each component labelled by its
/// smallest node (see the module docs).
fn weak_parallel(topo: &Topology, mask: Option<&EdgeMask>, linked: Option<&Linked>) -> Vec<u32> {
    weak_joined(topo, mask, linked, |_| true)
}

/// [`weak_parallel`] over the edges whose two (compact) nodes `keep` holds
/// for.
fn weak_joined(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    linked: Option<&Linked>,
    keep: impl Fn(u32) -> bool + Sync + Send,
) -> Vec<u32> {
    if mask.is_some() {
        // Built here, not on first read inside the parallel loop.
        topo.out().edge_ids.get();
    }
    let view = View::new(topo, mask, linked);
    let sets = SharedSets::new(view.n);
    view.blocks().for_each(|nodes| {
        for u in nodes {
            let u = u as u32;
            if !keep(u) {
                continue;
            }
            // A node above `u` in its tree: each join starts where the last
            // one ended, not from `u` again.
            let mut up = u;
            view.each(u, |v| {
                if v != u && keep(v) {
                    up = sets.join(up, v);
                }
            });
        }
    });
    // Each node's root. The compact ids are in node order, so a component's
    // smallest compact id is its smallest node.
    let labels: Vec<u32> = (0..view.n as u32)
        .into_par_iter()
        .map(|u| sets.root(u))
        .collect();
    match linked {
        None => labels,
        Some(l) => l.expand_labels(&labels),
    }
}

/// Strongly connected component label per node, dense-indexed. Two nodes share
/// a label iff each is reachable from the other. Follows out-edges only — the
/// transpose is not needed. A component's label is the smallest original id
/// among its nodes, as for [`connected_components_weak`]. `O(n + m)`
/// serially; the parallel form finds the same components.
pub fn connected_components_strong(topo: &Topology, mask: Option<&EdgeMask>) -> Vec<u32> {
    let linked = linked_nodes(topo, mask);
    let mut labels = if parallel(topo.n_edges()) {
        strong_parallel(topo, mask, linked.as_ref())
    } else {
        strong_over(topo, mask, linked.as_ref())
    };
    topo.canonical_labels(&mut labels);
    labels
}

/// [`connected_components_strong`], serially, compact over `linked` when given.
fn strong_over(topo: &Topology, mask: Option<&EdgeMask>, linked: Option<&Linked>) -> Vec<u32> {
    // Discovery indices are `< n`, which fits `u32` (dense ids are `u32`), so the
    // max value is free to mark an unvisited node.
    const UNVISITED: u32 = u32::MAX;

    let n = linked.map_or(topo.n_nodes(), Linked::len);
    let node = |u: u32| linked.map_or(u, |l| l.nodes()[u as usize]);
    let at = |v: u32| linked.map_or(v, |l| l.compact(v));
    let out = topo.out();

    let mut index = vec![UNVISITED; n]; // discovery order per node
    let mut lowlink = vec![0u32; n];
    let mut on_stack = vec![false; n];
    let mut labels = vec![0u32; n];
    let mut scc_stack: Vec<u32> = Vec::new();
    let mut next_index: u32 = 0;

    // Explicit DFS: each frame is (node, cursor into its out-neighbours). Replaces
    // recursion so a long path can't blow the native stack. The cursor reads
    // either layout (#173).
    let mut call_stack: Vec<(u32, NeighborCursor)> = Vec::new();

    for start in 0..n as u32 {
        if index[start as usize] != UNVISITED {
            continue;
        }
        call_stack.push((start, out.cursor(node(start))));
        while let Some(&(v, _)) = call_stack.last() {
            // A node is pushed only while unvisited.
            if index[v as usize] == UNVISITED {
                // First time we reach v: stamp its index/lowlink, push to SCC stack.
                index[v as usize] = next_index;
                lowlink[v as usize] = next_index;
                next_index += 1;
                scc_stack.push(v);
                on_stack[v as usize] = true;
            }
            let step = out.advance(&mut call_stack.last_mut().unwrap().1);
            if let Some((x, k)) = step {
                // Subgraph: an edge masked out is not traversed (advance past it).
                if mask.is_some_and(|m| !m.keep(out.edge_ids[k])) {
                    continue;
                }
                let w = at(x);
                if index[w as usize] == UNVISITED {
                    call_stack.push((w, out.cursor(node(w)))); // descend into w
                } else if on_stack[w as usize] {
                    // Edge to a node still on the SCC stack: relax v's lowlink.
                    lowlink[v as usize] = lowlink[v as usize].min(index[w as usize]);
                }
            } else {
                // v's out-edges are exhausted; it roots an SCC iff lowlink == index.
                if lowlink[v as usize] == index[v as usize] {
                    loop {
                        let w = scc_stack.pop().expect("scc stack non-empty at a root");
                        on_stack[w as usize] = false;
                        labels[w as usize] = v; // representative = the root v
                        if w == v {
                            break;
                        }
                    }
                }
                call_stack.pop();
                // Propagate v's lowlink up the DFS-tree edge to its parent.
                if let Some(&(parent, _)) = call_stack.last() {
                    lowlink[parent as usize] = lowlink[parent as usize].min(lowlink[v as usize]);
                }
            }
        }
    }
    match linked {
        None => labels,
        Some(l) => l.expand_labels(&labels),
    }
}

/// No component yet, or no colour.
const NONE: u32 = u32::MAX;

/// A frontier shorter than this is propagated serially, until it grows past
/// [`FRONTIER_GROWN`]: a long chain then costs no pool round-trip per step.
/// (The tests use small thresholds, so that small graphs take every path.)
const FRONTIER_SERIAL: usize = if cfg!(test) { 8 } else { 1 << 10 };
const FRONTIER_GROWN: usize = if cfg!(test) { 64 } else { 1 << 14 };

/// Colouring rounds before what is left goes to serial Tarjan.
const MAX_ROUNDS: usize = 64;

/// What a colouring round may cost before serial Tarjan takes over: sweeps
/// over the nodes left; then the nodes read from frontiers, and those read by
/// the backward passes, each as a multiple of the nodes left. Where paths are
/// short a round takes 1 to 5 sweeps, a frontier of a few nodes, and backward
/// passes that read each node once or twice (8 sweeps and 12 passes on a
/// uniform graph of 3 edges per node).
const MAX_SWEEPS: usize = 16;
const MAX_READS: usize = 8;

/// The search of [`paths_are_long`]: its steps, and the nodes it has to
/// find in them, this share of those left up to a number (so that it costs
/// next to nothing on a large graph).
const PROBE_LEVELS: usize = 32;
const PROBE_SHARE: usize = 16;
const PROBE_NODES: usize = 1 << 18;

/// Fewer unassigned nodes than this go straight to serial Tarjan.
const SERIAL_REST: usize = if cfg!(test) { 16 } else { 1 << 12 };

/// [`connected_components_strong`] in parallel, compact over `linked` when
/// given: the partition of [`strong_over`], each component labelled by one
/// of its members (see the module docs).
fn strong_parallel(topo: &Topology, mask: Option<&EdgeMask>, linked: Option<&Linked>) -> Vec<u32> {
    let view = View::new(topo, mask, linked);
    let labels = strong_partition(&view);
    match linked {
        None => labels,
        Some(l) => l.expand_labels(&labels),
    }
}

/// Whether paths among the unassigned nodes `rest` look long: a breadth-first
/// search from the one with the most out-edges is still going after
/// [`PROBE_LEVELS`] steps and has found few nodes. Where paths are short it
/// finds enough of them in a handful of steps. One that runs out of nodes
/// says nothing. `seen` is clean, and left clean.
fn paths_are_long(view: &View, scc: &[AtomicU32], rest: &[u32], seen: &Bits) -> bool {
    let enough = (rest.len() / PROBE_SHARE).clamp(1, PROBE_NODES);
    let hub = rest
        .par_iter()
        .copied()
        .max_by_key(|&v| (view.out.degree(view.node(v)), std::cmp::Reverse(v)));
    let mut found: Vec<u32> = hub.into_iter().collect();
    found.iter().for_each(|&v| {
        seen.set(v as usize);
    });
    let (mut level, mut levels) = (0..found.len(), 0);
    while levels < PROBE_LEVELS && !level.is_empty() && found.len() < enough {
        let end = level.end;
        for i in level {
            view.each(found[i], |v| {
                if scc[v as usize].load(Relaxed) == NONE && !seen.set(v as usize) {
                    found.push(v);
                }
            });
            if found.len() >= enough {
                break;
            }
        }
        level = end..found.len();
        levels += 1;
    }
    found.iter().for_each(|&v| seen.clear(v as usize));
    !level.is_empty() && found.len() < enough
}

/// The strong components, in parallel: each node's component, named by one of
/// its members (not Tarjan's choice of member, which nothing needs: the
/// public kernel's labels are canonical).
fn strong_partition(view: &View) -> Vec<u32> {
    let n = view.n;
    let scc: Vec<AtomicU32> = (0..n)
        .into_par_iter()
        .map(|_| AtomicU32::new(NONE))
        .collect();
    let open = |v: u32| scc[v as usize].load(Relaxed) == NONE;

    // In-degree from unassigned nodes, self-loops aside (a self-loop puts no
    // second node in a component).
    let indeg: Vec<AtomicU32> = (0..n).into_par_iter().map(|_| AtomicU32::new(0)).collect();
    view.blocks().for_each(|nodes| {
        for u in nodes {
            let u = u as u32;
            view.each(u, |v| {
                if v != u {
                    indeg[v as usize].fetch_add(1, Relaxed);
                }
            })
        }
    });

    // `batch` has just been assigned: take its edges out of the in-degrees,
    // and assign each node left with none to a component of its own (nothing
    // unassigned reaches it, so nothing it reaches can reach back), until no
    // more are.
    let settle = |mut batch: Vec<u32>| {
        while !batch.is_empty() {
            let next: Vec<u32> = view.list_blocks(&batch).flat_map(&batch, |u, freed| {
                view.each(u, |v| {
                    if v != u && open(v) && indeg[v as usize].fetch_sub(1, Relaxed) == 1 {
                        freed.push(v);
                    }
                });
            });
            next.par_iter()
                .for_each(|&v| scc[v as usize].store(v, Relaxed));
            batch = next;
        }
    };
    let sources: Vec<u32> = (0..n as u32)
        .into_par_iter()
        .filter(|&v| indeg[v as usize].load(Relaxed) == 0)
        .collect();
    sources
        .par_iter()
        .for_each(|&v| scc[v as usize].store(v, Relaxed));
    settle(sources);
    let mut rest: Vec<u32> = (0..n as u32).into_par_iter().filter(|&v| open(v)).collect();

    let color: Vec<AtomicU32> = (0..n)
        .into_par_iter()
        .map(|_| AtomicU32::new(NONE))
        .collect();
    let queued = Bits::new(n);
    let reached = Bits::new(n);
    let mut rounds = 0;
    loop {
        // Trim sinks: a node none of whose edges leads to an unassigned node
        // (but itself) is a component of its own. A few passes, while they
        // pay.
        for _ in 0..4 {
            let sinks: Vec<u32> = view
                .list_blocks(&rest)
                .filter(&rest, |u| !view.any(u, |v| v != u && open(v)));
            sinks
                .par_iter()
                .for_each(|&v| scc[v as usize].store(v, Relaxed));
            let trimmed = sinks.len();
            settle(sinks);
            rest = rest.par_iter().copied().filter(|&v| open(v)).collect();
            if trimmed * 64 < rest.len() {
                break;
            }
        }
        if rest.is_empty() {
            break;
        }
        if rest.len() < SERIAL_REST
            || rounds == MAX_ROUNDS
            || paths_are_long(view, &scc, &rest, &reached)
        {
            tarjan_rest(view, &scc, &rest);
            break;
        }
        rounds += 1;

        // Colour: each unassigned node takes the smallest id that reaches it.
        rest.par_iter()
            .for_each(|&v| color[v as usize].store(v, Relaxed));
        // Lowers `v`'s colour to `c` if `v` is unassigned and its colour is
        // higher; whether it did. (A plain load first: most edges change
        // nothing, and the atomic update costs far more.)
        let lower = |v: u32, c: u32| {
            open(v)
                && color[v as usize].load(Relaxed) > c
                && color[v as usize].fetch_min(c, Relaxed) > c
        };
        let push = |u: u32, to: &mut Vec<u32>| {
            let c = color[u as usize].load(Relaxed);
            view.each(u, |v| {
                if v != u && lower(v, c) && !queued.set(v as usize) {
                    to.push(v);
                }
            });
        };
        // First, sweeps in id order: a node pushes its colour on when it has
        // changed since it last did (its `queued` bit), and a smaller id met
        // early in a sweep goes on in the same sweep. Each sweep does less;
        // once one changes little, a frontier takes over.
        rest.par_iter().for_each(|&v| {
            queued.set(v as usize);
        });
        let rest_blocks = view.list_blocks(&rest);
        let mut sweeps = 0;
        let settled = loop {
            let changed: usize = rest_blocks
                .map(|block| {
                    let mut changed = 0;
                    for &u in &rest[block] {
                        if !queued.get(u as usize) {
                            continue;
                        }
                        queued.clear(u as usize);
                        let c = color[u as usize].load(Relaxed);
                        view.each(u, |v| {
                            if v != u && lower(v, c) && !queued.set(v as usize) {
                                changed += 1;
                            }
                        });
                    }
                    changed
                })
                .iter()
                .sum();
            if changed * 64 < rest.len() {
                break true;
            }
            sweeps += 1;
            if sweeps == MAX_SWEEPS {
                break false;
            }
        };
        if !settled {
            tarjan_rest(view, &scc, &rest);
            break;
        }
        // Invariant: a node in `frontier` has its `queued` bit clear.
        let mut frontier: Vec<u32> = rest
            .par_iter()
            .copied()
            .filter(|&v| queued.get(v as usize))
            .collect();
        frontier.par_iter().for_each(|&v| queued.clear(v as usize));
        let mut reads = 0;
        while !frontier.is_empty() && reads <= MAX_READS * rest.len() {
            if frontier.len() < FRONTIER_SERIAL {
                let mut stack = frontier;
                stack.iter().for_each(|&v| {
                    queued.set(v as usize);
                });
                while let Some(u) = stack.pop() {
                    queued.clear(u as usize);
                    push(u, &mut stack);
                    reads += 1;
                    if stack.len() > FRONTIER_GROWN || reads > MAX_READS * rest.len() {
                        break;
                    }
                }
                stack.iter().for_each(|&v| queued.clear(v as usize));
                frontier = stack;
            } else {
                reads += frontier.len();
                let next: Vec<u32> = view
                    .list_blocks(&frontier)
                    .flat_map(&frontier, |u, to| push(u, to));
                next.par_iter().for_each(|&v| queued.clear(v as usize));
                frontier = next;
            }
        }
        if !frontier.is_empty() {
            tarjan_rest(view, &scc, &rest);
            break;
        }

        // The component of each colour's own node: the nodes of that colour
        // that reach it, found by passes that mark a node once one of its
        // out-neighbours of the same colour is marked.
        rest.par_iter().for_each(|&v| {
            if color[v as usize].load(Relaxed) == v {
                reached.set(v as usize);
            }
        });
        let mut pending: Vec<u32> = rest
            .par_iter()
            .copied()
            .filter(|&v| !reached.get(v as usize))
            .collect();
        let mut reads = 0;
        let converged = loop {
            let before = pending.len();
            reads += before;
            pending = view.list_blocks(&pending).filter(&pending, |v| {
                let c = color[v as usize].load(Relaxed);
                let back = view.any(v, |w| {
                    w != v
                        && reached.get(w as usize)
                        && open(w)
                        && color[w as usize].load(Relaxed) == c
                });
                if back {
                    reached.set(v as usize);
                }
                !back
            });
            if pending.len() == before {
                break true;
            }
            if reads > MAX_READS * rest.len() {
                break false;
            }
        };
        if !converged {
            tarjan_rest(view, &scc, &rest);
            break;
        }
        let found: Vec<u32> = rest
            .par_iter()
            .copied()
            .filter(|&v| reached.get(v as usize))
            .collect();
        found.par_iter().for_each(|&v| {
            reached.clear(v as usize);
            scc[v as usize].store(color[v as usize].load(Relaxed), Relaxed);
        });
        rest = rest.par_iter().copied().filter(|&v| open(v)).collect();
        if rest.is_empty() {
            break;
        }
        // (Unless nothing is left, when no in-degree matters any more.)
        settle(found);
        rest = rest.par_iter().copied().filter(|&v| open(v)).collect();
    }
    scc.into_iter().map(AtomicU32::into_inner).collect()
}

/// Serial Tarjan over the unassigned nodes `rest` (ascending), ignoring
/// assigned ones: assigns each a component, named by its Tarjan root here.
fn tarjan_rest(view: &View, scc: &[AtomicU32], rest: &[u32]) {
    let n = view.n;
    let out = view.out;
    let open = |v: u32| scc[v as usize].load(Relaxed) == NONE;
    let mut index = vec![NONE; n];
    let mut lowlink = vec![0u32; n];
    let mut on_stack = vec![false; n];
    let mut scc_stack: Vec<u32> = Vec::new();
    // (node, its next out-neighbour).
    let mut call_stack: Vec<(u32, NeighborCursor)> = Vec::new();
    let mut next_index = 0u32;
    for &start in rest {
        if index[start as usize] != NONE {
            continue;
        }
        index[start as usize] = next_index;
        lowlink[start as usize] = next_index;
        next_index += 1;
        scc_stack.push(start);
        on_stack[start as usize] = true;
        call_stack.push((start, out.cursor(view.node(start))));
        while let Some(top) = call_stack.last_mut() {
            let v = top.0;
            if let Some((x, k)) = out.advance(&mut top.1) {
                if view.mask.is_some_and(|m| !m.keep(out.edge_ids[k])) {
                    continue;
                }
                let w = view.at(x);
                if !open(w) {
                    continue;
                }
                if index[w as usize] == NONE {
                    index[w as usize] = next_index;
                    lowlink[w as usize] = next_index;
                    next_index += 1;
                    scc_stack.push(w);
                    on_stack[w as usize] = true;
                    call_stack.push((w, out.cursor(view.node(w))));
                } else if on_stack[w as usize] {
                    lowlink[v as usize] = lowlink[v as usize].min(index[w as usize]);
                }
            } else {
                if lowlink[v as usize] == index[v as usize] {
                    loop {
                        let w = scc_stack.pop().expect("scc stack non-empty at a root");
                        on_stack[w as usize] = false;
                        scc[w as usize].store(v, Relaxed);
                        if w == v {
                            break;
                        }
                    }
                }
                call_stack.pop();
                if let Some(&(parent, _)) = call_stack.last() {
                    lowlink[parent as usize] = lowlink[parent as usize].min(lowlink[v as usize]);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The compact runs (#326) give the full runs' labels.
    #[test]
    fn compact_runs_give_the_full_labels() {
        use crate::algo::linked::testing::{sparse, CASES};
        for &(seed, n, m) in CASES {
            let (t, mask) = sparse(seed, n, m);
            for mask in [None, Some(&mask)] {
                let linked = Linked::of(&t, mask);
                assert_eq!(
                    weak_over(&t, mask, Some(&linked)),
                    weak_over(&t, mask, None),
                    "weak: graph {seed}, masked {}",
                    mask.is_some()
                );
                assert_eq!(
                    strong_over(&t, mask, Some(&linked)),
                    strong_over(&t, mask, None),
                    "strong: graph {seed}, masked {}",
                    mask.is_some()
                );
            }
        }
    }

    #[test]
    fn two_components() {
        // {0,1,2} connected; {3,4} connected; edges directed but weak conn.
        let t = Topology::build(5, vec![0, 1, 3], vec![1, 2, 4]);
        let cc = connected_components_weak(&t, None);
        assert_eq!(cc[0], cc[1]);
        assert_eq!(cc[1], cc[2]);
        assert_eq!(cc[3], cc[4]);
        assert_ne!(cc[0], cc[3]);
    }

    #[test]
    fn strong_components_partition_directed_cycles() {
        // SCCs: {0,1,2} (a 3-cycle), {3,4} (a 2-cycle), {5} (isolated).
        // 2->3 links the first two but only one way, so they stay distinct.
        let t = Topology::build(6, vec![0, 1, 2, 2, 3, 4], vec![1, 2, 0, 3, 4, 3]);
        let scc = connected_components_strong(&t, None);
        assert_eq!(scc[0], scc[1]);
        assert_eq!(scc[1], scc[2]);
        assert_eq!(scc[3], scc[4]);
        // The three components are mutually distinct.
        assert_ne!(scc[0], scc[3]);
        assert_ne!(scc[0], scc[5]);
        assert_ne!(scc[3], scc[5]);
    }

    #[test]
    fn strong_differs_from_weak_on_a_directed_chain() {
        // 0->1->2: weakly one component, but strongly three singletons (no cycle).
        let t = Topology::build(3, vec![0, 1], vec![1, 2]);
        let weak = connected_components_weak(&t, None);
        assert_eq!(weak[0], weak[1]);
        assert_eq!(weak[1], weak[2]);
        let strong = connected_components_strong(&t, None);
        assert_ne!(strong[0], strong[1]);
        assert_ne!(strong[1], strong[2]);
        assert_ne!(strong[0], strong[2]);
    }

    /// `f` on a pool of `threads` workers (without `rayon`, serially).
    fn on_pool<T: Send>(threads: usize, f: impl FnOnce() -> T + Send) -> T {
        #[cfg(feature = "rayon")]
        {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .expect("thread pool builds")
                .install(f)
        }
        #[cfg(not(feature = "rayon"))]
        {
            let _ = threads;
            f()
        }
    }

    /// `labels` as the public kernels return them: canonical. Two label
    /// vectors name the same partition iff these are equal. Before that,
    /// checks what the canonical pass needs: every label is a node, and that
    /// node carries the label, so it is a member of the component.
    fn canonical(t: &Topology, mut labels: Vec<u32>) -> Vec<u32> {
        assert_eq!(labels.len(), t.n_nodes());
        for (v, &l) in labels.iter().enumerate() {
            assert!((l as usize) < labels.len(), "node {v}: label {l}");
            assert_eq!(labels[l as usize], l, "node {v}: label {l} is no member");
        }
        t.canonical_labels(&mut labels);
        labels
    }

    /// The parallel forms give the serial forms' partitions, each component
    /// labelled by a member (so the same canonical labels), on every pinned
    /// graph, at several pool sizes, run compact (#326) or not.
    #[test]
    fn parallel_forms_give_the_serial_partitions() {
        for (name, t, m) in pinned::graphs() {
            let m = m.as_ref();
            let linked = Linked::of(&t, m);
            for l in [None, Some(&linked)] {
                let weak = canonical(&t, weak_over(&t, m, l));
                let strong = canonical(&t, strong_over(&t, m, l));
                for threads in [1, 2, 3, 8] {
                    let (w, s) = on_pool(threads, || {
                        (weak_parallel(&t, m, l), strong_parallel(&t, m, l))
                    });
                    let compact = l.is_some();
                    // The weak form's own labels: a component's smallest node.
                    for (v, &r) in w.iter().enumerate() {
                        assert!(r as usize <= v, "weak: {name}, node {v} under {r}");
                    }
                    assert_eq!(
                        canonical(&t, w),
                        weak,
                        "weak: {name}, {threads} threads, compact {compact}"
                    );
                    assert_eq!(
                        canonical(&t, s),
                        strong,
                        "strong: {name}, {threads} threads, compact {compact}"
                    );
                }
            }
        }
    }

    /// The same on the packed layout (#173) and on a relabelled build
    /// (#172), where a component's smallest node is not its canonical label.
    #[test]
    fn parallel_forms_on_packed_and_relabelled_graphs() {
        use crate::algo::linked::testing::sparse;
        use crate::topology::NodeOrder;
        let (plain, mask) = sparse(31, 20_000, 30_000);
        let (src, dst): (Vec<u32>, Vec<u32>) = (0..plain.n_nodes() as u32)
            .flat_map(|u| {
                let mut row = Vec::new();
                plain.out().for_each_neighbor(u, |v| row.push((u, v)));
                row
            })
            .unzip();
        let relabelled = Topology::build_ordered(plain.n_nodes(), src, dst, NodeOrder::InDegree);
        let packed = sparse(31, 20_000, 30_000).0.compressed(None);
        assert!(packed.out().is_packed());
        for (name, t, masks) in [
            ("plain", &plain, vec![None, Some(&mask)]),
            ("relabelled", &relabelled, vec![None]),
            ("packed", &packed, vec![None, Some(&mask)]),
        ] {
            for m in masks {
                let linked = Linked::of(t, m);
                for l in [None, Some(&linked)] {
                    let weak = canonical(t, weak_over(t, m, l));
                    let strong = canonical(t, strong_over(t, m, l));
                    for threads in [1, 4] {
                        let (w, s) = on_pool(threads, || {
                            (weak_parallel(t, m, l), strong_parallel(t, m, l))
                        });
                        let case = format!(
                            "{name}, masked {}, compact {}, {threads} threads",
                            m.is_some(),
                            l.is_some()
                        );
                        assert_eq!(canonical(t, w), weak, "weak: {case}");
                        assert_eq!(canonical(t, s), strong, "strong: {case}");
                    }
                }
            }
        }
    }

    /// Many threads joining the same few sets at once: a star (every join
    /// hooks under, or is, the hub), a path against the id order (every join
    /// hooks a root that the next join needs) and a clique.
    #[test]
    fn parallel_weak_under_contention() {
        let n = 40_000u32;
        let clique = 300u32;
        let graphs: [(u32, Vec<u32>, Vec<u32>); 3] = [
            (n, (1..n).collect(), vec![0; n as usize - 1]),
            (n, (0..n - 1).rev().collect(), (1..n).rev().collect()),
            (
                clique + 5,
                (0..clique).flat_map(|i| vec![i; clique as usize]).collect(),
                (0..clique).flat_map(|_| 0..clique).collect(),
            ),
        ];
        for (n, src, dst) in graphs {
            let t = Topology::build(n as usize, src, dst);
            let want = canonical(&t, weak_over(&t, None, None));
            for threads in [2, 4, 8] {
                for _ in 0..4 {
                    let w = on_pool(threads, || weak_parallel(&t, None, None));
                    assert_eq!(canonical(&t, w), want, "{threads} threads");
                }
            }
        }
    }

    /// Long cycles, in id order, against it, and with chords, through the
    /// colouring's serial frontier and its fallback to serial Tarjan.
    /// Where paths are long, with a hub whose search says so and with one
    /// that reaches a few nodes only, so that a round's own limits do.
    #[test]
    fn parallel_strong_where_paths_are_long() {
        use crate::algo::rng::{shuffled_order, SplitMix64};
        let side = 70u32;
        let n = side * side;
        let grid = (0..n).flat_map(|v| {
            let across = (v % side + 1 < side).then_some((v, v + 1));
            across
                .into_iter()
                .chain((v + side < n).then_some((v, v + side)))
        });
        let path = (0..n - 1).map(|v| (v, v + 1));
        let shapes: [Vec<(u32, u32)>; 2] = [grid.collect(), path.collect()];
        let mut rng = SplitMix64::keyed(231, 0);
        for one_way in [0, 10, 40] {
            for (shape, pocket) in shapes.iter().flat_map(|s| [(s, false), (s, true)]) {
                let number = shuffled_order(n as usize, one_way);
                let mut edges: Vec<(u32, u32)> = Vec::new();
                for &(a, b) in shape {
                    let (a, b) = (number[a as usize], number[b as usize]);
                    edges.push((a, b));
                    if rng.below_u64(100) >= one_way {
                        edges.push((b, a));
                    }
                }
                if pocket {
                    // The most out-edges, and nowhere to go.
                    edges.extend((1..9).flat_map(|i| [(n, n + i), (n + i, n)]));
                }
                let (src, dst) = edges.into_iter().unzip();
                let t = Topology::build(n as usize + 9, src, dst);
                let want = canonical(&t, strong_over(&t, None, None));
                for threads in [1, 4] {
                    let got = on_pool(threads, || strong_parallel(&t, None, None));
                    assert_eq!(canonical(&t, got), want, "{one_way}% one way, {pocket}");
                }
            }
        }
    }

    #[test]
    fn parallel_strong_on_long_cycles() {
        let n = 5_000u32;
        let graphs: [(Vec<u32>, Vec<u32>); 3] = [
            ((0..n).collect(), (0..n).map(|i| (i + 1) % n).collect()),
            ((0..n).collect(), (0..n).map(|i| (i + n - 1) % n).collect()),
            (
                (0..n).chain((0..n).step_by(7)).collect(),
                (0..n)
                    .map(|i| (i + 1) % n)
                    .chain((0..n).step_by(7).map(|i| (i * 31) % n))
                    .collect(),
            ),
        ];
        for (src, dst) in graphs {
            let t = Topology::build(n as usize, src, dst);
            for threads in [1, 4] {
                let s = on_pool(threads, || strong_parallel(&t, None, None));
                assert_eq!(canonical(&t, s), canonical(&t, strong_over(&t, None, None)));
            }
        }
    }

    /// Exact outputs pinned against the serial kernels as they were before the
    /// parallel versions (#383): a label per node on small graphs, and an FNV-1a
    /// hash of the whole label vector on generated ones. Any change to a serial
    /// form's label, not only to the partition, fails here. The parallel forms
    /// are held to the partition (URSA-67).
    mod pinned {
        use super::*;
        use crate::algo::linked::testing::{next, sparse};

        pub(crate) fn fnv(labels: &[u32]) -> u64 {
            labels.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &l| {
                l.to_le_bytes()
                    .iter()
                    .fold(h, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
            })
        }

        /// A random permutation of `0..n`.
        fn perm(st: &mut u64, n: usize) -> Vec<u32> {
            let mut p: Vec<u32> = (0..n as u32).collect();
            for i in (1..n).rev() {
                p.swap(i, (next(st) % (i as u64 + 1)) as usize);
            }
            p
        }

        /// `m` uniform random edges over `n` nodes.
        fn uniform(seed: u64, n: usize, m: usize) -> Topology {
            let mut st = seed;
            let (s, d): (Vec<u32>, Vec<u32>) = (0..m)
                .map(|_| {
                    let a = (next(&mut st) % n as u64) as u32;
                    (a, (next(&mut st) % n as u64) as u32)
                })
                .unzip();
            Topology::build(n, s, d)
        }

        /// `m` R-MAT edges over `2^scale` nodes (many left isolated).
        fn rmat(seed: u64, scale: u32, m: usize) -> Topology {
            let mut st = seed;
            let (a, ab, abc) = (0.57, 0.76, 0.95);
            let (s, d): (Vec<u32>, Vec<u32>) = (0..m)
                .map(|_| {
                    let (mut s, mut d) = (0u32, 0u32);
                    for _ in 0..scale {
                        let r = (next(&mut st) >> 11) as f64 / (1u64 << 53) as f64;
                        s = s << 1 | u32::from(r >= ab);
                        d = d << 1 | u32::from((r >= a && r < ab) || r >= abc);
                    }
                    (s, d)
                })
                .unzip();
            Topology::build(1 << scale, s, d)
        }

        /// Many small components (paths, cycles, stars, cliques, self-loops,
        /// lone nodes) of 1 to 9 nodes, their ids scattered by a permutation.
        fn small_components(seed: u64, n: usize) -> Topology {
            let mut st = seed;
            let p = perm(&mut st, n);
            let (mut s, mut d) = (Vec::new(), Vec::new());
            let mut at = 0usize;
            while at < n {
                let k = (1 + next(&mut st) % 9).min((n - at) as u64) as usize;
                let g = &p[at..at + k];
                match next(&mut st) % 5 {
                    0 => (1..k).for_each(|i| {
                        s.push(g[i - 1]);
                        d.push(g[i]);
                    }),
                    1 => (0..k).for_each(|i| {
                        s.push(g[i]);
                        d.push(g[(i + 1) % k]);
                    }),
                    2 => (1..k).for_each(|i| {
                        s.push(g[i]);
                        d.push(g[0]);
                    }),
                    3 => (0..k).for_each(|i| {
                        (0..k).filter(|&j| j != i).for_each(|j| {
                            s.push(g[i]);
                            d.push(g[j]);
                        })
                    }),
                    _ => g.iter().for_each(|&v| {
                        s.push(v);
                        d.push(v);
                    }),
                }
                at += k;
            }
            Topology::build(n, s, d)
        }

        /// One giant component: a directed cycle through every node in a random
        /// order, plus `extra` random edges.
        fn giant(seed: u64, n: usize, extra: usize) -> Topology {
            let mut st = seed;
            let p = perm(&mut st, n);
            let (mut s, mut d): (Vec<u32>, Vec<u32>) =
                (0..n).map(|i| (p[i], p[(i + 1) % n])).unzip();
            for _ in 0..extra {
                s.push((next(&mut st) % n as u64) as u32);
                d.push((next(&mut st) % n as u64) as u32);
            }
            Topology::build(n, s, d)
        }

        /// Directed cycles of 2 to 20 nodes (and some paths), scattered, each
        /// linked from one earlier group so the groups form a DAG, with a
        /// self-loop now and then: many strong components in few weak ones.
        fn cycles(seed: u64, n: usize) -> Topology {
            let mut st = seed;
            let p = perm(&mut st, n);
            let (mut s, mut d) = (Vec::new(), Vec::new());
            let mut heads: Vec<u32> = Vec::new();
            let mut at = 0usize;
            while at < n {
                let k = (2 + next(&mut st) % 19).min((n - at) as u64) as usize;
                let g = &p[at..at + k];
                if k > 1 && !next(&mut st).is_multiple_of(4) {
                    (0..k).for_each(|i| {
                        s.push(g[i]);
                        d.push(g[(i + 1) % k]);
                    });
                } else {
                    (1..k).for_each(|i| {
                        s.push(g[i - 1]);
                        d.push(g[i]);
                    });
                }
                if next(&mut st).is_multiple_of(7) {
                    s.push(g[0]);
                    d.push(g[0]);
                }
                let pick = (next(&mut st) % (heads.len() as u64 + 1)) as usize;
                if let Some(&h) = heads.get(pick) {
                    s.push(h);
                    d.push(g[(next(&mut st) % k as u64) as usize]);
                }
                heads.push(g[(next(&mut st) % k as u64) as usize]);
                at += k;
            }
            Topology::build(n, s, d)
        }

        /// A random graph with a self-loop on about every third node.
        fn self_loops(seed: u64, n: usize, m: usize) -> Topology {
            let mut st = seed;
            let (mut s, mut d) = (Vec::new(), Vec::new());
            for _ in 0..m {
                s.push((next(&mut st) % n as u64) as u32);
                d.push((next(&mut st) % n as u64) as u32);
            }
            for v in 0..n as u32 {
                if next(&mut st).is_multiple_of(3) {
                    s.push(v);
                    d.push(v);
                }
            }
            Topology::build(n, s, d)
        }

        /// A mask keeping about `keep` edges in 8.
        fn mask(seed: u64, m: usize, keep: u64) -> EdgeMask {
            let mut st = seed;
            let k: Vec<bool> = (0..m).map(|_| next(&mut st) % 8 < keep).collect();
            EdgeMask::from_bools(&k)
        }

        /// The pinned graphs: a name, the topology and a mask.
        pub(crate) fn graphs() -> Vec<(&'static str, Topology, Option<EdgeMask>)> {
            let mut g: Vec<(&'static str, Topology, Option<EdgeMask>)> = vec![
                ("uniform sparse", uniform(11, 5_000, 4_000), None),
                ("uniform dense", uniform(12, 4_000, 40_000), None),
                ("rmat", rmat(13, 14, 60_000), None),
                ("small components", small_components(14, 20_000), None),
                ("giant", giant(15, 12_000, 30_000), None),
                ("giant, a path", giant(16, 30_000, 0), None),
                ("cycles", cycles(17, 20_000), None),
                ("self-loops", self_loops(18, 3_000, 2_500), None),
            ];
            let t = rmat(19, 13, 30_000);
            let m = mask(20, t.n_edges(), 5);
            g.push(("rmat, masked", t, Some(m)));
            let t = cycles(21, 10_000);
            let m = mask(22, t.n_edges(), 7);
            g.push(("cycles, masked", t, Some(m)));
            // Isolated vertices, as #326 has them: the compact runs.
            let (t, m) = sparse(23, 40_000, 9_000);
            g.push(("isolated", sparse(23, 40_000, 9_000).0, None));
            g.push(("isolated, masked", t, Some(m)));
            g
        }

        /// (weak hash, strong hash) per graph of [`graphs`], from the serial
        /// kernels before #383: the roots (union-find, Tarjan) that the serial
        /// forms still find. The public kernels relabel them canonically
        /// since #150/#172 (see [`canonical`]).
        const PINNED: &[(&str, u64, u64)] = &[
            ("uniform sparse", 0xd969d63f3e302fac, 0x5b35d2f40009d715),
            ("uniform dense", 0x35da70bdb324c525, 0x2c36c2471ceec525),
            ("rmat", 0x389a40a3b0ca34bf, 0x9ec683b86cb6f611),
            ("small components", 0x0608503661e8db16, 0xa3506ef85af28733),
            ("giant", 0x207327a55dadd625, 0x810efd6d3c240925),
            ("giant, a path", 0x792fc743ff1f1025, 0xe94d157b19346225),
            ("cycles", 0x5f935d30b79ecd4e, 0x2612d677587752c1),
            ("self-loops", 0xa99d05d5b6074213, 0xc0d981f1dd370ef0),
            ("rmat, masked", 0x7cb3611586dd14d9, 0xffabc2fe691bf0af),
            ("cycles, masked", 0x39efc3fc11cf1a36, 0xa21f5009fec93113),
            ("isolated", 0x4fce32e9c714b779, 0xe166896181a7b329),
            ("isolated, masked", 0x5228bbcd6fb3536d, 0xe70c68a66c38d11d),
        ];

        #[test]
        fn generated_graphs_keep_their_labels() {
            let graphs = graphs();
            assert_eq!(graphs.len(), PINNED.len());
            for ((name, t, m), &(pname, weak, strong)) in graphs.iter().zip(PINNED) {
                assert_eq!(*name, pname);
                let l = linked_nodes(t, m.as_ref());
                let w = weak_over(t, m.as_ref(), l.as_ref());
                let s = strong_over(t, m.as_ref(), l.as_ref());
                assert_eq!(fnv(&w), weak, "weak roots changed: {name}");
                assert_eq!(fnv(&s), strong, "strong roots changed: {name}");
                // The public kernels: the same partitions, labelled canonically.
                let public_w = connected_components_weak(t, m.as_ref());
                let public_s = connected_components_strong(t, m.as_ref());
                assert_eq!(public_w, canonical(&w), "weak labels: {name}");
                assert_eq!(public_s, canonical(&s), "strong labels: {name}");
                // The parallel forms, whatever the graph's size: the same
                // partitions, so the same canonical labels.
                let w = weak_parallel(t, m.as_ref(), l.as_ref());
                let s = strong_parallel(t, m.as_ref(), l.as_ref());
                assert_eq!(canonical(&w), public_w, "parallel weak: {name}");
                assert_eq!(canonical(&s), public_s, "parallel strong: {name}");
            }
        }

        /// `labels` relabelled by the smallest node of each part, checked to
        /// be the same partition.
        fn canonical(labels: &[u32]) -> Vec<u32> {
            let mut least = std::collections::HashMap::new();
            let out: Vec<u32> = labels
                .iter()
                .enumerate()
                .map(|(v, &l)| *least.entry(l).or_insert(v as u32))
                .collect();
            for (v, (&a, &b)) in labels.iter().zip(&out).enumerate() {
                assert_eq!(labels[b as usize], a, "node {v}");
            }
            out
        }

        #[test]
        fn small_graphs_keep_their_labels() {
            // 0->1->2->0, 3->4->6<->7, 8->3, 5 with a self-loop.
            let t = Topology::build(
                9,
                vec![0, 1, 2, 3, 4, 6, 7, 8, 5],
                vec![1, 2, 0, 4, 6, 7, 6, 3, 5],
            );
            assert_eq!(
                connected_components_weak(&t, None),
                vec![0, 0, 0, 3, 3, 5, 3, 3, 3]
            );
            assert_eq!(
                connected_components_strong(&t, None),
                vec![0, 0, 0, 3, 4, 5, 6, 6, 8]
            );
            // A star into the hub 3, and the hub's own self-loop.
            let t = Topology::build(6, vec![0, 1, 2, 4, 5, 3], vec![3, 3, 3, 3, 3, 3]);
            assert_eq!(connected_components_weak(&t, None), vec![0, 0, 0, 0, 0, 0]);
            assert_eq!(
                connected_components_strong(&t, None),
                vec![0, 1, 2, 3, 4, 5]
            );
            // A DFS that enters the cycle {2,4,5} at 4, not at its smallest
            // id: its Tarjan root is 4, its label 2 (#150).
            let t = Topology::build(6, vec![0, 1, 4, 5, 2, 1], vec![1, 4, 5, 2, 4, 3]);
            assert_eq!(connected_components_weak(&t, None), vec![0, 0, 0, 0, 0, 0]);
            assert_eq!(strong_over(&t, None, None), vec![0, 1, 4, 3, 4, 4]);
            assert_eq!(
                connected_components_strong(&t, None),
                vec![0, 1, 2, 3, 2, 2]
            );
        }
    }
}
