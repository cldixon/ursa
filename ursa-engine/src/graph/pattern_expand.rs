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
//! order; the operator gives them in this one, whatever the thread count.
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
//!    ones, so a `LIMIT` stops the rest from being found.

use std::collections::VecDeque;
use std::fmt;
use std::sync::Arc;

use datafusion::arrow::array::{Array, ArrayRef, AsArray};
use datafusion::arrow::compute::{cast, concat_batches, interleave};
use datafusion::arrow::datatypes::{DataType, SchemaRef};
use datafusion::arrow::record_batch::{RecordBatch, RecordBatchOptions};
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
use futures::TryStreamExt;
use rustc_hash::FxHashMap;
use ursa_core::{Adjacency, Topology};

use super::exec::{search_keys, unweighted_index, Edges, PathSearchExec};
use super::index::GraphIndex;
use super::path_search::{self, Search};
use super::pattern::Direction;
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
    ) -> Self {
        let properties = Arc::new(PlanProperties::new(
            EquivalenceProperties::new(Arc::clone(&schema)),
            Partitioning::UnknownPartitioning(1),
            EmissionType::Incremental,
            Boundedness::Bounded,
        ));
        Self {
            root,
            vertices,
            chain,
            fetch,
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
        )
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
        )))
    }

    fn execute(
        &self,
        partition: usize,
        context: Arc<TaskContext>,
    ) -> Result<SendableRecordBatchStream> {
        if partition != 0 {
            return Err(DataFusionError::Internal(format!(
                "PatternExpandExec has one partition; asked for {partition}"
            )));
        }
        let run = Run {
            edges: self.root.edges().clone(),
            input: Arc::clone(self.root.input()),
            starts: Arc::clone(self.root.starts()),
            vertices: self.vertices.clone(),
            chain: self.chain.clone(),
            schema: Arc::clone(&self.schema),
            fetch: self.fetch,
            expanded: MetricBuilder::new(&self.metrics).counter("expanded", partition),
            vertex_rows: MetricBuilder::new(&self.metrics).counter("vertex_rows", partition),
            context,
        };
        let baseline = BaselineMetrics::new(&self.metrics, partition);
        let stream = futures::stream::once(run.start())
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
    fetch: Option<usize>,
    expanded: Count,
    /// The rows read of the vertex tables: those needed, or the whole tables.
    vertex_rows: Count,
    context: Arc<TaskContext>,
}

fn failed(e: crate::blocking::BlockingError) -> DataFusionError {
    DataFusionError::Execution(format!("a pattern's expansion failed: {e}"))
}

impl Run {
    async fn start(self) -> Result<impl futures::Stream<Item = Result<RecordBatch>>> {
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
        // 3. The rows.
        let (chain, schema, fetch) = (self.chain, self.schema, self.fetch);
        let matches =
            crate::run_blocking(move || Matches::new(index, chain, reached, rows, schema, fetch))
                .await
                .map_err(failed)?;
        Ok(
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
            .try_flatten(),
        )
    }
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
            let ids = ids.as_string::<i32>();
            self.list
                .sort_unstable_by(|&a, &b| ids.value(a as usize).cmp(ids.value(b as usize)));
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

/// One hop's edges out of a node, in edge-row order.
#[derive(Clone, Copy)]
struct Hop<'a> {
    topology: &'a Topology,
    direction: Direction,
}

impl<'a> Hop<'a> {
    /// The adjacency whose slices are this hop's steps as they lie, if one
    /// is.
    fn plain(&self) -> Option<&'a Adjacency> {
        let adjacency = match self.direction {
            Direction::Right => self.topology.out(),
            Direction::Left => self.topology.incoming(),
            Direction::Any => return None,
        };
        (!adjacency.is_packed()).then_some(adjacency)
    }

    /// The nodes one step from `u`, one per edge, in edge-row order: an
    /// undirected self-loop once, as [`path_search`] follows it.
    #[inline]
    fn steps<'b>(&self, u: u32, buffer: &'b mut Vec<u32>) -> &'b [u32]
    where
        'a: 'b,
    {
        if let Some(adjacency) = self.plain() {
            return adjacency.neighbors(u);
        }
        self.decode(u, buffer);
        buffer
    }

    fn decode(&self, u: u32, buffer: &mut Vec<u32>) {
        let mut steps: Vec<(u32, u32)> = Vec::new();
        if self.direction != Direction::Left {
            self.topology
                .out()
                .for_each_neighbor_row(u, |v, e| steps.push((e, v)));
        }
        if self.direction != Direction::Right {
            let both = self.direction == Direction::Any;
            self.topology.incoming().for_each_neighbor_row(u, |v, e| {
                if !(both && v == u) {
                    steps.push((e, v));
                }
            });
        }
        // An edge is one step but for a self-loop, taken once above.
        steps.sort_unstable();
        buffer.clear();
        buffer.extend(steps.into_iter().map(|(_, v)| v));
    }

    fn degree(&self, u: u32, buffer: &mut Vec<u32>) -> usize {
        match self.plain() {
            Some(adjacency) => adjacency.degree(u) as usize,
            None => self.steps(u, buffer).len(),
        }
    }
}

