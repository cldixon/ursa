//! A whole anchored chain of fixed-length edges, `(a WHERE a.id = 7)-[]->(b)
//! -[]->(c)`, as one operator over dense node numbers (URSA-79).
//!
//! Lowered, each edge of such a chain is a path search of its own that gives
//! user ids, and the searches are hash-joined to each other and to the
//! vertex tables on those ids ([`super::pattern`]): each hop turns `u32`
//! nodes into ids and back, a search runs once more for every later search
//! that starts from what it reached, and the first row waits for the last.
//! [`super::pattern_fuse`] finds the join tree in the physical plan and puts
//! a [`PatternExpandExec`] in its place. It carries the `u32` bindings through
//! every hop, looks a node's vertex-table row up by its number, and reads
//! ids and properties once, for the rows it gives.
//!
//! ## The rows and their order
//!
//! The rows are the joins'. So is their order, where the joins have one: an
//! inner hash join gives its probe side's rows in order, and for each of them
//! the build side's matches in order, so a tree of them read as one partition
//! orders its rows by its leaves, the last probe side first ([`Leaf`]). A
//! leaf that is an edge orders by its start node, as its search takes them
//! (the pattern's own starts in the order they are given, any later ones by
//! id), then by edge row; a vertex table orders by its rows. The operator
//! walks the leaves in that order, each a loop inside the one before it
//! ([`Access`]). Over several partitions the joins' rows come in no fixed
//! order; where the rows are the query's, the operator gives them in this one,
//! whatever the thread count.
//!
//! ## How
//!
//! 1. *Reach.* From the start nodes, the distinct nodes each hop reaches,
//!    and how many edges it follows to them, against `ursa.max_paths` as each
//!    search counts them.
//! 2. *Vertex rows.* The rows of each vertex table in the tree at the nodes
//!    reached: by row number where the table is the one Parquet file whose
//!    rows number the index's nodes and few of its rows are needed
//!    ([`super::vertex_rows`]), else by reading it.
//! 3. *Rows.* The outermost loop is cut into ranges, a window of which is
//!    enumerated at a time, on every thread, each into batches it stops at;
//!    batches are handed on in range order. What is above asks for the next
//!    ones, so a `LIMIT` stops the rest from being found. Under an operator
//!    that works on every partition at once and in no order (a partial
//!    aggregate, a sort, a hash repartition), each partition takes the next
//!    range none has and gives its rows ([`Share`]).

use std::collections::VecDeque;
use std::fmt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};

use datafusion::arrow::array::{ArrayRef, AsArray, UInt32Array};
use datafusion::arrow::datatypes::SchemaRef;
use datafusion::arrow::record_batch::RecordBatch;
use datafusion::common::cast::as_boolean_array;
use datafusion::common::tree_node::TreeNodeRecursion;
use datafusion::error::{DataFusionError, Result};
use datafusion::execution::TaskContext;
use datafusion::physical_expr::{EquivalenceProperties, PhysicalExpr};
use datafusion::physical_plan::execution_plan::{Boundedness, EmissionType};
use datafusion::physical_plan::metrics::{
    BaselineMetrics, Count, ExecutionPlanMetricsSet, MetricBuilder, MetricsSet,
};
use datafusion::physical_plan::stream::RecordBatchStreamAdapter;
use datafusion::physical_plan::{
    DisplayAs, DisplayFormatType, ExecutionPlan, Partitioning, PlanProperties,
    SendableRecordBatchStream,
};
use futures::{FutureExt, StreamExt, TryStreamExt};
use rustc_hash::FxHashMap;
use ursa_core::id_map::IdColumn;
use ursa_core::Topology;

use super::exec::{search_keys, unweighted_index, Edges, PathSearchExec};
use super::id_batches::{concat_fitting, Column, GraphRows, Ids};
use super::index::GraphIndex;
use super::path_search::{self, Search};
use super::pattern::Direction;
use super::shared_search::SharedRun;
use super::vertex_rows;

/// Rows per output batch.
const BATCH_ROWS: usize = 8192;

/// A leaf of the join tree, for the order of its rows (see the module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Leaf {
    /// The edges of hop `i`, from node `i` to node `i + 1` of the chain.
    Hop(usize),
    /// The rows of vertex table `i`.
    Vertex(usize),
}

/// A vertex table joined to a node of the chain.
#[derive(Debug, Clone)]
pub(super) struct VertexLeaf {
    pub plan: Arc<dyn ExecutionPlan>,
    /// Its key's column in `plan`.
    pub key: usize,
    /// The node of the chain it is joined to.
    pub node: usize,
    /// Whether it is the table whose rows number the index's nodes, so rows
    /// may be read by number (see [`super::vertex_rows`]).
    pub numbered: bool,
}

/// A column the operator gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Output {
    /// The id of node `i` of the chain.
    Node(usize),
    /// A column of a vertex table's row.
    Vertex { leaf: usize, column: usize },
}

/// A condition on a node's id.
#[derive(Debug, Clone)]
pub(super) struct NodeFilter {
    pub node: usize,
    /// Over a batch of one column, `id`.
    pub predicate: Arc<dyn PhysicalExpr>,
    pub id: SchemaRef,
}

/// What the operator matches and gives.
#[derive(Debug, Clone)]
pub(super) struct Chain {
    /// The way each hop follows its edges.
    pub hops: Vec<Direction>,
    /// The leaves, the one the rows are ordered by first coming first.
    pub order: Vec<Leaf>,
    pub filters: Vec<NodeFilter>,
    pub output: Vec<Output>,
}

/// The operator (see the module docs).
#[derive(Debug)]
pub struct PatternExpandExec {
    /// The first hop's search: the chain's index, and its start nodes.
    root: Arc<PathSearchExec>,
    vertices: Vec<VertexLeaf>,
    chain: Chain,
    fetch: Option<usize>,
    /// What its partitions share the matches of. One gives them in order;
    /// several, each a part, in none.
    shared: SharedRun<Prepared>,
    schema: SchemaRef,
    properties: Arc<PlanProperties>,
    metrics: ExecutionPlanMetricsSet,
}

