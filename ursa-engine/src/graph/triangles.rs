//! A pattern that is a triangle, matched on the graph index (URSA-80).
//!
//! Joins match `(a)-[]->(b)-[]->(c)-[]->(a)` by listing every path of two
//! edges and looking up the third: through a hub, that is the square of its
//! degree. When a pattern is three edges of one edge table, one between each
//! two of three nodes, whichever way each points, [`super::pattern`] lowers
//! it to one relation instead, a [`TriangleNode`]: a row per match, its
//! columns the three nodes' keys. It intersects the nodes' adjacency lists
//! ([`ursa_core::algo::triangle_match`]), so its work is bounded by the
//! edges to the power 1.5.
//!
//! The rows are the joins': one per choice of three edge rows, whatever
//! nodes repeat, so a directed cycle is matched from each of its nodes,
//! parallel edges multiply, and a self-loop takes part. An undirected edge
//! matches either way, a self-loop once. The rows come in no particular
//! order, as the joins' do.
//!
//! Joins are kept when the query reads an edge's columns, when a node is
//! bound or a condition reads one node alone (they start from the few rows it
//! keeps), when the edges are of several tables, and for any pattern with
//! more to it than the triangle. Conditions on several nodes
//! (`a.id < b.id AND b.id < c.id`) filter the relation's rows, and a node
//! whose other properties are read is joined to it by its key.
//!
//! A count of the matches ([`super::match_count`]) lists none.

use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use datafusion::arrow::array::Int64Array;
use datafusion::arrow::datatypes::{DataType, Field, Schema};
use datafusion::arrow::record_batch::RecordBatch;
use datafusion::common::tree_node::TreeNodeRecursion;
use datafusion::common::{DFSchema, DFSchemaRef, TableReference};
use datafusion::error::{DataFusionError, Result};
use datafusion::execution::{SendableRecordBatchStream, TaskContext};
use datafusion::logical_expr::{
    Expr, Extension, LogicalPlan, LogicalPlanBuilder, TableSource, UserDefinedLogicalNodeCore,
};
use datafusion::physical_expr::{EquivalenceProperties, Partitioning, PhysicalExpr};
use datafusion::physical_plan::execution_plan::{Boundedness, EmissionType};
use datafusion::physical_plan::projection::ProjectionExec;
use datafusion::physical_plan::stream::RecordBatchStreamAdapter;
use datafusion::physical_plan::{DisplayAs, DisplayFormatType, ExecutionPlan, PlanProperties};
use futures::TryStreamExt;
use tokio::sync::OnceCell;
pub use ursa_core::algo::triangle_match::Step;
use ursa_core::algo::triangle_match::{Cursor, Match, TriangleMatches};

use super::exec::{unweighted_index, Edges};
use super::id_batches::{Column, Ids};
use super::node::endpoint_id_type;
use super::pattern::Triangle;
use super::projection::{self, Columns};
use super::{GraphIndex, PropertyGraph};

/// The keys of the pattern's three nodes, in its order.
pub const NODES: [&str; 3] = ["__node0", "__node1", "__node2"];

/// The number of matches, the one column of a counted [`TriangleNode`].
pub const MATCHES: &str = "__matches";

/// Rows per output batch.
const BATCH_ROWS: usize = 8192;

/// Adjacency entries a partition reads before it lets other tasks run.
const ENTRIES_PER_POLL: usize = 1 << 18;