/// What the hops reach from the starts (step 1 of the module docs).
struct Reached {
    /// Per node of the chain, the distinct nodes it can be, by the order a
    /// search from them takes; empty for the last where nothing needs it.
    nodes: Vec<Arc<Nodes>>,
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
        let (hops, order) = (&chain.hops, &chain.order);
        let topology = &index.topology;
        let n_nodes = topology.n_nodes();
        let dense = index
            .ids
            .dense_from_array(starts.as_ref())
            .map_err(|e| DataFusionError::Execution(format!("in GRAPH_TABLE: {e}")))?;
        let mut first = Nodes::new(dense.len(), n_nodes);
        dense.into_iter().flatten().for_each(|v| first.insert(v));
        let mut nodes = vec![Arc::new(first)];
        let mut backward = Vec::with_capacity(hops.len());
        let mut expanded = 0;
        let mut buffer = Vec::new();
        for (i, &direction) in hops.iter().enumerate() {
            let from = Arc::clone(&nodes[i]);
            if direction != Direction::Right && !from.list.is_empty() {
                topology.incoming();
            }
            let hop = Hop {
                topology,
                direction,
            };
            let edges: usize = from.list.iter().map(|&u| hop.degree(u, &mut buffer)).sum();
            expanded += from.list.len();
            // As the hop's own search counts: the start it is at, the steps
            // from it, and every path before (`path_search`'s `extend_with`).
            if let Some(cap) = max_paths {
                if edges > 0 && edges + 1 > cap {
                    let search = Search::one_edge(direction);
                    return Err(path_search::too_many_paths(cap, &search, false));
                }
            }
            let last = i + 1 == hops.len();
            let mut to = Nodes::new(edges.min(n_nodes), n_nodes);
            let filtered = chain.filters.iter().any(|f| f.node == i + 1);
            if !last || filtered || vertices.contains(&(i + 1)) {
                for &u in &from.list {
                    for &v in hop.steps(u, &mut buffer) {
                        to.insert(v);
                    }
                }
            }
            // Only a hop that is not walked from its start has an order of
            // its starts (see [`Access`]).
            if !last && access(order, vertices, i + 1) != Access::Forward {
                to.sort_by_id(index);
            }
            backward.push(
                (access(order, vertices, i) == Access::Backward)
                    .then(|| ByEnd::new(&from, hop, edges, n_nodes)),
            );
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
            backward,
            allowed,
            expanded,
        })
    }
}

impl NodeFilter {
    /// Whether each of `nodes` meets the condition.
    fn met(&self, nodes: &[u32], index: &GraphIndex) -> Result<Vec<bool>> {
        let ids = ids(nodes, self.id.field(0).data_type(), index)?;
        let batch = RecordBatch::try_new(Arc::clone(&self.id), vec![ids])?;
        let met = self.predicate.evaluate(&batch)?.into_array(nodes.len())?;
        Ok(as_boolean_array(&met)?
            .iter()
            .map(|m| m == Some(true))
            .collect())
    }
}

/// The ids of `nodes`, as a search gives them.
fn ids(nodes: &[u32], data_type: &DataType, index: &GraphIndex) -> Result<ArrayRef> {
    if data_type == &DataType::Utf8View {
        if let Some(ids) = index.ids.gather_view(nodes) {
            return Ok(Arc::new(ids));
        }
    }
    as_type(index.ids.gather_user(nodes), data_type)
}