impl PatternExpandExec {
    pub(super) fn new(
        root: Arc<PathSearchExec>,
        vertices: Vec<VertexLeaf>,
        chain: Chain,
        fetch: Option<usize>,
        schema: SchemaRef,
        partitions: usize,
    ) -> Self {
        let properties = Arc::new(PlanProperties::new(
            EquivalenceProperties::new(Arc::clone(&schema)),
            Partitioning::UnknownPartitioning(partitions),
            EmissionType::Incremental,
            Boundedness::Bounded,
        ));
        Self {
            root,
            vertices,
            chain,
            fetch,
            shared: SharedRun::new(partitions),
            schema,
            properties,
            metrics: ExecutionPlanMetricsSet::new(),
        }
    }

    pub(super) fn root(&self) -> &PathSearchExec {
        &self.root
    }

    /// This operator with its first search `root` in place of its own.
    pub(super) fn with_root(&self, root: PathSearchExec) -> Self {
        Self::new(
            Arc::new(root),
            self.vertices.clone(),
            self.chain.clone(),
            self.fetch,
            Arc::clone(&self.schema),
            self.partitions(),
        )
    }

    /// This operator with its matches spread over `partitions`.
    pub(super) fn with_partitions(&self, partitions: usize) -> Self {
        Self::new(
            Arc::clone(&self.root),
            self.vertices.clone(),
            self.chain.clone(),
            self.fetch,
            Arc::clone(&self.schema),
            partitions,
        )
    }

    fn partitions(&self) -> usize {
        self.properties.partitioning.partition_count()
    }
}

impl DisplayAs for PatternExpandExec {
    fn fmt_as(&self, _t: DisplayFormatType, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "PatternExpandExec: graph={}, match=", self.root.graph())?;
        write!(f, "()")?;
        for hop in &self.chain.hops {
            let arrow = match hop {
                Direction::Right => "-[]->",
                Direction::Left => "<-[]-",
                Direction::Any => "-[]-",
            };
            write!(f, "{arrow}()")?;
        }
        let names: Vec<&str> = self
            .schema
            .fields()
            .iter()
            .map(|c| c.name().as_str())
            .collect();
        write!(f, ", projection=[{}]", names.join(", "))?;
        for (i, filter) in self.chain.filters.iter().enumerate() {
            let sep = if i == 0 { ", filter=" } else { " AND " };
            write!(f, "{sep}{}", filter.predicate)?;
        }
        if let Some(n) = self.fetch {
            write!(f, ", fetch={n}")?;
        }
        if self.partitions() > 1 {
            write!(f, ", partitions={}", self.partitions())?;
        }
        self.root.fmt_held(f)
    }
}

impl ExecutionPlan for PatternExpandExec {
    fn name(&self) -> &str {
        "PatternExpandExec"
    }

    fn properties(&self) -> &Arc<PlanProperties> {
        &self.properties
    }

    /// The first search's own inputs (its edges, the vertex keys and the
    /// start nodes), then the vertex tables.
    fn children(&self) -> Vec<&Arc<dyn ExecutionPlan>> {
        let mut children = self.root.children();
        children.extend(self.vertices.iter().map(|v| &v.plan));
        children
    }

    fn metrics(&self) -> Option<MetricsSet> {
        Some(self.metrics.clone_inner())
    }

    fn benefits_from_input_partitioning(&self) -> Vec<bool> {
        vec![false; self.children().len()]
    }

    fn fetch(&self) -> Option<usize> {
        self.fetch
    }

    fn apply_expressions(
        &self,
        f: &mut dyn FnMut(&Arc<dyn PhysicalExpr>) -> Result<TreeNodeRecursion>,
    ) -> Result<TreeNodeRecursion> {
        for filter in &self.chain.filters {
            if f(&filter.predicate)? == TreeNodeRecursion::Stop {
                return Ok(TreeNodeRecursion::Stop);
            }
        }
        Ok(TreeNodeRecursion::Continue)
    }

    fn with_new_children(
        self: Arc<Self>,
        mut children: Vec<Arc<dyn ExecutionPlan>>,
    ) -> Result<Arc<dyn ExecutionPlan>> {
        let own = self.root.children().len();
        if children.len() != own + self.vertices.len() {
            return Err(DataFusionError::Internal(format!(
                "PatternExpandExec has {} children; got {}",
                own + self.vertices.len(),
                children.len()
            )));
        }
        let vertices = children
            .split_off(own)
            .into_iter()
            .zip(&self.vertices)
            .map(|(plan, v)| VertexLeaf { plan, ..v.clone() })
            .collect();
        let root = self.root.with_children(children)?;
        Ok(Arc::new(Self::new(
            Arc::new(root),
            vertices,
            self.chain.clone(),
            self.fetch,
            Arc::clone(&self.schema),
            self.partitions(),
        )))
    }

    fn execute(
        &self,
        partition: usize,
        context: Arc<TaskContext>,
    ) -> Result<SendableRecordBatchStream> {
        let partitions = self.partitions();
        if partition >= partitions {
            return Err(DataFusionError::Internal(format!(
                "PatternExpandExec has {partitions} partitions; asked for {partition}"
            )));
        }
        let fetch = self.fetch;
        let prepared = self.shared.of(&context, || {
            Run {
                edges: self.root.edges().clone(),
                input: Arc::clone(self.root.input()),
                starts: Arc::clone(self.root.starts()),
                vertices: self.vertices.clone(),
                chain: self.chain.clone(),
                schema: Arc::clone(&self.schema),
                expanded: MetricBuilder::new(&self.metrics).counter("expanded", 0),
                vertex_rows: MetricBuilder::new(&self.metrics).counter("vertex_rows", 0),
                context: Arc::clone(&context),
            }
            .prepare()
            .boxed()
        });
        let baseline = BaselineMetrics::new(&self.metrics, partition);
        let matches = async move {
            let prepared = prepared.await.map_err(DataFusionError::Shared)?;
            Ok::<_, DataFusionError>(match partitions {
                1 => in_order(Matches::new(prepared, fetch)).boxed(),
                n => {
                    let mut share = Share::new(prepared, n, fetch);
                    futures::stream::poll_fn(move |cx| share.poll(cx)).boxed()
                }
            })
        };
        let stream = futures::stream::once(matches)
            .try_flatten()
            .inspect_ok(move |batch| {
                baseline.record_output(batch.num_rows());
            });
        Ok(Box::pin(RecordBatchStreamAdapter::new(
            Arc::clone(&self.schema),
            stream,
        )))
    }
}