/// The relation of `triangle`'s matches on `graph`, named `triangle.var`.
/// An error when the index cannot stand for the joins (the caller then plans
/// joins): endpoints of different types, or vertex keys of another type,
/// which a join would compare by its own rules.
pub(super) fn relation(
    graph: &PropertyGraph,
    triangle: &Triangle,
    source_of: &dyn Fn(&TableReference) -> Result<Arc<dyn TableSource>>,
) -> Result<LogicalPlan> {
    let table = &triangle.edges;
    let column =
        |name: &str| Expr::Column(datafusion::common::Column::new(Some(table.clone()), name));
    let (source, destination) = (column(&triangle.source), column(&triangle.destination));
    let input = LogicalPlanBuilder::scan(table.clone(), source_of(table)?, None)?
        .project(vec![source.clone(), destination.clone()])?
        .build()?;
    let id_type = endpoint_id_type(&graph.name, &input, &source, &destination)?;
    let edges = graph.edge_tables.iter().find(|e| {
        &e.table == table && e.source == triangle.source && e.destination == triangle.destination
    });
    // The three nodes are of one table (see `pattern::lower`), both ends'.
    let vertices = match edges.and_then(|e| graph.endpoint_vertex(e, true)) {
        None => None,
        Some(v) => {
            let key = source_of(&v.table)?;
            let key_type = key.schema().field_with_name(&v.key)?.data_type().clone();
            if super::node::id_type(&key_type).as_ref() != Some(&id_type) {
                return Err(DataFusionError::Plan(format!(
                    "graph '{}': keys of {key_type}, but endpoints of {id_type}",
                    graph.name
                )));
            }
            super::relation::keys_plan(&[v], &id_type, source_of)?.map(Arc::new)
        }
    };
    let fields = NODES.map(|name| Field::new(name, id_type.clone(), false));
    let node = TriangleNode {
        graph: graph.name.clone(),
        steps: triangle.steps,
        input: Arc::new(input),
        vertices,
        source,
        destination,
        id_type,
        counted: false,
        schema: Arc::new(DFSchema::try_from(Schema::new(fields.to_vec()))?),
    };
    LogicalPlanBuilder::from(LogicalPlan::Extension(Extension {
        node: Arc::new(node),
    }))
    .alias(triangle.var.as_str())?
    .build()
}

/// The matches of a triangle pattern, as a logical plan node. Its inputs are
/// the edge table's endpoints and, if the graph has them, the vertex keys, as
/// a path search's.
#[derive(Debug, Clone)]
pub struct TriangleNode {
    pub graph: String,
    /// The edges from each node to the next, the last back to the first.
    pub steps: [Step; 3],
    pub input: Arc<LogicalPlan>,
    pub vertices: Option<Arc<LogicalPlan>>,
    pub source: Expr,
    pub destination: Expr,
    pub id_type: DataType,
    /// Whether it gives the number of matches ([`MATCHES`], in one row, or
    /// none if there are none) instead of a row each.
    pub counted: bool,
    schema: DFSchemaRef,
}

impl TriangleNode {
    /// This node giving the number of its matches.
    pub(super) fn count(&self) -> Result<Self> {
        let field = Field::new(MATCHES, DataType::Int64, false);
        Ok(Self {
            counted: true,
            schema: Arc::new(DFSchema::try_from(Schema::new(vec![field]))?),
            ..self.clone()
        })
    }

    pub(super) fn endpoint_indices(&self) -> Result<(usize, usize)> {
        let index = |e: &Expr| match e {
            Expr::Column(c) => self.input.schema().index_of_column(c),
            other => Err(DataFusionError::Internal(format!(
                "a triangle's endpoint must be a column; got {other}"
            ))),
        };
        Ok((index(&self.source)?, index(&self.destination)?))
    }
}

impl PartialEq for TriangleNode {
    fn eq(&self, other: &Self) -> bool {
        (&self.graph, self.steps, self.counted) == (&other.graph, other.steps, other.counted)
            && (&self.input, &self.vertices) == (&other.input, &other.vertices)
            && (&self.source, &self.destination) == (&other.source, &other.destination)
    }
}

impl Eq for TriangleNode {}

impl Hash for TriangleNode {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (&self.graph, self.steps, self.counted).hash(state);
        (&self.input, &self.vertices).hash(state);
        (&self.source, &self.destination).hash(state);
    }
}

impl PartialOrd for TriangleNode {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        (&self.graph, self.steps, self.counted)
            .partial_cmp(&(&other.graph, other.steps, other.counted))
            .filter(|o| o.is_ne())
    }
}

impl UserDefinedLogicalNodeCore for TriangleNode {
    fn name(&self) -> &str {
        "TriangleMatch"
    }

    fn inputs(&self) -> Vec<&LogicalPlan> {
        let mut inputs = vec![self.input.as_ref()];
        inputs.extend(self.vertices.as_deref());
        inputs
    }

    fn schema(&self) -> &DFSchemaRef {
        &self.schema
    }

    fn expressions(&self) -> Vec<Expr> {
        vec![]
    }