/// `array` as `data_type`: a string column may be given as another type of
/// string.
fn as_type(array: ArrayRef, data_type: &DataType) -> Result<ArrayRef> {
    match array.data_type() == data_type {
        true => Ok(array),
        false => Ok(cast(&array, data_type)?),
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
    fn new(from: &Nodes, hop: Hop, edges: usize, n_nodes: usize) -> Self {
        let mut ends = NodeMap::new(edges.min(n_nodes), n_nodes);
        let mut counts: Vec<usize> = Vec::new();
        let mut buffer = Vec::new();
        for &u in &from.list {
            for &v in hop.steps(u, &mut buffer) {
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
        for &u in &from.list {
            for &v in hop.steps(u, &mut buffer) {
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
    pub batches: Vec<RecordBatch>,
    /// Per row kept, in the table's order: its node, and where it is.
    pub nodes: Vec<u32>,
    pub at: Vec<(u32, u32)>,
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
    hops: Vec<Direction>,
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
}

impl Prepared {
    fn hop(&self, hop: usize) -> Hop<'_> {
        Hop {
            topology: &self.index.topology,
            direction: self.hops[hop],
        }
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

    /// The batch of `rows`.
    fn batch(&self, rows: Rows) -> Result<RecordBatch> {
        let columns = self
            .output
            .iter()
            .zip(self.schema.fields())
            .map(|(output, field)| -> Result<ArrayRef> {
                match *output {
                    Output::Node(i) => ids(&rows.nodes[i], field.data_type(), &self.index),
                    Output::Vertex { leaf, column } => {
                        let vertex = &self.vertices[leaf];
                        let arrays: Vec<&dyn Array> = vertex
                            .batches
                            .iter()
                            .map(|b| b.column(column).as_ref())
                            .collect();
                        let at: Vec<(usize, usize)> = rows.rows[leaf]
                            .iter()
                            .map(|&r| {
                                let (batch, row) = vertex.at[r as usize];
                                (batch as usize, row as usize)
                            })
                            .collect();
                        as_type(interleave(&arrays, &at)?, field.data_type())
                    }
                }
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(RecordBatch::try_new_with_options(
            Arc::clone(&self.schema),
            columns,
            &RecordBatchOptions::new().with_row_count(Some(rows.len)),
        )?)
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
    /// The node whose list it walks, for a list that is not in `buffer`.
    of: u32,
    buffered: bool,
    buffer: Vec<u32>,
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
            nodes: vec![0; p.hops.len() + 1],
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
                    let mut moved = !self.cursors[0].buffered && self.cursors[0].len == 0;
                    while p.offsets[self.start + 1] <= at {
                        self.start += 1;
                        moved = true;
                    }
                    let u = p.reached.nodes[h].list[self.start];
                    let hop = p.hop(h);
                    let cursor = &mut self.cursors[0];
                    if moved {
                        cursor.len = 1;
                        cursor.buffered = hop.plain().is_none();
                        if cursor.buffered {
                            hop.decode(u, &mut cursor.buffer);
                        }
                    }
                    let i = at - p.offsets[self.start];
                    let v = match hop.plain() {
                        Some(adjacency) => adjacency.neighbors(u)[i],
                        None => cursor.buffer[i],
                    };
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
        cursor.buffered = false;
        match p.levels[level] {
            (Leaf::Hop(h), Access::Forward) => {
                let u = self.nodes[h];
                cursor.of = u;
                let hop = p.hop(h);
                cursor.len = match hop.plain() {
                    Some(adjacency) => adjacency.degree(u) as usize,
                    None => {
                        cursor.buffered = true;
                        hop.decode(u, &mut cursor.buffer);
                        cursor.buffer.len()
                    }
                };
            }
            (Leaf::Hop(h), _) => {
                cursor.of = self.nodes[h + 1];
                cursor.len = p.by_end(h).starts_of(cursor.of).len();
            }
            (Leaf::Vertex(v), _) => {
                cursor.buffered = true;
                cursor.buffer.clear();
                cursor
                    .buffer
                    .extend(p.vertices[v].of(self.nodes[p.joined[v]]));
                cursor.len = cursor.buffer.len();
            }
        }
    }

    /// Fill up to `batches` more batches.
    fn fill(&mut self, p: &Prepared, batches: usize) -> Result<()> {
        let innermost = p.levels.len() - 1;
        for _ in 0..batches {
            let mut out = Rows {
                len: 0,
                nodes: vec![Vec::new(); p.hops.len() + 1],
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
                self.ready.push_back(p.batch(out)?);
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
                self.rows[v] = cursor.buffer[i];
                true
            }
            (Leaf::Hop(h), access) => {
                let (node, v) = match access {
                    Access::Backward => (h, p.by_end(h).starts_of(cursor.of)[i]),
                    _ if cursor.buffered => (h + 1, cursor.buffer[i]),
                    _ => (
                        h + 1,
                        p.hop(h).plain().expect("not buffered").neighbors(cursor.of)[i],
                    ),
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
            _ if cursor.buffered => (h + 1, &cursor.buffer[range]),
            _ => (
                h + 1,
                &p.hop(h).plain().expect("not buffered").neighbors(cursor.of)[range],
            ),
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
/// module docs).
struct Matches {
    p: Prepared,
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

impl Matches {
    fn new(
        index: Arc<GraphIndex>,
        chain: Chain,
        reached: Reached,
        vertices: Vec<(usize, VertexRows)>,
        schema: SchemaRef,
        fetch: Option<usize>,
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
            hops: chain.hops,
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
        };
        if let Leaf::Hop(h) = p.levels[0].0 {
            let hop = p.hop(h);
            let mut buffer = Vec::new();
            let mut offsets = vec![0];
            let mut total = 0;
            for &u in &p.reached.nodes[h].list {
                total += hop.degree(u, &mut buffer);
                offsets.push(total);
            }
            p.offsets = offsets;
        }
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
            let (p, round) = (&self.p, self.round);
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

/// `batches` with small neighbours made one: a range may have few rows.
fn merged(batches: Vec<RecordBatch>, schema: &SchemaRef) -> Result<Vec<RecordBatch>> {
    let mut out = Vec::new();
    let mut small: Vec<RecordBatch> = Vec::new();
    let mut close = |small: &mut Vec<RecordBatch>| -> Result<()> {
        match small.len() {
            0 | 1 => out.append(small),
            _ => out.push(concat_batches(schema, small.iter())?),
        }
        small.clear();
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