/// One execution of the operator.
struct Run {
    edges: Edges,
    input: Arc<dyn ExecutionPlan>,
    starts: Arc<dyn ExecutionPlan>,
    vertices: Vec<VertexLeaf>,
    chain: Chain,
    schema: SchemaRef,
    expanded: Count,
    /// The rows read of the vertex tables: those needed, or the whole tables.
    vertex_rows: Count,
    context: Arc<TaskContext>,
}

fn failed(e: crate::blocking::BlockingError) -> DataFusionError {
    DataFusionError::Execution(format!("a pattern's expansion failed: {e}"))
}

impl Run {
    /// Steps 1 and 2 of the module docs.
    async fn prepare(self) -> Result<Prepared> {
        let max_paths = crate::options::max_paths(self.context.session_config());
        let index = unweighted_index(&self.edges, self.input, &self.context).await?;
        let starts = search_keys(&self.starts, "start nodes", &self.edges, &self.context).await?;
        // 1. The nodes each hop reaches.
        let chain = self.chain.clone();
        let at: Vec<usize> = self.vertices.iter().map(|v| v.node).collect();
        let reached = {
            let index = Arc::clone(&index);
            crate::run_blocking(move || Reached::from(&index, &starts, &chain, &at, max_paths))
                .await
                .map_err(failed)??
        };
        self.expanded.add(reached.expanded);
        // 2. The vertex rows at them.
        let mut rows = Vec::with_capacity(self.vertices.len());
        for leaf in &self.vertices {
            let needed = Arc::clone(&reached.nodes[leaf.node]);
            let (found, read) = vertex_rows::read(leaf, needed, &index, &self.context).await?;
            self.vertex_rows.add(read);
            rows.push((leaf.node, found));
        }
        let (chain, schema) = (self.chain, self.schema);
        crate::run_blocking(move || Prepared::new(index, chain, reached, rows, schema))
            .await
            .map_err(failed)
    }
}

/// The batches of `matches`, found as they are asked for.
fn in_order(matches: Matches) -> impl futures::Stream<Item = Result<RecordBatch>> + Send {
    futures::stream::try_unfold(matches, |mut matches| async move {
        let (matches, batches) = crate::run_blocking(move || {
            let batches = matches.next();
            (matches, batches)
        })
        .await
        .map_err(failed)?;
        let batches = batches?;
        Ok::<_, DataFusionError>(
            (!batches.is_empty())
                .then(|| (futures::stream::iter(batches.into_iter().map(Ok)), matches)),
        )
    })
    .try_flatten()
}

/// Numbers for some of a graph's nodes: a table over every node where many
/// have one, a hash map where few do.
#[derive(Debug)]
pub(super) enum NodeMap {
    Dense(Vec<u32>),
    Sparse(FxHashMap<u32, u32>),
}

const NONE: u32 = u32::MAX;

impl NodeMap {
    /// A map for about `expected` of `n_nodes` nodes.
    pub fn new(expected: usize, n_nodes: usize) -> Self {
        if expected.saturating_mul(16) >= n_nodes {
            NodeMap::Dense(vec![NONE; n_nodes])
        } else {
            NodeMap::Sparse(FxHashMap::default())
        }
    }

    #[inline]
    pub fn get(&self, node: u32) -> Option<u32> {
        match self {
            NodeMap::Dense(at) => Some(at[node as usize]).filter(|&i| i != NONE),
            NodeMap::Sparse(at) => at.get(&node).copied(),
        }
    }

    /// `node`'s number: the one it has, else `next`. Whether it was new.
    #[inline]
    pub fn insert(&mut self, node: u32, next: u32) -> (u32, bool) {
        match self {
            NodeMap::Dense(at) => {
                let slot = &mut at[node as usize];
                if *slot == NONE {
                    *slot = next;
                    return (next, true);
                }
                (*slot, false)
            }
            NodeMap::Sparse(at) => match at.entry(node) {
                std::collections::hash_map::Entry::Occupied(e) => (*e.get(), false),
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(next);
                    (next, true)
                }
            },
        }
    }
}

/// Some distinct nodes, in an order, each numbered by its place in it.
#[derive(Debug)]
pub(super) struct Nodes {
    pub list: Vec<u32>,
    pub at: NodeMap,
}

impl Nodes {
    fn new(expected: usize, n_nodes: usize) -> Self {
        Self {
            list: Vec::new(),
            at: NodeMap::new(expected, n_nodes),
        }
    }

    #[inline]
    fn insert(&mut self, node: u32) {
        if self.at.insert(node, self.list.len() as u32).1 {
            self.list.push(node);
        }
    }

    /// These nodes in ascending order of their ids, as a sort of the id
    /// column gives them.
    fn sort_by_id(&mut self, index: &GraphIndex) {
        let ids = index.ids.user_id_array();
        if let Some(ids) = ids.as_primitive_opt::<datafusion::arrow::datatypes::Int64Type>() {
            let ids = ids.values();
            self.list.sort_unstable_by_key(|&v| ids[v as usize]);
        } else {
            // Which offsets the ids are under is asked once, not a comparison.
            let list = &mut self.list;
            match IdColumn::of(ids.as_ref()).expect("ids are integers or strings") {
                IdColumn::Utf8(ids) => {
                    list.sort_unstable_by(|&a, &b| ids.value(a as usize).cmp(ids.value(b as usize)))
                }
                IdColumn::Large(ids) => {
                    list.sort_unstable_by(|&a, &b| ids.value(a as usize).cmp(ids.value(b as usize)))
                }
            }
        }
        for (i, &v) in self.list.iter().enumerate() {
            match &mut self.at {
                NodeMap::Dense(at) => at[v as usize] = i as u32,
                NodeMap::Sparse(at) => {
                    at.insert(v, i as u32);
                }
            }
        }
    }
}

/// One hop's steps from each of the nodes it can start at.
#[derive(Debug)]
struct Hop {
    direction: Direction,
    /// The steps, where the index has no slices of them: both ways of an
    /// undirected hop, or a compressed adjacency's.
    decoded: Option<Decoded>,
}