    fn fmt_for_explain(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "TriangleMatch: graph={}, ", self.graph)?;
        write_pattern(f, self.steps, self.counted)
    }

    fn with_exprs_and_inputs(&self, _exprs: Vec<Expr>, inputs: Vec<LogicalPlan>) -> Result<Self> {
        let expected = self.inputs().len();
        if inputs.len() != expected {
            return Err(DataFusionError::Internal(format!(
                "TriangleMatch has {expected} inputs; got {}",
                inputs.len()
            )));
        }
        let mut inputs = inputs.into_iter().map(Arc::new);
        Ok(Self {
            input: inputs.next().expect("checked above"),
            vertices: inputs.next(),
            ..self.clone()
        })
    }

    fn necessary_children_exprs(&self, _output_columns: &[usize]) -> Option<Vec<Vec<usize>>> {
        let (source, destination) = self.endpoint_indices().ok()?;
        let mut children = vec![vec![source, destination]];
        children.extend(self.vertices.as_ref().map(|_| vec![0]));
        Some(children)
    }

    /// A filter on the matches cannot move into the edges.
    fn prevent_predicate_push_down_columns(&self) -> std::collections::HashSet<String> {
        self.schema
            .fields()
            .iter()
            .map(|f| f.name().clone())
            .collect()
    }
}

/// `pattern=(0)-[]->(1)-[]->(2)-[]->(0)`, and `, count`.
fn write_pattern(f: &mut fmt::Formatter, steps: [Step; 3], counted: bool) -> fmt::Result {
    write!(f, "pattern=(0)")?;
    for (i, step) in steps.into_iter().enumerate() {
        let arrow = match step {
            Step::Out => "-[]->",
            Step::In => "<-[]-",
            Step::Both => "-[]-",
        };
        write!(f, "{arrow}({})", (i + 1) % 3)?;
    }
    if counted {
        write!(f, ", count")?;
    }
    Ok(())
}

/// Sets a flag when dropped, so that work off the async workers stops once
/// the query that waits for it is dropped.
pub(super) struct StopOnDrop(pub Arc<AtomicBool>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// What the partitions of one execution share: the index and the lists made
/// from it, once one of them has.
type Prepared = Arc<OnceCell<(Arc<GraphIndex>, TriangleMatches)>>;

/// Builds or fetches the graph index of its first child's edge rows, and
/// gives the matches of a triangle pattern on it: each partition the ones of
/// its share of the nodes; or their number, from one partition.
#[derive(Debug)]
pub struct TriangleExec {
    edges: Edges,
    steps: [Step; 3],
    counted: bool,
    columns: Columns,
    input: Arc<dyn ExecutionPlan>,
    /// What the current execution's partitions share, and how many of them
    /// are still to start: held until all have, whether they run together or
    /// one after another.
    running: Mutex<Option<(Shared, usize)>>,
    properties: Arc<PlanProperties>,
}

/// [`Prepared`], for `Debug`.
struct Shared(Prepared);

impl fmt::Debug for Shared {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Shared(prepared: {})", self.0.initialized())
    }
}

impl TriangleExec {
    pub(super) fn new(
        node: &TriangleNode,
        edges: Edges,
        input: Arc<dyn ExecutionPlan>,
        partitions: usize,
    ) -> Self {
        let columns = Columns::all(Arc::new(node.schema.as_arrow().clone()));
        let partitions = if node.counted { 1 } else { partitions.max(1) };
        Self::with(edges, node.steps, node.counted, columns, input, partitions)
    }

    fn with(
        edges: Edges,
        steps: [Step; 3],
        counted: bool,
        columns: Columns,
        input: Arc<dyn ExecutionPlan>,
        partitions: usize,
    ) -> Self {
        let properties = Arc::new(PlanProperties::new(
            EquivalenceProperties::new(Arc::clone(columns.schema())),
            Partitioning::UnknownPartitioning(partitions),
            EmissionType::Incremental,
            Boundedness::Bounded,
        ));
        Self {
            edges,
            steps,
            counted,
            columns,
            input,
            running: Mutex::new(None),
            properties,
        }
    }

    /// The columns each child is sorted by when its order is not fixed: a
    /// cached index is shared with functions whose results depend on it.
    pub(super) fn input_keys(&self) -> Vec<Vec<usize>> {
        let (source, destination) = self.edges.endpoints;
        let mut keys = vec![vec![source, destination]];
        keys.extend(self.edges.vertices.as_ref().map(|_| vec![0]));
        keys
    }

    /// What this execution's partitions share, as one of them starts.
    fn prepared(&self) -> Prepared {
        let partitions = self.properties.partitioning.partition_count();
        let mut running = self.running.lock().expect("not poisoned");
        let (shared, left) = running
            .take()
            .unwrap_or_else(|| (Shared(Prepared::default()), partitions));
        let prepared = Arc::clone(&shared.0);
        if left > 1 {
            *running = Some((shared, left - 1));
        }
        prepared
    }
}