/// For each of some nodes, by its place among them, the nodes one step away.
#[derive(Debug)]
struct Decoded {
    offsets: Vec<usize>,
    to: Vec<u32>,
}

/// Nodes whose steps are decoded at a time, on every thread.
const DECODE_CHUNK: usize = 256;

impl Hop {
    fn new(topology: &Topology, direction: Direction, from: &[u32]) -> Self {
        let plain = match direction {
            Direction::Right => !topology.out().is_packed(),
            Direction::Left => from.is_empty() || !topology.incoming().is_packed(),
            Direction::Any => from.is_empty(),
        };
        let decoded = (!plain).then(|| Decoded::new(topology, direction, from));
        Self { direction, decoded }
    }

    /// The nodes one step from `u`, one per edge, in edge-row order: an
    /// undirected self-loop once, as [`path_search`] follows it. `u` is one
    /// of `from`, the nodes this hop was made for.
    #[inline]
    fn steps<'a>(&'a self, topology: &'a Topology, from: &Nodes, u: u32) -> &'a [u32] {
        match &self.decoded {
            Some(decoded) => decoded.of(from.at.get(u).expect("a node the hop starts at")),
            None => self.plain(topology, u),
        }
    }

    /// [`Self::steps`] from the `i`th of `from`.
    #[inline]
    fn steps_at<'a>(&'a self, topology: &'a Topology, from: &Nodes, i: usize) -> &'a [u32] {
        match &self.decoded {
            Some(decoded) => decoded.of(i as u32),
            None => self.plain(topology, from.list[i]),
        }
    }

    #[inline]
    fn plain<'a>(&self, topology: &'a Topology, u: u32) -> &'a [u32] {
        match self.direction {
            Direction::Left => topology.incoming().neighbors(u),
            _ => topology.out().neighbors(u),
        }
    }
}

impl Decoded {
    fn new(topology: &Topology, direction: Direction, from: &[u32]) -> Self {
        if direction != Direction::Right {
            topology.incoming();
        }
        let decode = |nodes: &[u32]| {
            let mut lengths = Vec::with_capacity(nodes.len());
            let mut to = Vec::new();
            let mut steps: Vec<(u32, u32)> = Vec::new();
            for &u in nodes {
                steps.clear();
                if direction != Direction::Left {
                    topology
                        .out()
                        .for_each_neighbor_row(u, |v, e| steps.push((e, v)));
                }
                if direction != Direction::Right {
                    let both = direction == Direction::Any;
                    topology.incoming().for_each_neighbor_row(u, |v, e| {
                        if !(both && v == u) {
                            steps.push((e, v));
                        }
                    });
                }
                // An edge is one step but for a self-loop, taken once above.
                // A plain adjacency's are in order, each way: a stable sort
                // merges the two.
                steps.sort();
                lengths.push(steps.len());
                to.extend(steps.iter().map(|&(_, v)| v));
            }
            (lengths, to)
        };
        #[cfg(not(target_arch = "wasm32"))]
        let parts: Vec<(Vec<usize>, Vec<u32>)> = {
            use rayon::prelude::*;
            from.par_chunks(DECODE_CHUNK).map(decode).collect()
        };
        #[cfg(target_arch = "wasm32")]
        let parts: Vec<(Vec<usize>, Vec<u32>)> = from.chunks(DECODE_CHUNK).map(decode).collect();
        let mut offsets = Vec::with_capacity(from.len() + 1);
        offsets.push(0);
        let mut to = Vec::with_capacity(parts.iter().map(|(_, to)| to.len()).sum());
        let mut total = 0;
        for (lengths, part) in parts {
            for n in lengths {
                total += n;
                offsets.push(total);
            }
            to.extend(part);
        }
        Self { offsets, to }
    }

    #[inline]
    fn of(&self, i: u32) -> &[u32] {
        let i = i as usize;
        &self.to[self.offsets[i]..self.offsets[i + 1]]
    }
}

/// What the hops reach from the starts (step 1 of the module docs).
struct Reached {
    /// Per node of the chain, the distinct nodes it can be, by the order a
    /// search from them takes; empty for the last where nothing needs it.
    nodes: Vec<Arc<Nodes>>,
    hops: Vec<Hop>,
    /// Per hop walked backward, its edges by their end.
    backward: Vec<Option<ByEnd>>,
    /// Per node of the chain, whether each of `nodes` meets the conditions on
    /// its id; `None` where all do.
    allowed: Vec<Option<Vec<bool>>>,
    /// How many nodes the hops were followed from: the searches' `expanded`.
    expanded: usize,
}

impl Reached {
    fn from(
        index: &GraphIndex,
        starts: &ArrayRef,
        chain: &Chain,
        vertices: &[usize],
        max_paths: Option<usize>,
    ) -> Result<Self> {
        let order = &chain.order;
        let topology = &index.topology;
        let n_nodes = topology.n_nodes();
        let dense = index
            .ids
            .dense_from_array(starts.as_ref())
            .map_err(|e| DataFusionError::Execution(format!("in GRAPH_TABLE: {e}")))?;
        let mut first = Nodes::new(dense.len(), n_nodes);
        dense.into_iter().flatten().for_each(|v| first.insert(v));
        let mut nodes = vec![Arc::new(first)];
        let mut hops = Vec::with_capacity(chain.hops.len());
        let mut backward = Vec::with_capacity(chain.hops.len());
        let mut expanded = 0;
        for (i, &direction) in chain.hops.iter().enumerate() {
            let from = Arc::clone(&nodes[i]);
            let hop = Hop::new(topology, direction, &from.list);
            let steps = |j: usize| hop.steps_at(topology, &from, j);
            let edges: usize = (0..from.list.len()).map(|j| steps(j).len()).sum();
            expanded += from.list.len();
            // As the hop's own search counts: the start it is at, the steps
            // from it, and every path before (`path_search`'s `extend_with`).
            if let Some(cap) = max_paths {
                if edges > 0 && edges + 1 > cap {
                    let search = Search::one_edge(direction);
                    return Err(path_search::too_many_paths(cap, &search, false));
                }
            }
            let last = i + 1 == chain.hops.len();
            let mut to = Nodes::new(edges.min(n_nodes), n_nodes);
            let filtered = chain.filters.iter().any(|f| f.node == i + 1);
            if !last || filtered || vertices.contains(&(i + 1)) {
                for j in 0..from.list.len() {
                    steps(j).iter().for_each(|&v| to.insert(v));
                }
            }
            // Only a hop that is not walked from its start has an order of
            // its starts (see [`Access`]).
            if !last && access(order, vertices, i + 1) != Access::Forward {
                to.sort_by_id(index);
            }
            backward.push(
                (access(order, vertices, i) == Access::Backward)
                    .then(|| ByEnd::new(&from, steps, edges, n_nodes)),
            );
            hops.push(hop);
            nodes.push(Arc::new(to));
        }
        let mut allowed = vec![None; nodes.len()];
        for filter in &chain.filters {
            let met = filter.met(&nodes[filter.node].list, index)?;
            if met.iter().all(|&m| m) {
                continue;
            }
            match &mut allowed[filter.node] {
                Some(before) => {
                    let before: &mut Vec<bool> = before;
                    before.iter_mut().zip(met).for_each(|(b, m)| *b &= m);
                }
                none => *none = Some(met),
            }
        }
        Ok(Self {
            nodes,
            hops,
            backward,
            allowed,
            expanded,
        })
    }