impl DisplayAs for TriangleExec {
    fn fmt_as(&self, _t: DisplayFormatType, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "TriangleExec: graph={}, ", self.edges.graph)?;
        write_pattern(f, self.steps, self.counted)?;
        write!(f, "{}", self.columns)
    }
}

impl ExecutionPlan for TriangleExec {
    fn name(&self) -> &str {
        "TriangleExec"
    }

    fn properties(&self) -> &Arc<PlanProperties> {
        &self.properties
    }

    fn children(&self) -> Vec<&Arc<dyn ExecutionPlan>> {
        let mut children = vec![&self.input];
        children.extend(self.edges.vertices.as_ref().map(|v| &v.plan));
        children
    }

    fn benefits_from_input_partitioning(&self) -> Vec<bool> {
        vec![false; self.children().len()]
    }

    fn apply_expressions(
        &self,
        _f: &mut dyn FnMut(&Arc<dyn PhysicalExpr>) -> Result<TreeNodeRecursion>,
    ) -> Result<TreeNodeRecursion> {
        Ok(TreeNodeRecursion::Continue)
    }

    fn with_new_children(
        self: Arc<Self>,
        children: Vec<Arc<dyn ExecutionPlan>>,
    ) -> Result<Arc<dyn ExecutionPlan>> {
        let expected = self.children().len();
        if children.len() != expected {
            return Err(DataFusionError::Internal(format!(
                "TriangleExec has {expected} children; got {}",
                children.len()
            )));
        }
        let mut children = children.into_iter();
        let input = children.next().expect("checked above");
        let mut edges = self.edges.clone();
        if let Some(vertices) = &mut edges.vertices {
            vertices.plan = children.next().expect("checked above");
        }
        Ok(Arc::new(Self::with(
            edges,
            self.steps,
            self.counted,
            self.columns.clone(),
            input,
            self.properties.output_partitioning().partition_count(),
        )))
    }

    /// Only the keys the projection above reads are built (URSA-76).
    fn try_swapping_with_projection(
        &self,
        projection: &ProjectionExec,
    ) -> Result<Option<Arc<dyn ExecutionPlan>>> {
        projection::swap(projection, &self.columns, |columns| {
            Arc::new(Self::with(
                self.edges.clone(),
                self.steps,
                self.counted,
                columns,
                Arc::clone(&self.input),
                self.properties.output_partitioning().partition_count(),
            ))
        })
    }

    fn execute(
        &self,
        partition: usize,
        context: Arc<TaskContext>,
    ) -> Result<SendableRecordBatchStream> {
        let partitions = self.properties.output_partitioning().partition_count();
        if partition >= partitions {
            return Err(DataFusionError::Internal(format!(
                "TriangleExec has {partitions} partitions; asked for {partition}"
            )));
        }
        let prepared = self.prepared();
        let (edges, input, steps) = (self.edges.clone(), Arc::clone(&self.input), self.steps);
        let (columns, counted) = (self.columns.clone(), self.counted);
        let ready = async move {
            prepared
                .get_or_try_init(|| async {
                    let index = unweighted_index(&edges, input, &context).await?;
                    let on = Arc::clone(&index);
                    let matches =
                        crate::run_blocking(move || TriangleMatches::build(&on.topology, steps))
                            .await
                            .map_err(failed)?;
                    Ok::<_, DataFusionError>((index, matches))
                })
                .await?;
            Ok::<_, DataFusionError>(prepared)
        };
        let schema = Arc::clone(self.columns.schema());
        let batches = async move {
            let prepared = ready.await?;
            if counted {
                let n = count(prepared).await?;
                let batch = (n > 0)
                    .then(|| columns.batch(1, |_| Ok(Arc::new(Int64Array::from(vec![n])))))
                    .transpose()?;
                return Ok(futures::future::Either::Left(futures::stream::iter(
                    batch.map(Ok),
                )));
            }
            let reader = Reader {
                prepared,
                columns,
                next_block: partition,
                partitions,
                cursor: Cursor::default(),
                reading: false,
                found: Vec::new(),
                done: 0,
                nodes: Default::default(),
                built: Vec::new(),
            };
            let stream = futures::stream::try_unfold(reader, |mut reader| async move {
                loop {
                    match reader.read()? {
                        Read::Batch(batch) => return Ok(Some((batch, reader))),
                        Read::End => return Ok(None),
                        Read::Nothing => yield_now().await,
                    }
                }
            });
            Ok::<_, DataFusionError>(futures::future::Either::Right(stream))
        };
        Ok(Box::pin(RecordBatchStreamAdapter::new(
            schema,
            futures::stream::once(batches).try_flatten(),
        )))
    }
}