    /// The steps of hop `h` from `u`.
    #[inline]
    fn steps<'a>(&'a self, topology: &'a Topology, h: usize, u: u32) -> &'a [u32] {
        self.hops[h].steps(topology, &self.nodes[h], u)
    }
}

impl NodeFilter {
    /// Whether each of `nodes` meets the condition.
    fn met(&self, nodes: &[u32], index: &GraphIndex) -> Result<Vec<bool>> {
        let ids = Column::nodes(nodes.to_vec());
        let rows = GraphRows::new(Arc::clone(&self.id), nodes.len(), vec![ids]);
        let mut all = Vec::with_capacity(nodes.len());
        for batch in rows.batches(Ids::of(index))? {
            let met = self.predicate.evaluate(&batch)?;
            let met = met.into_array(batch.num_rows())?;
            all.extend(as_boolean_array(&met)?.iter().map(|m| m == Some(true)));
        }
        Ok(all)
    }
}

/// A hop's edges by the node they end at: for each, the nodes they start
/// from, in the order of the search's rows (its starts', then edge rows).
struct ByEnd {
    ends: NodeMap,
    offsets: Vec<usize>,
    starts: Vec<u32>,
}

impl ByEnd {
    fn new<'a>(
        from: &Nodes,
        steps: impl Fn(usize) -> &'a [u32],
        edges: usize,
        n_nodes: usize,
    ) -> Self {
        let mut ends = NodeMap::new(edges.min(n_nodes), n_nodes);
        let mut counts: Vec<usize> = Vec::new();
        for j in 0..from.list.len() {
            for &v in steps(j) {
                let (slot, new) = ends.insert(v, counts.len() as u32);
                if new {
                    counts.push(0);
                }
                counts[slot as usize] += 1;
            }
        }
        let mut offsets = Vec::with_capacity(counts.len() + 1);
        let mut total = 0;
        for n in counts {
            offsets.push(total);
            total += n;
        }
        offsets.push(total);
        let mut next = offsets.clone();
        let mut starts = vec![0; total];
        for (j, &u) in from.list.iter().enumerate() {
            for &v in steps(j) {
                let slot = ends.get(v).expect("numbered above") as usize;
                starts[next[slot]] = u;
                next[slot] += 1;
            }
        }
        Self {
            ends,
            offsets,
            starts,
        }
    }

    #[inline]
    fn starts_of(&self, end: u32) -> &[u32] {
        match self.ends.get(end) {
            Some(slot) => {
                let slot = slot as usize;
                &self.starts[self.offsets[slot]..self.offsets[slot + 1]]
            }
            None => &[],
        }
    }
}

/// How the loop over a leaf's rows finds them: what the loops outside it
/// have bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    /// Nothing: every row of the leaf, in its order. The outermost loop.
    All,
    /// A hop's start: the edges from it. A vertex table's node: its rows.
    Forward,
    /// A hop's end: the edges to it ([`ByEnd`]).
    Backward,
}

/// How hop `hop` is walked when the leaves are read in `order`, and vertex
/// table `v` is joined to node `joined[v]`: from the one of its two nodes that
/// a leaf before it binds.
fn access(order: &[Leaf], joined: &[usize], hop: usize) -> Access {
    let before = order.iter().take_while(|&&leaf| leaf != Leaf::Hop(hop));
    for leaf in before {
        let bound = match *leaf {
            Leaf::Hop(h) => [h, h + 1],
            Leaf::Vertex(v) => [joined[v]; 2],
        };
        if bound.contains(&hop) {
            return Access::Forward;
        }
        if bound.contains(&(hop + 1)) {
            return Access::Backward;
        }
    }
    Access::All
}

/// A vertex table's rows at the nodes a chain reaches.
#[derive(Debug)]
pub(super) struct VertexRows {
    /// The rows kept, in the table's order.
    pub batch: RecordBatch,
    /// Per row, its node.
    pub nodes: Vec<u32>,
    /// Per node with a row, its first.
    pub first: NodeMap,
    /// Per node with several rows, all of them. A vertex table's key
    /// identifies one row (#411), so none has; another relation's may not.
    pub several: FxHashMap<u32, Vec<u32>>,
}

impl VertexRows {
    #[inline]
    fn of(&self, node: u32) -> impl Iterator<Item = u32> + '_ {
        let several = match self.several.is_empty() {
            true => None,
            false => self.several.get(&node),
        };
        let one = match several {
            Some(_) => None,
            None => self.first.get(node),
        };
        several.into_iter().flatten().copied().chain(one)
    }
}

/// A chain ready to enumerate.
struct Prepared {
    index: Arc<GraphIndex>,
    reached: Reached,
    vertices: Vec<VertexRows>,
    /// Per vertex table, the node it is joined to.
    joined: Vec<usize>,
    /// The loops, outermost first.
    levels: Vec<(Leaf, Access)>,
    /// Per node of the chain, the vertex tables that must have a row for it.
    filters: Vec<Vec<usize>>,
    output: Vec<Output>,
    /// Per node and per vertex table, whether the output needs its binding.
    keep_node: Vec<bool>,
    keep_row: Vec<bool>,
    schema: SchemaRef,
    /// How many edges the outermost loop's starts before each have, when it
    /// is a hop.
    offsets: Vec<usize>,
    /// How many of the outermost loop's rows [`Share`]s have taken.
    taken: AtomicUsize,
}