fn failed(e: impl fmt::Display) -> DataFusionError {
    DataFusionError::Execution(format!("matching triangles failed: {e}"))
}

/// The number of matches.
async fn count(prepared: Prepared) -> Result<i64> {
    let stop = StopOnDrop(Arc::default());
    let flag = Arc::clone(&stop.0);
    let n = crate::run_blocking(move || {
        let (_, matches) = prepared.get().expect("prepared before");
        matches.count(&flag)
    })
    .await
    .map_err(failed)?
    .ok_or_else(|| failed("stopped"))?;
    i64::try_from(n).map_err(|_| {
        DataFusionError::Execution(format!(
            "in GRAPH_TABLE: the pattern has {n} matches, more than a count can hold ({})",
            i64::MAX
        ))
    })
}

/// Let the other tasks of this thread run. (`tokio::task::yield_now` without
/// a runtime, which the browser has none of.)
async fn yield_now() {
    let mut yielded = false;
    std::future::poll_fn(|context| {
        if std::mem::replace(&mut yielded, true) {
            return std::task::Poll::Ready(());
        }
        context.waker().wake_by_ref();
        std::task::Poll::Pending
    })
    .await
}

/// One partition's place in its share of the matches: every
/// `partitions`-th block. The heavy blocks are next to each other, so each
/// partition has some.
struct Reader {
    prepared: Prepared,
    columns: Columns,
    next_block: usize,
    partitions: usize,
    cursor: Cursor,
    /// Whether `cursor` is in a block.
    reading: bool,
    /// Matches read and not yet given, and how many times the first already
    /// was.
    found: Vec<Match>,
    done: u64,
    /// The rows of the next batch.
    nodes: [Vec<u32>; 3],
    /// Batches built and not yet given, the next last: a batch's rows are
    /// several where their ids do not fit one (URSA-45).
    built: Vec<RecordBatch>,
}

enum Read {
    Batch(RecordBatch),
    /// Enough was read for one poll, and no batch is full.
    Nothing,
    End,
}

impl Reader {
    fn read(&mut self) -> Result<Read> {
        if let Some(batch) = self.built.pop() {
            return Ok(Read::Batch(batch));
        }
        let prepared = Arc::clone(&self.prepared);
        let (index, matches) = prepared.get().expect("prepared before");
        let mut entries = 0;
        loop {
            self.fill();
            if self.nodes[0].len() == BATCH_ROWS {
                return self.batch(index).map(Read::Batch);
            }
            if entries >= ENTRIES_PER_POLL {
                return Ok(Read::Nothing);
            }
            if self.reading {
                match matches.read(&mut self.cursor, &mut self.found) {
                    Some(read) => entries += read,
                    None => self.reading = false,
                }
            } else if self.next_block < matches.n_blocks() {
                matches.start(&mut self.cursor, self.next_block);
                self.next_block += self.partitions;
                self.reading = true;
            } else if self.nodes[0].is_empty() {
                return Ok(Read::End);
            } else {
                return self.batch(index).map(Read::Batch);
            }
        }
    }

    /// Move matches found to the next batch's rows, each as many times as
    /// it is one, until it is full.
    fn fill(&mut self) {
        while let Some(m) = self.found.last() {
            let room = BATCH_ROWS - self.nodes[0].len();
            if room == 0 {
                return;
            }
            let left = m.times - self.done;
            let take = left.min(room as u64);
            for (rows, node) in self.nodes.iter_mut().zip(m.nodes) {
                rows.resize(rows.len() + take as usize, node);
            }
            if take == left {
                self.found.pop();
                self.done = 0;
            } else {
                self.done += take;
            }
        }
    }

    fn batch(&mut self, index: &GraphIndex) -> Result<RecordBatch> {
        let nodes = &mut self.nodes;
        let rows = nodes[0].len();
        let rows = self
            .columns
            .rows(rows, |i| Ok(Column::nodes(std::mem::take(&mut nodes[i]))))?;
        self.built = rows.batches(Ids::of(index))?;
        self.built.reverse();
        // A column that is not given left its rows.
        self.nodes.iter_mut().for_each(Vec::clear);
        let first = self.built.pop();
        first.ok_or_else(|| DataFusionError::Internal("a batch of no rows".into()))
    }
}