impl Prepared {
    /// The steps of hop `h` from `u`.
    #[inline]
    fn steps(&self, h: usize, u: u32) -> &[u32] {
        self.reached.steps(&self.index.topology, h, u)
    }

    /// Whether `node` meets the conditions on node `i` of the chain, and
    /// every vertex table joined to it has a row for `node`.
    #[inline]
    fn passes(&self, i: usize, node: u32) -> bool {
        let met = match &self.reached.allowed[i] {
            Some(allowed) => self.reached.nodes[i]
                .at
                .get(node)
                .is_some_and(|at| allowed[at as usize]),
            None => true,
        };
        met && self.filters[i]
            .iter()
            .all(|&v| self.vertices[v].first.get(node).is_some())
    }

    /// The rows of the outermost loop.
    fn outer(&self) -> usize {
        match self.levels[0].0 {
            Leaf::Hop(_) => self.offsets.last().copied().unwrap_or(0),
            Leaf::Vertex(v) => self.vertices[v].nodes.len(),
        }
    }

    /// The batch of `rows`: several where their strings do not fit one
    /// (URSA-45).
    fn batches(&self, rows: Rows) -> Result<Vec<RecordBatch>> {
        let numbers = |of: Vec<Vec<u32>>| -> Vec<UInt32Array> {
            of.into_iter().map(UInt32Array::from).collect()
        };
        let (nodes, at) = (numbers(rows.nodes), numbers(rows.rows));
        let columns = self
            .output
            .iter()
            .map(|output| match *output {
                Output::Node(i) => Column::Nodes(nodes[i].clone()),
                Output::Vertex { leaf, column } => Column::Taken {
                    values: Arc::clone(self.vertices[leaf].batch.column(column)),
                    at: at[leaf].clone(),
                },
            })
            .collect();
        GraphRows::new(Arc::clone(&self.schema), rows.len, columns).batches(Ids::of(&self.index))
    }
}

/// The bindings of a batch's rows.
struct Rows {
    len: usize,
    /// Per node of the chain, if the output needs it, the node bound.
    nodes: Vec<Vec<u32>>,
    /// Per vertex table, if the output needs it, the row bound.
    rows: Vec<Vec<u32>>,
}

/// One loop of the enumeration: what is left of the list it walks.
#[derive(Default)]
struct Cursor {
    /// For a hop, the node whose steps it walks.
    of: u32,
    /// For a vertex table, the rows it walks.
    rows: Vec<u32>,
    next: usize,
    len: usize,
}

/// The enumeration of a range of the outermost loop's rows.
struct Walk {
    at: usize,
    end: usize,
    /// For an outermost hop: the start node `at` is an edge of.
    start: usize,
    cursors: Vec<Cursor>,
    /// The innermost loop open; 0 when the next outermost row is due.
    depth: usize,
    nodes: Vec<u32>,
    rows: Vec<u32>,
    ready: VecDeque<RecordBatch>,
    done: bool,
}

impl Walk {
    fn new(p: &Prepared, at: usize, end: usize) -> Self {
        let start = match p.levels[0].0 {
            Leaf::Hop(_) => p.offsets.partition_point(|&o| o <= at).max(1) - 1,
            Leaf::Vertex(_) => 0,
        };
        Self {
            at,
            end,
            start,
            cursors: p.levels.iter().map(|_| Cursor::default()).collect(),
            depth: 0,
            nodes: vec![0; p.reached.nodes.len()],
            rows: vec![0; p.vertices.len()],
            ready: VecDeque::new(),
            done: false,
        }
    }

    /// Bind the next outermost row that every vertex table has a row for;
    /// `false` when there is none.
    fn step_outer(&mut self, p: &Prepared) -> bool {
        while self.at < self.end {
            let at = self.at;
            self.at += 1;
            match p.levels[0].0 {
                Leaf::Vertex(v) => {
                    let node = p.vertices[v].nodes[at];
                    self.nodes[p.joined[v]] = node;
                    self.rows[v] = at as u32;
                    if p.passes(p.joined[v], node) {
                        return true;
                    }
                }
                Leaf::Hop(h) => {
                    while p.offsets[self.start + 1] <= at {
                        self.start += 1;
                    }
                    let from = &p.reached.nodes[h];
                    let u = from.list[self.start];
                    let steps = p.reached.hops[h].steps_at(&p.index.topology, from, self.start);
                    let v = steps[at - p.offsets[self.start]];
                    (self.nodes[h], self.nodes[h + 1]) = (u, v);
                    if p.passes(h, u) && p.passes(h + 1, v) {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Open loop `level` on what the loops outside it have bound.
    fn open(&mut self, p: &Prepared, level: usize) {
        let cursor = &mut self.cursors[level];
        cursor.next = 0;
        match p.levels[level] {
            (Leaf::Hop(h), Access::Forward) => {
                cursor.of = self.nodes[h];
                cursor.len = p.steps(h, cursor.of).len();
            }
            (Leaf::Hop(h), _) => {
                cursor.of = self.nodes[h + 1];
                cursor.len = p.by_end(h).starts_of(cursor.of).len();
            }
            (Leaf::Vertex(v), _) => {
                cursor.rows.clear();
                cursor
                    .rows
                    .extend(p.vertices[v].of(self.nodes[p.joined[v]]));
                cursor.len = cursor.rows.len();
            }
        }
    }

    /// Fill up to `batches` more batches.
    fn fill(&mut self, p: &Prepared, batches: usize) -> Result<()> {
        let innermost = p.levels.len() - 1;
        for _ in 0..batches {
            let mut out = Rows {
                len: 0,
                nodes: vec![Vec::new(); p.reached.nodes.len()],
                rows: vec![Vec::new(); p.vertices.len()],
            };
            while out.len < BATCH_ROWS {
                if self.depth == 0 {
                    if !self.step_outer(p) {
                        self.done = true;
                        break;
                    }
                    if innermost == 0 {
                        self.push(p, &mut out);
                    } else {
                        self.depth = 1;
                        self.open(p, 1);
                    }
                    continue;
                }
                let level = self.depth;
                if self.cursors[level].next >= self.cursors[level].len {
                    self.depth -= 1;
                    // A loop that is done goes on with the one outside it.
                    continue;
                }
                if level == innermost {
                    self.drain(p, level, &mut out);
                } else if self.step(p, level) {
                    self.depth += 1;
                    self.open(p, level + 1);
                }
            }
            if out.len > 0 {
                self.ready.extend(p.batches(out)?);
            }
            if self.done {
                break;
            }
        }
        Ok(())
    }

    /// Bind loop `level`'s next row; whether every vertex table has a row
    /// for its node.
    #[inline]
    fn step(&mut self, p: &Prepared, level: usize) -> bool {
        let cursor = &mut self.cursors[level];
        let i = cursor.next;
        cursor.next += 1;
        match p.levels[level] {
            (Leaf::Vertex(v), _) => {
                self.rows[v] = cursor.rows[i];
                true
            }
            (Leaf::Hop(h), access) => {
                let (node, v) = match access {
                    Access::Backward => (h, p.by_end(h).starts_of(cursor.of)[i]),
                    _ => (h + 1, p.steps(h, cursor.of)[i]),
                };
                self.nodes[node] = v;
                p.passes(node, v)
            }
        }
    }

    /// Append the innermost loop's rows to `out`, as many as it has room for.
    fn drain(&mut self, p: &Prepared, level: usize, out: &mut Rows) {
        let (Leaf::Hop(h), access) = p.levels[level] else {
            while out.len < BATCH_ROWS && self.cursors[level].next < self.cursors[level].len {
                if self.step(p, level) {
                    self.push(p, out);
                }
            }
            return;
        };
        let cursor = &mut self.cursors[level];
        let take = (cursor.len - cursor.next).min(BATCH_ROWS - out.len);
        let range = cursor.next..cursor.next + take;
        cursor.next += take;
        let (node, list) = match access {
            Access::Backward => (h, &p.by_end(h).starts_of(cursor.of)[range]),
            _ => (h + 1, &p.steps(h, cursor.of)[range]),
        };
        let rows = if p.filters[node].is_empty() && p.reached.allowed[node].is_none() {
            if p.keep_node[node] {
                out.nodes[node].extend_from_slice(list);
            }
            list.len()
        } else {
            let mut rows = 0;
            for &v in list {
                if !p.passes(node, v) {
                    continue;
                }
                rows += 1;
                if p.keep_node[node] {
                    out.nodes[node].push(v);
                }
                for &f in &p.filters[node] {
                    if p.keep_row[f] {
                        let row = p.vertices[f].first.get(v).expect("it passes");
                        out.rows[f].push(row);
                    }
                }
            }
            rows
        };
        out.len += rows;
        for (i, kept) in p.keep_node.iter().enumerate() {
            if *kept && i != node {
                out.nodes[i].resize(out.len, self.nodes[i]);
            }
        }
        for (v, kept) in p.keep_row.iter().enumerate() {
            if *kept && p.joined[v] != node {
                let row = self.row(p, v);
                out.rows[v].resize(out.len, row);
            }
        }
    }

    /// The row of vertex table `v` bound: its loop's, or its node's only one.
    fn row(&self, p: &Prepared, v: usize) -> u32 {
        if p.levels.iter().any(|&(leaf, _)| leaf == Leaf::Vertex(v)) {
            return self.rows[v];
        }
        let node = self.nodes[p.joined[v]];
        p.vertices[v].first.get(node).expect("it passed")
    }

    /// Append the row bound.
    fn push(&self, p: &Prepared, out: &mut Rows) {
        out.len += 1;
        for (i, kept) in p.keep_node.iter().enumerate() {
            if *kept {
                out.nodes[i].push(self.nodes[i]);
            }
        }
        for (v, kept) in p.keep_row.iter().enumerate() {
            if *kept {
                out.rows[v].push(self.row(p, v));
            }
        }
    }
}

impl Prepared {
    #[inline]
    fn by_end(&self, hop: usize) -> &ByEnd {
        self.reached.backward[hop]
            .as_ref()
            .expect("a hop walked backward")
    }
}

/// The matches of a chain, in order, a few batches at a time (step 3 of the
/// module docs): what the operator's one partition gives.
struct Matches {
    p: Arc<Prepared>,
    /// The ranges being enumerated, in order.
    walks: VecDeque<Walk>,
    next: usize,
    chunk: usize,
    window: usize,
    /// Batches each range may fill in a round: one at first, for a `LIMIT`.
    round: usize,
    /// Rows still to give, under a `fetch`.
    left: usize,
}

impl Prepared {
    fn new(
        index: Arc<GraphIndex>,
        chain: Chain,
        reached: Reached,
        vertices: Vec<(usize, VertexRows)>,
        schema: SchemaRef,
    ) -> Self {
        let (joined, vertices): (Vec<usize>, Vec<VertexRows>) = vertices.into_iter().unzip();
        let n = chain.hops.len() + 1;
        // A table with one row a node, at most, is no loop of its own: its
        // row is looked up where a node is bound, wherever that is.
        let mut levels: Vec<(Leaf, Access)> = Vec::new();
        for (i, &leaf) in chain.order.iter().enumerate() {
            match leaf {
                Leaf::Hop(h) => levels.push((leaf, access(&chain.order, &joined, h))),
                Leaf::Vertex(_) if i == 0 => levels.push((leaf, Access::All)),
                Leaf::Vertex(v) if !vertices[v].several.is_empty() => {
                    levels.push((leaf, Access::Forward))
                }
                Leaf::Vertex(_) => {}
            }
        }
        let mut filters = vec![Vec::new(); n];
        for (v, &node) in joined.iter().enumerate() {
            filters[node].push(v);
        }
        let mut keep_node = vec![false; n];
        let mut keep_row = vec![false; vertices.len()];
        for output in &chain.output {
            match *output {
                Output::Node(i) => keep_node[i] = true,
                Output::Vertex { leaf, .. } => keep_row[leaf] = true,
            }
        }
        let mut p = Prepared {
            index,
            reached,
            vertices,
            joined,
            levels,
            filters,
            output: chain.output,
            keep_node,
            keep_row,
            schema,
            offsets: Vec::new(),
            taken: AtomicUsize::new(0),
        };
        if let Leaf::Hop(h) = p.levels[0].0 {
            let (hop, from) = (&p.reached.hops[h], &p.reached.nodes[h]);
            let mut total = 0;
            p.offsets.push(0);
            for i in 0..from.list.len() {
                total += hop.steps_at(&p.index.topology, from, i).len();
                p.offsets.push(total);
            }
        }
        p
    }
}

impl Matches {
    fn new(p: Arc<Prepared>, fetch: Option<usize>) -> Self {
        let threads = threads();
        let chunk = (p.outer() / (threads * 16)).clamp(1, 4096);
        Self {
            p,
            walks: VecDeque::new(),
            next: 0,
            chunk,
            window: threads * 2,
            round: 1,
            left: fetch.unwrap_or(usize::MAX),
        }
    }

    /// The next batches; none when there are no more.
    fn next(&mut self) -> Result<Vec<RecordBatch>> {
        let mut out = Vec::new();
        let outer = self.p.outer();
        while out.is_empty() && self.left > 0 {
            while self.walks.len() < self.window && self.next < outer {
                let end = (self.next + self.chunk).min(outer);
                self.walks.push_back(Walk::new(&self.p, self.next, end));
                self.next = end;
            }
            if self.walks.is_empty() {
                break;
            }
            let (p, round) = (&*self.p, self.round);
            let fill = |walk: &mut Walk| match walk.done || walk.ready.len() >= round {
                true => Ok(()),
                false => walk.fill(p, round - walk.ready.len()),
            };
            #[cfg(not(target_arch = "wasm32"))]
            {
                use rayon::prelude::*;
                self.walks.par_iter_mut().try_for_each(fill)?;
            }
            #[cfg(target_arch = "wasm32")]
            self.walks.iter_mut().try_for_each(fill)?;
            self.round = (self.round * 2).min(8);
            while let Some(first) = self.walks.front_mut() {
                out.extend(first.ready.drain(..));
                if !first.done {
                    break;
                }
                self.walks.pop_front();
            }
        }
        if self.left != usize::MAX {
            let mut kept = Vec::new();
            for batch in out {
                if self.left == 0 {
                    break;
                }
                let rows = batch.num_rows().min(self.left);
                self.left -= rows;
                kept.push(batch.slice(0, rows));
            }
            out = kept;
        }
        merged(out, &self.p.schema)
    }
}

/// The outermost loop's rows a [`Share`] takes at a time, at most.
const SHARE_ROWS: usize = 256;

/// The ranges it looks through before it lets the thread do other work.
const SHARE_RANGES: usize = 16;

/// The matches of the ranges that one of several partitions takes, each the
/// next that none has: for an operator above that works on every partition at
/// once, and in no order.
struct Share {
    p: Arc<Prepared>,
    walk: Option<Walk>,
    chunk: usize,
    left: usize,
    /// Batches found with the last one given, which did not fit it
    /// (URSA-45).
    more: VecDeque<RecordBatch>,
}

impl Share {
    fn new(p: Arc<Prepared>, partitions: usize, fetch: Option<usize>) -> Self {
        let chunk = (p.outer() / (partitions * 16)).clamp(1, SHARE_ROWS);
        Self {
            p,
            walk: None,
            chunk,
            left: fetch.unwrap_or(usize::MAX),
            more: VecDeque::new(),
        }
    }

    /// The next rows, about a batch of them; `Pending`, having asked to be
    /// polled again, when it has looked for some time and found none.
    fn poll(&mut self, cx: &mut Context<'_>) -> Poll<Option<Result<RecordBatch>>> {
        if let Some(batch) = self.more.pop_front() {
            return Poll::Ready(Some(Ok(batch)));
        }
        let (mut some, mut rows) = (Vec::new(), 0);
        for _ in 0..SHARE_RANGES {
            if rows >= BATCH_ROWS / 2 || self.left == 0 {
                break;
            }
            let walk = match &mut self.walk {
                Some(walk) => walk,
                None => {
                    let at = self.p.taken.fetch_add(self.chunk, Ordering::Relaxed);
                    if at >= self.p.outer() {
                        self.left = 0;
                        break;
                    }
                    let end = (at + self.chunk).min(self.p.outer());
                    self.walk.insert(Walk::new(&self.p, at, end))
                }
            };
            if let Err(e) = walk.fill(&self.p, 1) {
                self.left = 0;
                return Poll::Ready(Some(Err(e)));
            }
            for batch in walk.ready.drain(..) {
                let batch = batch.slice(0, batch.num_rows().min(self.left));
                self.left -= batch.num_rows();
                rows += batch.num_rows();
                some.push(batch);
            }
            if walk.done {
                self.walk = None;
            }
        }
        match some.len() {
            0 if self.left == 0 => Poll::Ready(None),
            0 => {
                cx.waker().wake_by_ref();
                Poll::Pending
            }
            1 => Poll::Ready(some.pop().map(Ok)),
            _ => match concat_fitting(&self.p.schema, some) {
                Ok(batches) => {
                    self.more = batches.into();
                    Poll::Ready(self.more.pop_front().map(Ok))
                }
                Err(e) => Poll::Ready(Some(Err(e))),
            },
        }
    }
}

/// `batches` with small neighbours made one: a range may have few rows.
fn merged(batches: Vec<RecordBatch>, schema: &SchemaRef) -> Result<Vec<RecordBatch>> {
    let mut out = Vec::new();
    let mut small: Vec<RecordBatch> = Vec::new();
    let mut close = |small: &mut Vec<RecordBatch>| -> Result<()> {
        out.extend(concat_fitting(schema, std::mem::take(small))?);
        Ok(())
    };
    let mut rows = 0;
    for batch in batches {
        if rows + batch.num_rows() > BATCH_ROWS {
            close(&mut small)?;
            rows = 0;
        }
        rows += batch.num_rows();
        small.push(batch);
    }
    close(&mut small)?;
    Ok(out)
}

fn threads() -> usize {
    #[cfg(target_arch = "wasm32")]
    {
        1
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        rayon::current_num_threads().max(1)
    }
}
