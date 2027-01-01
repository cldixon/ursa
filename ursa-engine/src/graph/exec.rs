//! Executing a graph node.
//!
//! [`GraphPlanner`] maps a [`GraphAlgorithmNode`] to a [`GraphAlgorithmExec`]
//! whose children are the planned edge plans. When it executes, it looks up
//! the index in the session's [`IndexCache`]; on a miss it reads a child,
//! its partitions decoded in parallel and handed on in partition order, and
//! builds the index as the rows arrive. Then it runs the calls and emits one
//! batch.
//!
//! Row order matters to the index: dense node ids are given in first-seen
//! order. The build of a graph of 65,536 edges or more then renumbers the
//! nodes by in-degree for locality (#172, `ursa_core::NodeOrder::InDegree`),
//! keeping each node's first-seen id: component labels, the seeded community kernels and sampled sources
//! are defined on those, and the order floating-point sums run in follows
//! both. The child's partitions are read in order, the node asks for no
//! repartitioning of its input, and the session turns off file-scan work
//! stealing, so a file's edges arrive in the file's own order on any thread
//! count.
//!
//! ## A vertex table
//!
//! A graph with a vertex table has its keys as its nodes (#311). Its node has
//! one more child, the keys ([`GraphAlgorithmNode::vertices`]), which the
//! build reads first: each key takes the next dense id, in the table's order,
//! so a node on no edge is a node all the same. The edges are read after,
//! and an edge whose source or destination is not a key is dropped, as an
//! inner join of the edges with the vertex table drops it (DuckPGQ's CSR is
//! built that way). The index counts them ([`GraphIndex::n_dropped`]), for
//! `describe`, and keeps which rows it kept, so weights read row by row line
//! up with the kept edges and a path's edges are still the edge table's rows.
//! The keys' plan is part of the index's cache key: its fingerprint, and the
//! identity of the files it reads, so a changed vertex table builds afresh.
//!
//! ## NULL endpoints
//!
//! An edge with a NULL source or destination is not part of the graph, with
//! or without a vertex table (#336): the build drops it and counts it with
//! the edges to no key, and keeps which rows it kept the same way
//! ([`edge_interner`]). An inner join drops it too, so every path (the
//! algorithms, `hop`, path search, and `GRAPH_TABLE` through the index or as
//! joins) sees the same edges.
//!
//! ## Weights
//!
//! Weights are looked up by edge row, so they must be in the order of the
//! rows the index was built from. A weighted node reads only its weighted
//! child (the endpoints and every weight expression, in one pass, evaluating
//! the weights a batch at a time as it goes), and:
//!
//! - on an index-cache miss, builds the index from those same rows, so the
//!   weights line up by construction;
//! - on a hit, checks that the rows' endpoints are the index's, row for row
//!   (an edge plan over a join need not produce its rows in the same order
//!   twice). If they are not, it reads the child again and builds a private
//!   index from those rows rather than mis-assign a weight.
//!
//! Each distinct weight expression is evaluated once per node, cast to
//! `Float64`, and checked (no nulls, no negative values). Weights that line up with a cached index
//! are stored on it, keyed by the weighted plan's fingerprint and file
//! identities, so the next query with the same weights reads no edges at all.
//! In a database, they are stored with the index on disk too, so a weighted
//! query over a stored index in a later process reads no edges either.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use datafusion::arrow::array::{Array, ArrayRef, BooleanArray, Float64Array};
use datafusion::arrow::buffer::{BooleanBuffer, NullBuffer};
use datafusion::arrow::compute::SortOptions;
use datafusion::arrow::compute::{cast, cast_with_options, concat, CastOptions};
use datafusion::arrow::compute::{filter, filter_record_batch};
use datafusion::arrow::datatypes::DataType;
use datafusion::arrow::record_batch::{RecordBatch, RecordBatchOptions};
use datafusion::catalog::Session;
use datafusion::common::config::ConfigOptions;
use datafusion::common::tree_node::{Transformed, TreeNode, TreeNodeRecursion};
use datafusion::common::ScalarValue;
use datafusion::datasource::physical_plan::FileScanConfig;
use datafusion::datasource::source::DataSourceExec;
use datafusion::error::{DataFusionError, Result};
use datafusion::execution::context::QueryPlanner;
use datafusion::execution::TaskContext;
use datafusion::logical_expr::physical_planning_context::PhysicalPlanningContext;
use datafusion::logical_expr::{Expr, LogicalPlan, UserDefinedLogicalNode};
use datafusion::physical_expr::expressions::Column;
use datafusion::physical_expr::{EquivalenceProperties, PhysicalExpr};
use datafusion::physical_expr::{LexOrdering, PhysicalSortExpr};
use datafusion::physical_optimizer::PhysicalOptimizerRule;
use datafusion::physical_plan::aggregates::AggregateExec;
use datafusion::physical_plan::coalesce_partitions::CoalescePartitionsExec;
use datafusion::physical_plan::execution_plan::{Boundedness, EmissionType};
use datafusion::physical_plan::filter::FilterExec;
use datafusion::physical_plan::metrics::{ExecutionPlanMetricsSet, MetricBuilder, MetricsSet};
use datafusion::physical_plan::projection::ProjectionExec;
use datafusion::physical_plan::repartition::RepartitionExec;
use datafusion::physical_plan::replace_children_if_necessary;
use datafusion::physical_plan::sorts::sort::SortExec;
use datafusion::physical_plan::sorts::sort_preserving_merge::SortPreservingMergeExec;
use datafusion::physical_plan::stream::RecordBatchStreamAdapter;
use datafusion::physical_plan::union::{InterleaveExec, UnionExec};
use datafusion::physical_plan::{
    DisplayAs, DisplayFormatType, ExecutionPlan, ExecutionPlanProperties, Partitioning,
    PlanProperties, SendableRecordBatchStream, StatisticsArgs, StatisticsContext,
};
use datafusion::physical_planner::{ExtensionPlanner, PhysicalPlanner};
use futures::{FutureExt, TryStreamExt};
use ursa_core::catalog::Call;
use ursa_core::topology::RowEndsReader;
use ursa_core::{EdgeInterner, EdgeMask, IdError, IdMap, NodeOrder, RowSource, Topology};

use super::id_batches::{concat_wide, id_error};
use super::in_order::{in_units, read_ahead, InOrder, UNIT_BYTES};
use super::index::{
    file_identities, portable_in, BuildInfo, BuildSize, FileIdentity, GraphIndex, IndexCache,
    IndexHeld, KeptEdges, Weights,
};
use super::kernels;
use super::late_ids::IndexSlot;
use super::node::{
    time_column, weight_column, Excluded, GraphAlgorithmNode, GraphTraversalNode, Output,
    WEIGHTED_DESTINATION, WEIGHTED_SOURCE,
};
use super::partition_split::PartitionRowsExec;
use super::path_search::{self, PathSearchNode, Search};
use super::pattern_expand::PatternExpandExec;
use super::planned::{fingerprint, seen_through};
use super::projection::{self, Columns};
use super::schema_metadata::{SchemaMetadataExec, SchemaMetadataNode};
use super::shared_search::SharedSearch;
use super::sides::{Sides, TwoSided};
use super::subgraph::{self, Subgraph};
use super::times;
use super::traversal::{self, NodeLabels, Traversal, TraversalParam, TraversalParamType};
use super::triangles::{TriangleExec, TriangleNode};
use super::walk_count::{WalkCountExec, WalkCountNode};
use crate::freed_memory::FreedMemory;
use crate::notices::{self, NoticeLevel, Notifier};
use crate::options::IndexLayout;
use crate::planner_fixes::plan_union_schema;

/// The fingerprints of an index's edges and of its vertex keys.
type HeldKey = (String, Option<String>);

/// Plans Ursa's graph nodes. One plans one query.
#[derive(Debug, Default)]
pub struct GraphPlanner {
    /// Where the session keeps the index of each edge input asked about so
    /// far, by its fingerprint and its vertex keys': the searches of a
    /// pattern read one index, and each look asks a remote store for the
    /// identity of every file (URSA-79).
    held: tokio::sync::Mutex<HashMap<HeldKey, Option<IndexHeld>>>,
}

impl GraphPlanner {
    /// [`held_index`], looked up once a planner for each index.
    async fn held(
        &self,
        shape: &Edges,
        input: &Arc<dyn ExecutionPlan>,
        session: &dyn Session,
    ) -> Option<IndexHeld> {
        let edges = shape.fingerprint.clone()?;
        let vertices = match &shape.vertices {
            Some(v) => Some(v.fingerprint.clone()?),
            None => None,
        };
        let mut held = self.held.lock().await;
        if let Some(&held) = held.get(&(edges.clone(), vertices.clone())) {
            return held;
        }
        let found = held_index(shape, input, session).await;
        held.insert((edges, vertices), found);
        found
    }
}

#[async_trait]
impl ExtensionPlanner for GraphPlanner {
    async fn plan_extension(
        &self,
        _planner: &dyn PhysicalPlanner,
        node: &dyn UserDefinedLogicalNode,
        logical_inputs: &[&LogicalPlan],
        physical_inputs: &[Arc<dyn ExecutionPlan>],
        session_state: &dyn Session,
        _planning_ctx: &PhysicalPlanningContext,
    ) -> Result<Option<Arc<dyn ExecutionPlan>>> {
        let unique = |graph: &str, source: &Expr, destination: &Expr| {
            key_names(session_state, graph, source, destination)
        };
        if let Some(exec) = plan_union_schema(node, physical_inputs) {
            return exec.map(Some);
        }
        if let Some(node) = node.as_any().downcast_ref::<SchemaMetadataNode>() {
            return Ok(Some(Arc::new(SchemaMetadataExec::try_new(
                Arc::clone(&physical_inputs[0]),
                Arc::new(node.schema().as_arrow().clone()),
            )?)));
        }
        if let Some(node) = node
            .as_any()
            .downcast_ref::<super::edge_rows::EdgeRowsNode>()
        {
            return Ok(Some(Arc::new(super::edge_rows::EdgeRowsExec::new(
                Arc::clone(&physical_inputs[0]),
                node.endpoints,
            ))));
        }
        if let Some(node) = node.as_any().downcast_ref::<super::apply::GraphApplyNode>() {
            let state = session_state
                .as_any()
                .downcast_ref::<datafusion::execution::context::SessionState>()
                .ok_or_else(|| {
                    DataFusionError::Internal("a LATERAL graph call needs a session state".into())
                })?;
            let input = Arc::clone(&physical_inputs[0]);
            return super::apply_at_once::plan(node, input, state).map(Some);
        }
        if let Some(planned) = node.as_any().downcast_ref::<super::planned::Planned>() {
            return planned.exec().map(Some);
        }
        if let Some(node) = node.as_any().downcast_ref::<GraphTraversalNode>() {
            let unique = unique(&node.graph, &node.source, &node.destination);
            return plan_traversal(node, logical_inputs, physical_inputs, unique).map(Some);
        }
        if let Some(node) = node.as_any().downcast_ref::<PathSearchNode>() {
            let unique = unique(&node.graph, &node.source, &node.destination);
            let mut exec = plan_path_search(node, logical_inputs, physical_inputs, unique)?;
            exec.held = self
                .held(&exec.shape.edges, &exec.input, session_state)
                .await;
            return Ok(Some(Arc::new(exec)));
        }
        if let Some(count) = node.as_any().downcast_ref::<WalkCountNode>() {
            let node = &count.search;
            let unique = unique(&node.graph, &node.source, &node.destination);
            let mut exec = plan_path_search(node, logical_inputs, physical_inputs, unique)?;
            exec.held = self
                .held(&exec.shape.edges, &exec.input, session_state)
                .await;
            return Ok(Some(Arc::new(WalkCountExec::new(count, exec))));
        }
        if let Some(node) = node.as_any().downcast_ref::<TriangleNode>() {
            let edges = Edges {
                graph: node.graph.clone(),
                endpoints: node.endpoint_indices()?,
                id_type: node.id_type.clone(),
                fingerprint: fingerprint(logical_inputs[0]),
                vertices: vertex_input(
                    node.vertices.is_some(),
                    logical_inputs,
                    physical_inputs,
                    1,
                    unique(&node.graph, &node.source, &node.destination),
                )?,
            };
            return Ok(Some(Arc::new(TriangleExec::new(
                node,
                edges,
                Arc::clone(&physical_inputs[0]),
                session_state.config().target_partitions(),
            ))));
        }
        let Some(node) = node.as_any().downcast_ref::<GraphAlgorithmNode>() else {
            return Ok(None);
        };
        let (source, destination) = node.endpoint_indices()?;
        let mut next = 1;
        let weighted = match (
            &node.weighted,
            logical_inputs.get(next),
            physical_inputs.get(next),
        ) {
            (Some(_), Some(logical), Some(physical)) => {
                next += 1;
                Some(weighted_input(logical, physical, node.weights.len())?)
            }
            _ => None,
        };
        let vertices = vertex_input(
            node.vertices.is_some(),
            logical_inputs,
            physical_inputs,
            next,
            unique(&node.graph, &node.source, &node.destination),
        )?;
        // Then a neighbour aggregation's node values, and the nodes and
        // edges the call excludes.
        let mut at = next + usize::from(node.vertices.is_some());
        let mut take_input = |has: bool| -> Result<Option<Arc<dyn ExecutionPlan>>> {
            if !has {
                return Ok(None);
            }
            let input = physical_inputs.get(at).cloned().ok_or_else(|| {
                DataFusionError::Internal("a graph node's inputs were not planned".to_string())
            })?;
            at += 1;
            Ok(Some(input))
        };
        let values = take_input(node.values.is_some())?;
        let exclude = ExcludeInputs {
            nodes: take_input(node.exclude.is_some())?,
            edges: take_input(node.exclude_edges.is_some())?,
            excluded: node.excluded.clone(),
        };
        // A filter over another graph's edges, in a call its index can answer
        // (URSA-46).
        let layout = crate::options::index_layout(session_state.config());
        let masks = values.is_none()
            && exclude.plans().next().is_none()
            && node.outputs.iter().all(|o| subgraph::covers(o, layout));
        let subgraph = session_state
            .as_any()
            .downcast_ref::<datafusion::execution::context::SessionState>()
            .filter(|_| masks)
            .and_then(|state| {
                Subgraph::of(
                    seen_through(logical_inputs[0]),
                    (source, destination),
                    state,
                )
                .map(Arc::new)
            });
        Ok(Some(Arc::new(GraphAlgorithmExec::new(
            Shape {
                subgraph,
                edges: Edges {
                    graph: node.graph.clone(),
                    endpoints: (source, destination),
                    id_type: node.id_type.clone(),
                    fingerprint: fingerprint(logical_inputs[0]),
                    vertices,
                },
                outputs: node.outputs.clone(),
                index_slot: None,
                per_node: node.per_node,
                display: node.display_outputs(),
                columns: Columns::all(Arc::new(node.schema().as_arrow().clone())),
            },
            Arc::clone(&physical_inputs[0]),
            weighted,
            values,
            exclude,
        ))))
    }
}

/// The vertex table whose keys are the nodes of `graph`'s edges from
/// `source` to `destination` (the endpoint columns of a graph node), when
/// they are one vertex table's: its keys must then identify one row each
/// (#411). `None` for the keys of two vertex tables (a `GRAPH_TABLE` search
/// over an edge table between two of them), which may share values.
fn key_names(
    session: &dyn Session,
    graph: &str,
    source: &Expr,
    destination: &Expr,
) -> Option<KeyNames> {
    let graph = session
        .config()
        .get_extension::<super::GraphRegistry>()?
        .get(graph)?;
    let (Expr::Column(source), Expr::Column(destination)) = (source, destination) else {
        return None;
    };
    let table = source.relation.as_ref()?;
    let edges = graph.edge_tables.iter().find(|e| {
        &e.table == table && e.source == source.name && e.destination == destination.name
    })?;
    let from = graph.endpoint_vertex(edges, true)?;
    let to = graph.endpoint_vertex(edges, false)?;
    (from.name == to.name).then(|| KeyNames {
        table: from.name.clone(),
        key: from.key.clone(),
    })
}

/// The vertex keys input at `at`, if the node has one; `unique` as
/// [`VertexInput::unique`].
fn vertex_input(
    has: bool,
    logical_inputs: &[&LogicalPlan],
    physical_inputs: &[Arc<dyn ExecutionPlan>],
    at: usize,
    unique: Option<KeyNames>,
) -> Result<Option<VertexInput>> {
    if !has {
        return Ok(None);
    }
    match (logical_inputs.get(at), physical_inputs.get(at)) {
        (Some(logical), Some(physical)) => Ok(Some(VertexInput {
            plan: Arc::clone(physical),
            fingerprint: fingerprint(logical),
            unique,
        })),
        _ => Err(DataFusionError::Internal(
            "a graph node's vertex keys were not planned".to_string(),
        )),
    }
}

/// The weighted edge plan `physical` (planned from `logical`), with
/// `n_weights` weight columns.
fn weighted_input(
    logical: &LogicalPlan,
    physical: &Arc<dyn ExecutionPlan>,
    n_weights: usize,
) -> Result<WeightedInput> {
    edge_columns(logical, physical, n_weights, EdgeValues::Weights)
}

/// The edge plan `physical` (planned from `logical`), with `n` columns of
/// `values`.
fn edge_columns(
    logical: &LogicalPlan,
    physical: &Arc<dyn ExecutionPlan>,
    n: usize,
    values: EdgeValues,
) -> Result<WeightedInput> {
    let schema = logical.schema();
    let column = |name: &str| schema.index_of_column_by_name(None, name);
    let missing =
        |name: &str| DataFusionError::Internal(format!("the weighted edge plan has no {name}"));
    let weights = (0..n)
        .map(|i| {
            let name = match values {
                EdgeValues::Weights => weight_column(i),
                EdgeValues::Times => time_column(i),
            };
            column(&name).ok_or_else(|| missing(&name))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(WeightedInput {
        plan: Arc::clone(physical),
        source: column(WEIGHTED_SOURCE).ok_or_else(|| missing(WEIGHTED_SOURCE))?,
        destination: column(WEIGHTED_DESTINATION).ok_or_else(|| missing(WEIGHTED_DESTINATION))?,
        weights,
        values,
        fingerprint: fingerprint(logical),
    })
}

/// The exec of a traversal node.
fn plan_traversal(
    node: &GraphTraversalNode,
    logical_inputs: &[&LogicalPlan],
    physical_inputs: &[Arc<dyn ExecutionPlan>],
    unique: Option<KeyNames>,
) -> Result<Arc<dyn ExecutionPlan>> {
    let expected = 1
        + usize::from(node.weighted.is_some())
        + usize::from(node.vertices.is_some())
        + node.nodes.len()
        + node.constants.len()
        + usize::from(node.exclude.is_some())
        + usize::from(node.exclude_edges.is_some());
    if logical_inputs.len() != expected || physical_inputs.len() != expected {
        return Err(DataFusionError::Internal(format!(
            "GraphTraversal has {expected} inputs; planned {}",
            physical_inputs.len()
        )));
    }
    let (source, destination) = node.endpoint_indices()?;
    let mut next = 1;
    let weighted = match node.weighted {
        Some(_) => {
            next += 1;
            let values = match node.traversal.spec().takes_times() {
                true => EdgeValues::Times,
                false => EdgeValues::Weights,
            };
            // Every column after the two endpoints.
            let n = logical_inputs[1].schema().fields().len() - 2;
            let (logical, physical) = (logical_inputs[1], &physical_inputs[1]);
            Some(edge_columns(logical, physical, n, values)?)
        }
        None => None,
    };
    let vertices = vertex_input(
        node.vertices.is_some(),
        logical_inputs,
        physical_inputs,
        next,
        unique,
    )?;
    next += usize::from(vertices.is_some());
    let mut rest = physical_inputs[next..].iter().cloned();
    let nodes: Vec<_> = rest.by_ref().take(node.nodes.len()).collect();
    let constants: Vec<_> = rest.by_ref().take(node.constants.len()).collect();
    let exclude = ExcludeInputs {
        nodes: node.exclude.as_ref().and_then(|_| rest.next()),
        edges: node.exclude_edges.as_ref().and_then(|_| rest.next()),
        excluded: node.excluded.clone(),
    };
    Ok(Arc::new(GraphTraversalExec::new(
        TraversalShape {
            edges: Edges {
                graph: node.graph.clone(),
                endpoints: (source, destination),
                id_type: node.id_type.clone(),
                fingerprint: fingerprint(logical_inputs[0]),
                vertices,
            },
            sides: node.sides.clone(),
            traversal: node.traversal,
            from_query: node.from_query.clone(),
            constants: node.constants.iter().map(|(name, _)| *name).collect(),
            expressions: node.expressions.clone(),
            display: node.display_call(),
            columns: Columns::all(Arc::new(node.schema().as_arrow().clone())),
        },
        Arc::clone(&physical_inputs[0]),
        weighted,
        nodes,
        constants,
        exclude,
    )))
}

/// Where the session keeps the index of the edges `input` reads, if it
/// does: then running the node reads none of its edge or vertex inputs.
async fn held_index(
    shape: &Edges,
    input: &Arc<dyn ExecutionPlan>,
    session: &dyn Session,
) -> Option<IndexHeld> {
    let context = session.task_ctx();
    let cache = context.session_config().get_extension::<IndexCache>()?;
    let key = index_key(shape, input, &context).await.ok()??;
    cache.holds(context.session_config(), &key)
}

fn plan_path_search(
    node: &PathSearchNode,
    logical_inputs: &[&LogicalPlan],
    physical_inputs: &[Arc<dyn ExecutionPlan>],
    unique: Option<KeyNames>,
) -> Result<PathSearchExec> {
    let expected = 2
        + usize::from(node.vertices.is_some())
        + usize::from(node.filter.is_some())
        + usize::from(node.targets.is_some());
    if physical_inputs.len() != expected || logical_inputs.len() != expected {
        return Err(DataFusionError::Internal(format!(
            "PathSearch has {expected} inputs; planned {}",
            physical_inputs.len()
        )));
    }
    let vertices = vertex_input(
        node.vertices.is_some(),
        logical_inputs,
        physical_inputs,
        1,
        unique,
    )?;
    let mut starts = 1 + usize::from(vertices.is_some());
    let filter = match &node.filter {
        Some(filter) => {
            let edges = weighted_input(logical_inputs[starts], &physical_inputs[starts], 1)?;
            starts += 1;
            Some(FilterInput {
                edges,
                written: filter.written.clone(),
            })
        }
        None => None,
    };
    Ok(PathSearchExec::new(
        PathShape {
            edges: Edges {
                graph: node.graph.clone(),
                endpoints: node.endpoint_indices()?,
                id_type: node.id_type.clone(),
                fingerprint: fingerprint(logical_inputs[0]),
                vertices,
            },
            filter,
            search: node.search,
            known_only: node.known_only,
            number: node.number,
            columns: Columns::all(Arc::new(node.schema().as_arrow().clone())),
        },
        Arc::clone(&physical_inputs[0]),
        Arc::clone(&physical_inputs[starts]),
        node.targets
            .as_ref()
            .map(|_| Arc::clone(&physical_inputs[starts + 1])),
    ))
}

/// The condition a searched path's edges must satisfy (see
/// [`path_search::EdgeFilter`]).
#[derive(Debug, Clone)]
pub(super) struct FilterInput {
    /// The edge rows, with a weight of 1 where the condition holds and 0
    /// where it does not.
    edges: WeightedInput,
    /// The condition, as written.
    written: String,
}

#[derive(Debug, Clone)]
pub(super) struct PathShape {
    pub(super) edges: Edges,
    /// The condition on the edges, if there is one: its plan is a child.
    pub(super) filter: Option<FilterInput>,
    pub(super) search: Search,
    pub(super) known_only: bool,
    /// Which search of the lowered pattern it is ([`PathSearchNode`]'s).
    pub(super) number: u64,
    /// The columns of the result it gives (see [`super::projection`]).
    columns: Columns,
}

/// Builds or fetches a graph index from its first child's edge rows, reads
/// the start nodes its next child produces (and the targets its last, if it
/// has them), and searches paths from them (see [`super::path_search`]).
/// `EXPLAIN ANALYZE` shows how many path prefixes it extended (`expanded`).
/// When the session held the index as the node was planned, `EXPLAIN` says
/// so (`index=stored, sources: 2 files, not read`, #351): once the plan is
/// optimized, its edge and vertex inputs, which do not run, are no longer
/// its children, so `EXPLAIN` does not draw them (#384, N48). They are kept,
/// optimized, to build the index from should the session no longer hold it
/// when the node runs.
#[derive(Debug)]
pub struct PathSearchExec {
    pub(super) shape: PathShape,
    pub(super) input: Arc<dyn ExecutionPlan>,
    pub(super) starts: Arc<dyn ExecutionPlan>,
    pub(super) targets: Option<Arc<dyn ExecutionPlan>>,
    /// Where the session kept the index when the node was planned.
    held: Option<IndexHeld>,
    /// Whether the edge and vertex inputs are left out of the children: set
    /// by [`CollapseHeldInputs`] when the index is `held`.
    collapsed: bool,
    /// The result it shares with its copies in the plan (URSA-79).
    shared: Option<Arc<SharedSearch>>,
    properties: Arc<PlanProperties>,
    metrics: ExecutionPlanMetricsSet,
}

impl PathSearchExec {
    fn new(
        shape: PathShape,
        input: Arc<dyn ExecutionPlan>,
        starts: Arc<dyn ExecutionPlan>,
        targets: Option<Arc<dyn ExecutionPlan>>,
    ) -> Self {
        let properties = Arc::new(PlanProperties::new(
            EquivalenceProperties::new(Arc::clone(shape.columns.schema())),
            Partitioning::UnknownPartitioning(1),
            EmissionType::Final,
            Boundedness::Bounded,
        ));
        Self {
            shape,
            input,
            starts,
            targets,
            held: None,
            collapsed: false,
            shared: None,
            properties,
            metrics: ExecutionPlanMetricsSet::new(),
        }
    }

    /// This node with its edge and vertex inputs left out of its children.
    fn collapse(&self) -> Self {
        let mut exec = Self::new(
            self.shape.clone(),
            Arc::clone(&self.input),
            Arc::clone(&self.starts),
            self.targets.clone(),
        );
        exec.held = self.held;
        exec.shared = self.shared.clone();
        exec.collapsed = true;
        exec
    }

    pub(super) fn graph(&self) -> &str {
        &self.shape.edges.graph
    }

    pub(super) fn edges(&self) -> &Edges {
        &self.shape.edges
    }

    pub(super) fn input(&self) -> &Arc<dyn ExecutionPlan> {
        &self.input
    }

    pub(super) fn starts(&self) -> &Arc<dyn ExecutionPlan> {
        &self.starts
    }

    pub(super) fn targets(&self) -> Option<&Arc<dyn ExecutionPlan>> {
        self.targets.as_ref()
    }

    pub(super) fn search(&self) -> &Search {
        &self.shape.search
    }

    pub(super) fn columns(&self) -> &Columns {
        &self.shape.columns
    }

    /// Which search of the lowered pattern it is: its copies have the same
    /// number, and give the same rows (URSA-79).
    pub(super) fn number(&self) -> u64 {
        self.shape.number
    }

    /// Whether it searches the index `other` does, and every edge of it: a
    /// search with a condition on its edges is like no other.
    pub(super) fn same_index(&self, other: &Self) -> bool {
        let (a, b) = (&self.shape.edges, &other.shape.edges);
        let keys = |e: &Edges| e.vertices.as_ref().map(|v| v.fingerprint.clone());
        self.shape.filter.is_none()
            && other.shape.filter.is_none()
            && a.graph == b.graph
            && a.endpoints == b.endpoints
            && a.fingerprint.is_some()
            && a.fingerprint == b.fingerprint
            && keys(a) == keys(b)
            && keys(a) != Some(None)
    }

    /// The vertex table's keys its index's nodes are numbered by, when they
    /// are one table's, each one row.
    pub(super) fn numbering_keys(&self) -> Option<&Arc<dyn ExecutionPlan>> {
        let vertices = self.shape.edges.vertices.as_ref()?;
        vertices.unique.as_ref().map(|_| &vertices.plan)
    }

    /// This search, for an operator that runs it itself: its result is no
    /// longer shared.
    pub(super) fn alone(&self) -> Self {
        let mut exec = self.copy(self.shape.clone());
        exec.shared = None;
        exec
    }

    /// This search with its result shared by `shared`.
    pub(super) fn sharing(&self, shared: Arc<SharedSearch>) -> Self {
        let mut exec = self.copy(self.shape.clone());
        exec.shared = Some(shared);
        exec
    }

    /// This search with `shape`, over the same inputs.
    fn copy(&self, shape: PathShape) -> Self {
        let mut exec = Self::new(
            shape,
            Arc::clone(&self.input),
            Arc::clone(&self.starts),
            self.targets.clone(),
        );
        exec.held = self.held;
        exec.collapsed = self.collapsed;
        exec.shared = self.shared.clone();
        exec
    }

    /// `, index=stored, sources: 2 files, not read`, when the index was held
    /// as the search was planned.
    pub(super) fn fmt_held(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self.held {
            Some(held) => write!(f, ", index={held}, sources: {}, not read", self.sources()),
            None => Ok(()),
        }
    }

    /// This search over `children`, as [`ExecutionPlan::children`] gives them.
    pub(super) fn with_children(&self, children: Vec<Arc<dyn ExecutionPlan>>) -> Result<Self> {
        let expected = self.children().len();
        if children.len() != expected {
            return Err(DataFusionError::Internal(format!(
                "PathSearchExec has {expected} children; got {}",
                children.len()
            )));
        }
        let mut children = children.into_iter();
        let mut shape = self.shape.clone();
        let input = if self.collapsed {
            Arc::clone(&self.input)
        } else {
            let input = children.next().expect("checked above");
            shape.edges.vertices = shape.edges.vertices.map(|v| VertexInput {
                plan: children.next().expect("checked above"),
                ..v
            });
            input
        };
        if let Some(filter) = &mut shape.filter {
            filter.edges.plan = children.next().expect("checked above");
        }
        let starts = children.next().expect("checked above");
        let targets = self.targets.as_ref().and_then(|_| children.next());
        let mut exec = Self::new(shape, input, starts, targets);
        exec.held = self.held;
        exec.collapsed = self.collapsed;
        exec.shared = self.shared.clone();
        Ok(exec)
    }

    /// What the index is built from, for `EXPLAIN`: `2 files`, `1 file and
    /// 1 other source`.
    fn sources(&self) -> String {
        let mut files = Vec::new();
        let mut others = 0usize;
        let plans =
            std::iter::once(&self.input).chain(self.shape.edges.vertices.as_ref().map(|v| &v.plan));
        for plan in plans {
            let _ =
                plan.apply(|node| {
                    match node
                        .downcast_ref::<DataSourceExec>()
                        .and_then(|exec| exec.data_source().downcast_ref::<FileScanConfig>())
                    {
                        Some(config) => files.extend(config.file_groups.iter().flat_map(|g| {
                            g.files().iter().map(|f| f.object_meta.location.clone())
                        })),
                        None if node.children().is_empty() => others += 1,
                        None => {}
                    }
                    Ok(TreeNodeRecursion::Continue)
                });
        }
        files.sort();
        files.dedup();
        let plural = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
        match (files.len(), others) {
            (0, 0) => "none".to_string(),
            (f, 0) => plural(f, "file"),
            (0, o) => plural(o, "source"),
            (f, o) => format!("{} and {}", plural(f, "file"), plural(o, "other source")),
        }
    }
}

impl DisplayAs for PathSearchExec {
    fn fmt_as(&self, _t: DisplayFormatType, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "PathSearchExec: graph={}, search={}{}",
            self.shape.edges.graph,
            self.shape.search,
            if self.targets.is_some() {
                ", targets"
            } else {
                ""
            }
        )?;
        if let Some(filter) = &self.shape.filter {
            write!(f, ", where={}", filter.written)?;
        }
        write!(f, "{}", self.shape.columns)?;
        if self.shared.is_some() {
            write!(f, ", shared")?;
        }
        self.fmt_held(f)
    }
}

impl ExecutionPlan for PathSearchExec {
    fn name(&self) -> &str {
        "PathSearchExec"
    }

    fn properties(&self) -> &Arc<PlanProperties> {
        &self.properties
    }

    fn children(&self) -> Vec<&Arc<dyn ExecutionPlan>> {
        let mut children = Vec::new();
        if !self.collapsed {
            children.push(&self.input);
            children.extend(self.shape.edges.vertices.as_ref().map(|v| &v.plan));
        }
        children.extend(self.shape.filter.as_ref().map(|f| &f.edges.plan));
        children.push(&self.starts);
        children.extend(self.targets.as_ref());
        children
    }

    fn metrics(&self) -> Option<MetricsSet> {
        Some(self.metrics.clone_inner())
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
        Ok(Arc::new(self.with_children(children)?))
    }

    /// Only the columns the projection above reads are built (URSA-76; see
    /// [`super::projection`]).
    fn try_swapping_with_projection(
        &self,
        projection: &ProjectionExec,
    ) -> Result<Option<Arc<dyn ExecutionPlan>>> {
        projection::swap(projection, &self.shape.columns, |columns| {
            Arc::new(self.copy(PathShape {
                columns,
                ..self.shape.clone()
            }))
        })
    }

    fn execute(
        &self,
        partition: usize,
        context: Arc<TaskContext>,
    ) -> Result<SendableRecordBatchStream> {
        if partition != 0 {
            return Err(DataFusionError::Internal(format!(
                "PathSearchExec has one partition; asked for {partition}"
            )));
        }
        let schema = Arc::clone(self.shape.columns.schema());
        let batches = match &self.shared {
            // One of its copies runs for them all.
            Some(shared) => {
                let given = &shared.columns;
                let at =
                    self.shape.columns.within(given).ok_or_else(|| {
                        DataFusionError::Internal("a shared search's columns".into())
                    })?;
                let run = shared
                    .run
                    .of(&context, || self.run(given.clone(), &context).boxed());
                let schema = Arc::clone(&schema);
                async move {
                    let batches = run.await.map_err(DataFusionError::Shared)?;
                    batches
                        .iter()
                        .map(|batch| {
                            Ok(RecordBatch::try_new_with_options(
                                Arc::clone(&schema),
                                at.iter().map(|&i| Arc::clone(batch.column(i))).collect(),
                                &RecordBatchOptions::new().with_row_count(Some(batch.num_rows())),
                            )?)
                        })
                        .collect::<Result<Vec<_>>>()
                }
                .boxed()
            }
            None => self.run(self.shape.columns.clone(), &context).boxed(),
        };
        let run = async move {
            let batches = batches.await?;
            Ok::<_, DataFusionError>(futures::stream::iter(batches.into_iter().map(Ok)))
        };
        Ok(Box::pin(RecordBatchStreamAdapter::new(
            schema,
            futures::stream::once(run).try_flatten(),
        )))
    }
}

impl PathSearchExec {
    /// The search's rows, with the columns `columns` of its result.
    fn run(
        &self,
        columns: Columns,
        context: &Arc<TaskContext>,
    ) -> impl std::future::Future<Output = Result<Vec<RecordBatch>>> + Send + 'static {
        let shape = PathShape {
            columns,
            ..self.shape.clone()
        };
        let input = Arc::clone(&self.input);
        let starts = Arc::clone(&self.starts);
        let targets = self.targets.clone();
        let context = Arc::clone(context);
        let expanded = MetricBuilder::new(&self.metrics).counter("expanded", 0);
        let max_paths = crate::options::max_paths(context.session_config());
        let notifier = crate::notices::Notifier::of(context.session_config());
        async move {
            let (index, kept) = searched_index(&shape, input, &context).await?;
            if let Some(notice) =
                path_search::floor_notice(&shape.search, index.topology.n_nodes(), max_paths)
            {
                notifier.say(crate::notices::NoticeLevel::On, || notice);
            }
            let starts = search_keys(&starts, "start nodes", &shape.edges, &context).await?;
            let targets = match &targets {
                Some(t) => Some(search_keys(t, "target nodes", &shape.edges, &context).await?),
                None => None,
            };
            let (batches, n) = crate::run_blocking(move || {
                if shape.search.selector == super::pattern::Selector::Cheapest {
                    let kept = kept.as_ref().filter(|k| k.costs.is_some());
                    let (Some(kept), Some(costs)) = (kept, kept.and_then(|k| k.costs.as_ref()))
                    else {
                        return Err(DataFusionError::Internal(
                            "a cheapest path without costs".to_string(),
                        ));
                    };
                    return path_search::run_cheapest(
                        &index.topology,
                        &index.ids,
                        &|e| index.edge_row(e),
                        &kept.mask,
                        costs,
                        &shape.search,
                        &starts,
                        targets.as_ref(),
                        shape.known_only,
                        &shape.columns,
                    );
                }
                path_search::run_given(
                    &index.topology,
                    &index.ids,
                    &|e| index.edge_row(e),
                    kept.as_ref().map(|k| &k.mask),
                    &shape.search,
                    &starts,
                    targets.as_ref(),
                    shape.known_only,
                    &shape.columns,
                    max_paths,
                )
            })
            .await
            .map_err(|e| DataFusionError::Execution(format!("a path search failed: {e}")))??;
            expanded.add(n);
            Ok(batches)
        }
    }
}

/// The one column of keys `plan` gives (a search's `what`: its start or
/// target nodes), cast to the graph's node id type; `LargeUtf8` for more
/// strings than a `Utf8` column holds (every node of a graph with more than
/// 2 GiB of ids, URSA-45).
pub(super) async fn search_keys(
    plan: &Arc<dyn ExecutionPlan>,
    what: &str,
    edges: &Edges,
    context: &Arc<TaskContext>,
) -> Result<ArrayRef> {
    let batches = drain(plan, &[0], context).await?;
    let id_type = &edges.id_type;
    let mut columns = Vec::with_capacity(batches.len());
    for batch in &batches {
        columns.push(cast(batch[0].as_ref(), id_type).map_err(|_| {
            DataFusionError::Plan(format!(
                "in GRAPH_TABLE: the {what}' keys ({}) cannot be read as graph '{}''s node ids ({id_type})",
                batch[0].data_type(),
                edges.graph
            ))
        })?);
    }
    concat_wide(&columns, id_type)
}

/// A query planner whose physical planner knows Ursa's graph nodes.
#[derive(Debug)]
pub struct UrsaQueryPlanner;

#[async_trait]
impl QueryPlanner for UrsaQueryPlanner {
    async fn create_physical_plan(
        &self,
        logical_plan: &LogicalPlan,
        session_state: &dyn Session,
    ) -> Result<Arc<dyn ExecutionPlan>> {
        crate::shared_cte::create_physical_plan(
            logical_plan.clone(),
            session_state,
            Arc::new(GraphPlanner::default()),
        )
        .await
    }
}

/// A graph node's edge input: where its endpoints are, and how its index is
/// cached.
#[derive(Debug, Clone)]
pub(super) struct Edges {
    pub(super) graph: String,
    /// The source and destination columns of the first input.
    pub(super) endpoints: (usize, usize),
    id_type: DataType,
    /// The edge plan's fingerprint, or `None` if it cannot be cached.
    pub(super) fingerprint: Option<String>,
    /// The graph's vertex keys, if it has a vertex table.
    pub(super) vertices: Option<VertexInput>,
}

/// A graph node's vertex keys: a plan of one column (see the module docs).
#[derive(Debug, Clone)]
pub(super) struct VertexInput {
    pub(super) plan: Arc<dyn ExecutionPlan>,
    /// The keys' plan's fingerprint, or `None` if it cannot be cached.
    fingerprint: Option<String>,
    /// The vertex table the keys are of, when they are one table's: a build
    /// then refuses a key that repeats or is NULL (#411; see
    /// [`super::vertex_keys`]).
    unique: Option<KeyNames>,
}

/// A vertex table and its key, as a refusal of its keys names them.
#[derive(Debug, Clone)]
pub(super) struct KeyNames {
    table: String,
    key: String,
}

/// The node set `interner` was given is fixed: refuse it if `unique` names
/// its vertex table and a key repeats or is NULL.
fn close_keys(
    interner: &mut EdgeInterner,
    unique: Option<&KeyNames>,
    graph: &str,
    id_type: &DataType,
) -> Result<()> {
    if let Some(names) = unique {
        let rows = interner.key_rows();
        if !rows.is_unique() {
            return Err(super::vertex_keys::key_error(
                graph,
                &names.table,
                &names.key,
                rows,
                *id_type == DataType::Utf8,
            ));
        }
    }
    interner.close_nodes();
    Ok(())
}

/// What a [`GraphAlgorithmExec`] computes, besides its children.
#[derive(Debug, Clone)]
struct Shape {
    edges: Edges,
    /// The graph its edges are a filter of, when every output can be
    /// computed on that graph's index ([`super::subgraph`]).
    subgraph: Option<Arc<Subgraph>>,
    outputs: Vec<Output>,
    per_node: bool,
    /// The outputs as `EXPLAIN` shows them.
    display: String,
    /// The columns of the result it gives (see [`super::projection`]).
    columns: Columns,
    /// Where the index is left for the [`super::late_ids`] operator above,
    /// when the `id` column is given as node numbers.
    index_slot: Option<Arc<IndexSlot>>,
}

/// What the columns of a weighted edge plan hold beside the endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EdgeValues {
    /// Numbers, at least 0.
    Weights,
    /// Times, read as ticks ([`super::times`]).
    Times,
}

/// The weighted edge plan, and where its columns are.
#[derive(Debug, Clone)]
pub(super) struct WeightedInput {
    pub(super) plan: Arc<dyn ExecutionPlan>,
    source: usize,
    destination: usize,
    /// One column per weight expression, in the node's order.
    pub(super) weights: Vec<usize>,
    /// What those columns hold.
    pub(super) values: EdgeValues,
    /// The weighted plan's fingerprint, or `None` if it cannot be cached.
    pub(super) fingerprint: Option<String>,
}

/// The nodes and edges a call leaves out of the graph (URSA-131): its last
/// children.
#[derive(Debug, Clone, Default)]
struct ExcludeInputs {
    /// Node ids, one column.
    nodes: Option<Arc<dyn ExecutionPlan>>,
    /// Edges, two columns: source and destination ids.
    edges: Option<Arc<dyn ExecutionPlan>>,
    excluded: Excluded,
}

impl ExcludeInputs {
    /// The children, in order.
    fn plans(&self) -> impl Iterator<Item = &Arc<dyn ExecutionPlan>> {
        self.nodes.iter().chain(self.edges.iter())
    }
}

/// Builds or fetches a graph index from its child's edge rows, and runs
/// graph functions over it.
#[derive(Debug)]
pub struct GraphAlgorithmExec {
    shape: Shape,
    input: Arc<dyn ExecutionPlan>,
    weighted: Option<WeightedInput>,
    /// A neighbour aggregation's node values: node ids, then values.
    values: Option<Arc<dyn ExecutionPlan>>,
    exclude: ExcludeInputs,
    properties: Arc<PlanProperties>,
}

impl GraphAlgorithmExec {
    fn new(
        shape: Shape,
        input: Arc<dyn ExecutionPlan>,
        weighted: Option<WeightedInput>,
        values: Option<Arc<dyn ExecutionPlan>>,
        exclude: ExcludeInputs,
    ) -> Self {
        let properties = Arc::new(PlanProperties::new(
            EquivalenceProperties::new(Arc::clone(shape.columns.schema())),
            Partitioning::UnknownPartitioning(1),
            EmissionType::Final,
            Boundedness::Bounded,
        ));
        Self {
            shape,
            input,
            weighted,
            values,
            exclude,
            properties,
        }
    }
}

impl GraphAlgorithmExec {
    /// This node with its `id` column given as node numbers, and the slot
    /// the index it runs on is left in for the operator that reads their
    /// ids ([`super::late_ids`]); `None` if it gives no `id` column (or
    /// already gives node numbers).
    pub(crate) fn with_node_numbers(&self) -> Result<Option<(Arc<Self>, Arc<IndexSlot>)>> {
        let columns = &self.shape.columns;
        if !self.shape.per_node || !columns.has(0) || columns.node_numbers() {
            return Ok(None);
        }
        let slot = Arc::new(IndexSlot::default());
        let shape = Shape {
            columns: columns.with_node_numbers()?,
            index_slot: Some(Arc::clone(&slot)),
            ..self.shape.clone()
        };
        let exec = Self::new(
            shape,
            Arc::clone(&self.input),
            self.weighted.clone(),
            self.values.clone(),
            self.exclude.clone(),
        );
        Ok(Some((Arc::new(exec), slot)))
    }

    /// This node with each row's number in its result given as a last
    /// column ([`super::tie_order`]); `None` if its result is not one row
    /// per node (or it already gives them).
    pub(crate) fn with_row_numbers(&self) -> Option<Arc<Self>> {
        let columns = &self.shape.columns;
        if !self.shape.per_node || columns.row_numbers() {
            return None;
        }
        let shape = Shape {
            columns: columns.with_row_numbers(),
            ..self.shape.clone()
        };
        Some(Arc::new(Self::new(
            shape,
            Arc::clone(&self.input),
            self.weighted.clone(),
            self.values.clone(),
            self.exclude.clone(),
        )))
    }

    /// The graph's name.
    pub(crate) fn graph(&self) -> &str {
        &self.shape.edges.graph
    }
}

impl DisplayAs for GraphAlgorithmExec {
    fn fmt_as(&self, _t: DisplayFormatType, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "GraphAlgorithmExec: graph={}, outputs=[{}]{}{}",
            self.shape.edges.graph, self.shape.display, self.exclude.excluded, self.shape.columns
        )
    }
}

impl ExecutionPlan for GraphAlgorithmExec {
    fn name(&self) -> &str {
        "GraphAlgorithmExec"
    }

    fn properties(&self) -> &Arc<PlanProperties> {
        &self.properties
    }

    fn children(&self) -> Vec<&Arc<dyn ExecutionPlan>> {
        let mut children = vec![&self.input];
        children.extend(self.weighted.as_ref().map(|w| &w.plan));
        children.extend(self.shape.edges.vertices.as_ref().map(|v| &v.plan));
        children.extend(self.values.as_ref());
        children.extend(self.exclude.plans());
        children
    }

    /// The edges are read partition by partition in order; splitting them
    /// further would only scramble that order.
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
                "GraphAlgorithmExec has {expected} children; got {}",
                children.len()
            )));
        }
        let mut children = children.into_iter();
        let input = children.next().expect("checked above");
        let weighted = self.weighted.clone().map(|w| WeightedInput {
            plan: children.next().expect("checked above"),
            ..w
        });
        let mut shape = self.shape.clone();
        shape.edges.vertices = shape.edges.vertices.map(|v| VertexInput {
            plan: children.next().expect("checked above"),
            ..v
        });
        let values = self
            .values
            .as_ref()
            .map(|_| children.next().expect("checked above"));
        let exclude = ExcludeInputs {
            nodes: self
                .exclude
                .nodes
                .as_ref()
                .map(|_| children.next().expect("checked above")),
            edges: self
                .exclude
                .edges
                .as_ref()
                .map(|_| children.next().expect("checked above")),
            excluded: self.exclude.excluded.clone(),
        };
        Ok(Arc::new(Self::new(shape, input, weighted, values, exclude)))
    }

    /// Only the columns the projection above reads are built (URSA-76; see
    /// [`super::projection`]).
    fn try_swapping_with_projection(
        &self,
        projection: &ProjectionExec,
    ) -> Result<Option<Arc<dyn ExecutionPlan>>> {
        // Its `id` column read as node numbers, or its row numbers, are not
        // columns to narrow.
        if self.shape.columns.node_numbers() || self.shape.columns.row_numbers() {
            return Ok(None);
        }
        projection::swap(projection, &self.shape.columns, |columns| {
            let shape = Shape {
                columns,
                ..self.shape.clone()
            };
            Arc::new(Self::new(
                shape,
                Arc::clone(&self.input),
                self.weighted.clone(),
                self.values.clone(),
                self.exclude.clone(),
            ))
        })
    }

    fn execute(
        &self,
        partition: usize,
        context: Arc<TaskContext>,
    ) -> Result<SendableRecordBatchStream> {
        if partition != 0 {
            return Err(DataFusionError::Internal(format!(
                "GraphAlgorithmExec has one partition; asked for {partition}"
            )));
        }
        let shape = self.shape.clone();
        let input = Arc::clone(&self.input);
        let weighted = self.weighted.clone();
        let values_plan = self.values.clone();
        let exclude = self.exclude.clone();
        let schema = Arc::clone(shape.columns.schema());
        let batch_size = context.session_config().batch_size();
        let run = async move {
            let masked = match &shape.subgraph {
                Some(s) => {
                    let needs = subgraph::Needs::of(&shape.outputs);
                    subgraph::masked(s, &shape.edges, &input, weighted.as_ref(), needs, &context)
                        .await?
                }
                None => None,
            };
            let (index, weights, view) = match masked {
                Some(m) => (m.index, m.weights, Some(m.view)),
                None => {
                    let (index, weights) =
                        verified_index(&shape.edges, input, weighted, &context).await?;
                    (index, weights, None)
                }
            };
            if let Some(slot) = &shape.index_slot {
                slot.put(Arc::clone(&index));
            }
            let notifier = Notifier::of(context.session_config());
            let values = match values_plan {
                Some(plan) => {
                    let batches = drain(&plan, &[0, 1], &context).await?;
                    let categories = shape.outputs.iter().any(|o| {
                        matches!(
                            o.call,
                            Call::Assortativity {
                                kind: "categorical",
                                ..
                            }
                        )
                    });
                    let call = shape.outputs.first().map(|o| o.call);
                    let graph = &shape.edges.graph;
                    Some(kernels::node_values(
                        &index, graph, call, categories, batches, &notifier,
                    )?)
                }
                None => None,
            };
            let nodes = match &exclude.nodes {
                Some(plan) => Some(drain(plan, &[0], &context).await?),
                None => None,
            };
            let edges = match &exclude.edges {
                Some(plan) => Some(drain(plan, &[0, 1], &context).await?),
                None => None,
            };
            let excluded = super::exclude::Excluding {
                graph: &shape.edges.graph,
                excluded: &exclude.excluded,
                notifier: &notifier,
                two_sided: None,
            }
            .exclusion(&index, nodes, edges)?
            .or(view.map(kernels::Exclusion::Filtered));
            let result_limit = crate::options::result_cache_limit(context.session_config());
            if let Some(results) = index.results() {
                results.session().obey(result_limit);
            }
            // The kernels are CPU-bound and parallel (rayon): keep them off
            // the async workers (inline in the browser, which has none).
            let batch = crate::run_blocking(move || {
                // A call left to follow out-edges, on edges that look stored
                // once per undirected tie (URSA-149).
                let mut assumed: Vec<&str> = Vec::new();
                for o in shape.outputs.iter().filter(|o| o.assumed_direction) {
                    if !assumed.contains(&o.call.name()) {
                        assumed.push(o.call.name());
                    }
                }
                if !assumed.is_empty()
                    && notifier.level() >= NoticeLevel::On
                    && match &excluded {
                        Some(kernels::Exclusion::Filtered(view)) => view.looks_one_way(&index),
                        _ => index.looks_one_way(),
                    }
                {
                    notifier.say(NoticeLevel::On, || {
                        super::functions::one_way_notice(&shape.edges.graph, &assumed)
                    });
                }
                let weights = weights.as_deref().map_or(&[][..], Vec::as_slice);
                // Said by the kernels: a run that did not converge, an
                // answer that is a bound (URSA-132).
                let said = notifier.clone();
                let run = || {
                    let rows = kernels::batch(
                        &index,
                        &shape.outputs,
                        weights,
                        values.as_ref(),
                        shape.per_node,
                        &shape.columns,
                        &said,
                        excluded.as_ref(),
                        result_limit,
                    )?;
                    rows.ready(&index)
                };
                // A kernel's own statistics (Louvain's levels) at
                // `ursa.notices = 'all'`.
                match notifier.level() >= NoticeLevel::All {
                    true => ursa_core::algo::trace::traced(
                        Box::new(move |line| notifier.say(NoticeLevel::All, || line.into())),
                        run,
                    ),
                    false => run(),
                }
            })
            .await
            .map_err(|e| DataFusionError::Execution(format!("a graph kernel failed: {e}")))??;
            Ok::<_, DataFusionError>(batch.stream(batch_size))
        };
        Ok(Box::pin(RecordBatchStreamAdapter::new(
            schema,
            futures::stream::once(run).try_flatten(),
        )))
    }
}

/// A kernel's `batch` as batches of `rows` rows at most (the session's
/// `datafusion.execution.batch_size`), in its order. A kernel computes its
/// result whole; given as one batch, the operators above would run on one
/// core, because a repartition hands out whole batches (URSA-76). Each batch
/// is a slice: it shares the result's buffers, and nothing is copied.
pub(super) fn sliced(
    batch: RecordBatch,
    rows: usize,
) -> impl futures::Stream<Item = Result<RecordBatch>> {
    let (n, rows) = (batch.num_rows(), rows.max(1));
    // A result of no rows is still one batch, as it was.
    let starts = (0..n.max(1)).step_by(rows);
    futures::stream::iter(starts.map(move |at| Ok(batch.slice(at, rows.min(n - at)))))
}

/// The index (and the weight columns, for a weighted node) for an algorithm
/// that reads the whole graph, with the checksums of a memory-mapped stored
/// index checked first (`crate::database::mapped`): the arrays are about to
/// be read whole anyway, and a result is never computed from damaged ones.
/// A damaged stored index is dropped and built again from its sources, with
/// a notice.
async fn verified_index(
    edges: &Edges,
    input: Arc<dyn ExecutionPlan>,
    weighted: Option<WeightedInput>,
    context: &Arc<TaskContext>,
) -> Result<(Arc<GraphIndex>, Option<Weights>)> {
    let mut damaged = None;
    loop {
        let (index, weights) = match weighted.clone() {
            None => (
                unweighted_index(edges, Arc::clone(&input), context).await?,
                None,
            ),
            Some(w) => {
                let (index, weights) =
                    weighted_index(edges, Arc::clone(&input), w, context).await?;
                (index, Some(weights))
            }
        };
        let checked = Arc::clone(&index);
        let verified = crate::run_blocking(move || checked.verify_stored())
            .await
            .map_err(|e| DataFusionError::Execution(format!("checking an index failed: {e}")))?;
        match (verified, damaged) {
            (Ok(()), _) => return Ok((index, weights)),
            (Err(why), None) => {
                if let Some(cache) = context.session_config().get_extension::<IndexCache>() {
                    cache.record_damaged_load();
                }
                Notifier::of(context.session_config()).say(NoticeLevel::On, || {
                    format!(
                        "the stored index for {} is damaged ({why}); building it again",
                        edges.graph
                    )
                });
                damaged = Some(why);
            }
            // Built from its sources: not stored, so never damaged.
            (Err(why), Some(_)) => {
                return Err(DataFusionError::Execution(format!(
                    "the index for {} is damaged ({why})",
                    edges.graph
                )))
            }
        }
    }
}

/// The phases of one call and what each took, for its notice at
/// `ursa.notices = 'all'` (URSA-100). At any other level the clock is not read
/// and nothing is kept.
struct Phases {
    last: Option<Instant>,
    took: Vec<(&'static str, Duration)>,
}

impl Phases {
    fn start(notifier: &Notifier) -> Self {
        Self {
            last: phase_clock(notifier),
            took: Vec::new(),
        }
    }

    /// `phase` ends now, and the next begins.
    fn done(&mut self, phase: &'static str) {
        if let Some(last) = &mut self.last {
            let now = Instant::now();
            self.took.push((phase, now - *last));
            *last = now;
        }
    }

    /// `hop on g took 13.1 ms: index 12.0 ms, id lookup 0.040 ms, …`.
    fn say(&self, notifier: &Notifier, call: &str) {
        if self.last.is_none() {
            return;
        }
        notifier.say(NoticeLevel::All, || {
            let took: Vec<String> = self
                .took
                .iter()
                .map(|(phase, took)| format!("{phase} {}", crate::notices::phase(*took)))
                .collect();
            let all: Duration = self.took.iter().map(|(_, took)| *took).sum();
            format!(
                "{call} took {}: {}",
                crate::notices::phase(all),
                took.join(", ")
            )
        });
    }
}

/// What a [`GraphTraversalExec`] computes, besides its children.
#[derive(Debug, Clone)]
struct TraversalShape {
    edges: Edges,
    /// The two vertex tables the edges run between, if they are two (see
    /// [`super::sides`]).
    sides: Option<Sides>,
    traversal: Traversal,
    /// Whether each node-id input is a subquery (see
    /// [`GraphTraversalNode::from_query`]).
    from_query: Vec<bool>,
    /// The parameter of each constant read when the call runs, and what the
    /// weight, the times and the constants are, as written (see
    /// [`GraphTraversalNode::constants`]).
    constants: Vec<&'static str>,
    expressions: Vec<(&'static str, String)>,
    /// The call as `EXPLAIN` shows it.
    display: String,
    /// The columns of the result it gives (see [`super::projection`]).
    columns: Columns,
}

/// Builds or fetches a graph index from its first child's edge rows, reads
/// the node ids its other children produce, and runs a traversal.
#[derive(Debug)]
pub struct GraphTraversalExec {
    shape: TraversalShape,
    input: Arc<dyn ExecutionPlan>,
    weighted: Option<WeightedInput>,
    /// One plan per node-id parameter, in the spec's order.
    nodes: Vec<Arc<dyn ExecutionPlan>>,
    /// One plan per constant of `shape.constants`.
    constants: Vec<Arc<dyn ExecutionPlan>>,
    exclude: ExcludeInputs,
    properties: Arc<PlanProperties>,
}

impl GraphTraversalExec {
    fn new(
        shape: TraversalShape,
        input: Arc<dyn ExecutionPlan>,
        weighted: Option<WeightedInput>,
        nodes: Vec<Arc<dyn ExecutionPlan>>,
        constants: Vec<Arc<dyn ExecutionPlan>>,
        exclude: ExcludeInputs,
    ) -> Self {
        let properties = Arc::new(PlanProperties::new(
            EquivalenceProperties::new(Arc::clone(shape.columns.schema())),
            Partitioning::UnknownPartitioning(1),
            EmissionType::Final,
            Boundedness::Bounded,
        ));
        Self {
            shape,
            input,
            weighted,
            nodes,
            constants,
            exclude,
            properties,
        }
    }
}

impl DisplayAs for GraphTraversalExec {
    fn fmt_as(&self, _t: DisplayFormatType, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "GraphTraversalExec: graph={}, call={}{}{}",
            self.shape.edges.graph, self.shape.display, self.exclude.excluded, self.shape.columns
        )
    }
}

impl ExecutionPlan for GraphTraversalExec {
    fn name(&self) -> &str {
        "GraphTraversalExec"
    }

    fn properties(&self) -> &Arc<PlanProperties> {
        &self.properties
    }

    fn children(&self) -> Vec<&Arc<dyn ExecutionPlan>> {
        let mut children = vec![&self.input];
        children.extend(self.weighted.as_ref().map(|w| &w.plan));
        children.extend(self.shape.edges.vertices.as_ref().map(|v| &v.plan));
        children.extend(self.nodes.iter());
        children.extend(self.constants.iter());
        children.extend(self.exclude.plans());
        children
    }

    /// The edges are read in order (see [`GraphAlgorithmExec`]), and the node
    /// ids in the order their query gives them, which sets the order of the
    /// rows.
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
                "GraphTraversalExec has {expected} children; got {}",
                children.len()
            )));
        }
        let mut children = children.into_iter();
        let input = children.next().expect("checked above");
        let weighted = self.weighted.clone().map(|w| WeightedInput {
            plan: children.next().expect("checked above"),
            ..w
        });
        let mut shape = self.shape.clone();
        shape.edges.vertices = shape.edges.vertices.map(|v| VertexInput {
            plan: children.next().expect("checked above"),
            ..v
        });
        let nodes: Vec<_> = children.by_ref().take(self.nodes.len()).collect();
        let constants: Vec<_> = children.by_ref().take(self.constants.len()).collect();
        let exclude = ExcludeInputs {
            nodes: self.exclude.nodes.as_ref().and_then(|_| children.next()),
            edges: self.exclude.edges.as_ref().and_then(|_| children.next()),
            excluded: self.exclude.excluded.clone(),
        };
        Ok(Arc::new(Self::new(
            shape, input, weighted, nodes, constants, exclude,
        )))
    }

    /// Only the columns the projection above reads are built (URSA-76; see
    /// [`super::projection`]).
    fn try_swapping_with_projection(
        &self,
        projection: &ProjectionExec,
    ) -> Result<Option<Arc<dyn ExecutionPlan>>> {
        projection::swap(projection, &self.shape.columns, |columns| {
            let shape = TraversalShape {
                columns,
                ..self.shape.clone()
            };
            Arc::new(Self::new(
                shape,
                Arc::clone(&self.input),
                self.weighted.clone(),
                self.nodes.clone(),
                self.constants.clone(),
                self.exclude.clone(),
            ))
        })
    }

    fn execute(
        &self,
        partition: usize,
        context: Arc<TaskContext>,
    ) -> Result<SendableRecordBatchStream> {
        if partition != 0 {
            return Err(DataFusionError::Internal(format!(
                "GraphTraversalExec has one partition; asked for {partition}"
            )));
        }
        let mut shape = self.shape.clone();
        let input = Arc::clone(&self.input);
        let weighted = self.weighted.clone();
        let node_plans = self.nodes.clone();
        let constant_plans = self.constants.clone();
        let exclude = self.exclude.clone();
        let schema = Arc::clone(shape.columns.schema());
        let batch_size = context.session_config().batch_size();
        let run = async move {
            // Where the call spends its time, said at `ursa.notices = 'all'`
            // (URSA-100).
            let notifier = Notifier::of(context.session_config());
            let mut phases = Phases::start(&notifier);
            // Before the index: a constant that is no time ends the call.
            if let Some(times) = &weighted {
                let ty = times
                    .plan
                    .schema()
                    .field(times.weights[0])
                    .data_type()
                    .clone();
                for (name, plan) in shape.constants.iter().zip(&constant_plans) {
                    let written = shape.expressions.iter().find(|(n, _)| n == name);
                    let written = written.map_or("", |(_, e)| e.as_str());
                    let argument = format!("{}({name} => {written})", shape.traversal.name());
                    let value = one_value(&argument, plan, &context).await?;
                    shape.traversal.set_constant(name, &argument, &value, &ty)?;
                }
            }
            let (index, weights) = match weighted {
                None => (unweighted_index(&shape.edges, input, &context).await?, None),
                Some(w) => {
                    let (index, weights) = weighted_index(&shape.edges, input, w, &context).await?;
                    (index, Some(weights))
                }
            };
            // An edge table between two vertex tables: the call runs on the
            // graph of the two, and ids are looked up among the keys.
            let keys = Arc::clone(&index);
            let two = match &shape.sides {
                Some(sides) => Some(two_sided(&keys, &shape.edges, sides, &context).await?),
                None => None,
            };
            let index = two.as_ref().map_or(index, |two| two.index(&keys));
            phases.done("index");
            let spec = shape.traversal.spec();
            let mut nodes = Vec::with_capacity(node_plans.len());
            let mut labels = None;
            let mut node_weights = None;
            for (i, (param, plan)) in spec.node_params().zip(&node_plans).enumerate() {
                let given = param.columns_given(plan.schema().fields().len());
                let columns: Vec<usize> = (0..given).collect();
                let batches = drain(plan, &columns, &context).await?;
                let from_query = shape.from_query.get(i).copied().unwrap_or(true);
                if param.columns() == 2 {
                    say_no_rows(&shape, param, &batches, &notifier);
                }
                if param.ty == TraversalParamType::Labels {
                    let column = |c: usize| batches.iter().map(|b| Arc::clone(&b[c])).collect();
                    let ids = node_ids(&shape, param, &index, column(0), from_query, &notifier)?;
                    let ty = plan.schema().field(1).data_type().clone();
                    let given = NodeLabels::new(&ids, column(1), &ty, index.ids.len());
                    labels = Some(given.map_err(|e| {
                        let argument = format!("{}({} =>)", spec.name, param.name);
                        e.explained(&argument, param.label_word(), &index.ids)
                    })?);
                    continue;
                }
                if param.ty == TraversalParamType::WeightedNodes && given == 2 {
                    let column = |c: usize| batches.iter().map(|b| Arc::clone(&b[c])).collect();
                    let ids = node_ids(&shape, param, &index, column(0), from_query, &notifier)?;
                    let argument = format!("{}({} =>)", spec.name, param.name);
                    let weights: Vec<ArrayRef> = column(1);
                    node_weights = Some(traversal::weights_of_nodes(&argument, &weights)?);
                    nodes.push(ids);
                    continue;
                }
                // One list of ids per column: two for pairs.
                for c in columns {
                    let ids = batches.iter().map(|b| Arc::clone(&b[c])).collect();
                    nodes.push(node_ids(&shape, param, &index, ids, from_query, &notifier)?);
                }
            }
            phases.done("id lookup");
            // What the call leaves out (URSA-131): a mask over the index's
            // own edges, and the nodes it keeps.
            let left_out = match (&exclude.nodes, &exclude.edges) {
                (None, None) => None,
                (n, e) => {
                    let n = match n {
                        Some(plan) => Some(drain(plan, &[0], &context).await?),
                        None => None,
                    };
                    let e = match e {
                        Some(plan) => Some(drain(plan, &[0, 1], &context).await?),
                        None => None,
                    };
                    let masked = super::exclude::Excluding {
                        graph: &shape.edges.graph,
                        excluded: &exclude.excluded,
                        notifier: &notifier,
                        two_sided: two
                            .as_deref()
                            .zip(shape.sides.as_ref())
                            .map(|(two, sides)| (keys.as_ref(), two, sides)),
                    }
                    .masked(&index, n, e)?;
                    phases.done("exclusions");
                    masked
                }
            };
            let call = format!("{} on {}", shape.traversal.name(), shape.edges.graph);
            let (batch, caveats, phases) = crate::run_blocking(move || {
                let edge_columns: Vec<&[f64]> = weights
                    .iter()
                    .flat_map(|w| w.iter().map(|c| c.as_slice()))
                    .collect();
                let batch = traversal::batch_masked(
                    &index.topology,
                    &index.ids,
                    &shape.traversal,
                    &nodes,
                    labels.as_ref(),
                    node_weights.as_deref(),
                    &edge_columns,
                    &|e| index.edge_row(e),
                    &shape.columns,
                    left_out.as_ref(),
                    two.as_ref().map(|two| two.n_source),
                    &mut || phases.done("search"),
                )?;
                let (rows, caveats) = batch;
                // More ids than one batch holds (URSA-45) are read as they
                // are asked for, past this phase.
                let batch = rows.ready(&index)?;
                phases.done("result rows");
                Ok::<_, DataFusionError>((batch, caveats, phases))
            })
            .await
            .map_err(|e| DataFusionError::Execution(format!("a graph kernel failed: {e}")))??;
            phases.say(&notifier, &call);
            // A run that stopped at its max_iter (URSA-132).
            for caveat in caveats {
                notifier.say(NoticeLevel::On, || caveat.to_string());
            }
            Ok::<_, DataFusionError>(batch.stream(batch_size))
        };
        Ok(Box::pin(RecordBatchStreamAdapter::new(
            schema,
            futures::stream::once(run).try_flatten(),
        )))
    }
}

/// `index`, an index of the keys of two vertex tables, as the graph of the
/// two (see [`super::sides`]): kept with the index, so the keys are read for
/// it once.
async fn two_sided(
    index: &Arc<GraphIndex>,
    edges: &Edges,
    sides: &Sides,
    context: &Arc<TaskContext>,
) -> Result<Arc<TwoSided>> {
    if let Some(two) = index.two_sided.get() {
        return Ok(Arc::clone(two));
    }
    let vertices = edges.vertices.as_ref().ok_or_else(|| {
        DataFusionError::Internal("two vertex tables without their keys".to_string())
    })?;
    let rows = drain(&vertices.plan, &[0, 1], context).await?;
    let (keys, graph, sides) = (Arc::clone(index), edges.graph.clone(), sides.clone());
    let two = crate::run_blocking(move || TwoSided::of(&keys, &graph, &sides, rows))
        .await
        .map_err(|e| DataFusionError::Execution(format!("reading two vertex tables: {e}")))??;
    // Another call may have made it meanwhile: the same.
    Ok(Arc::clone(index.two_sided.get_or_init(|| Arc::new(two))))
}

/// The one value `plan` gives; NULL for no row, as of a scalar subquery.
/// `argument` is how messages name it.
async fn one_value(
    argument: &str,
    plan: &Arc<dyn ExecutionPlan>,
    context: &Arc<TaskContext>,
) -> Result<ScalarValue> {
    let batches = drain(plan, &[0], context).await?;
    match batches.iter().map(|b| b[0].len()).sum() {
        0 => Ok(ScalarValue::Null),
        1 => ScalarValue::try_from_array(&batches[0][0], 0),
        rows => Err(DataFusionError::Execution(format!(
            "{argument} must be one value; its query returned {rows} rows"
        ))),
    }
}

/// The ids a node-id input produced, as dense indexes of `index` (`None` for a
/// null or an id not in the graph), cast to the graph's id type first.
///
/// An id that is not a node of the graph (#416): from a literal, an error
/// naming up to three of them and their count; from a subquery (`from_query`),
/// skipped, and a notice says how many were. `induced_edges` skips them
/// always ([`traversal::TraversalSpec::strict_ids`]). A NULL matches no node.
fn node_ids(
    shape: &TraversalShape,
    param: &TraversalParam,
    index: &GraphIndex,
    batches: Vec<ArrayRef>,
    from_query: bool,
    notifier: &Notifier,
) -> Result<Vec<Option<u32>>> {
    let (function, name, graph) = (shape.traversal.name(), param.name, &shape.edges.graph);
    let id_type = index.ids.user_type();
    let options = CastOptions {
        safe: false,
        ..CastOptions::default()
    };
    let arrays = batches
        .iter()
        .map(|b| {
            // No float, boolean or date, and a string must be exactly an
            // integer on a graph with integer ids (#271).
            if let Some(row) = traversal::first_refused_node_id(b, &id_type) {
                let got = sql_text(b, row)
                    .unwrap_or_else(|| format!("a value of type {}", b.data_type()));
                return Err(DataFusionError::Execution(traversal::not_node_ids(
                    function, param, graph, &id_type, &got,
                )));
            }
            cast_with_options(b, &id_type, &options).map_err(|e| {
                let got = first_uncast(b, &id_type).unwrap_or_else(|| {
                    crate::user_message(&DataFusionError::ArrowError(Box::new(e), None))
                });
                DataFusionError::Execution(traversal::not_node_ids(
                    function, param, graph, &id_type, &got,
                ))
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let ids = concat_wide(&arrays, &id_type)?;
    if param.ty == TraversalParamType::Node && ids.len() > 1 {
        return Err(DataFusionError::Execution(format!(
            "{function}({name} =>) must be one node id; its query returned {} rows",
            ids.len()
        )));
    }
    // Two columns are read together, by their rows ([`say_no_rows`]).
    if param.columns() == 1 && ids.null_count() == ids.len() {
        if let Some((one, so)) = shape.traversal.without(param) {
            notifier.say(NoticeLevel::On, || {
                let why = notices::why_none(ids.len(), from_query);
                notices::none_given(function, name, one, why, so)
            });
        }
    }
    let dense = index
        .ids
        .dense_from_array(ids.as_ref())
        .map_err(|e| DataFusionError::Execution(format!("{function}({name} =>): {e}")))?;
    let mut missing: Vec<String> = Vec::new();
    for (row, d) in dense.iter().enumerate() {
        if d.is_none() && ids.is_valid(row) {
            let text = sql_text(&ids, row).unwrap_or_else(|| "?".into());
            if !missing.contains(&text) {
                missing.push(text);
            }
        }
    }
    if missing.is_empty() {
        return Ok(dense);
    }
    // Any id will do, but not when none is a node.
    if !shape.traversal.spec().strict_ids {
        if dense.iter().all(Option::is_none) {
            notifier.say(NoticeLevel::On, || {
                none_is_a_node(function, name, graph, missing.len())
            });
        }
        return Ok(dense);
    }
    if from_query {
        notifier.say(NoticeLevel::On, || {
            skipped_ids(function, name, graph, missing.len())
        });
        return Ok(dense);
    }
    Err(DataFusionError::Execution(not_nodes(
        function, name, graph, &missing,
    )))
}

/// Says that a query of two columns gave the call nothing: no row, or none
/// without a NULL (`node_similarity`'s pairs, `community_stats`' communities).
fn say_no_rows(
    shape: &TraversalShape,
    param: &TraversalParam,
    batches: &[Vec<ArrayRef>],
    notifier: &Notifier,
) {
    let Some((one, so)) = shape.traversal.without(param) else {
        return;
    };
    let nulls = |c: &ArrayRef| c.logical_nulls();
    let whole = |b: &Vec<ArrayRef>| {
        let nulls = NullBuffer::union(nulls(&b[0]).as_ref(), nulls(&b[1]).as_ref());
        b[0].len() - nulls.map_or(0, |n| n.null_count())
    };
    if batches.iter().any(|b| whole(b) > 0) {
        return;
    }
    let why = match batches.iter().map(|b| b[0].len()).sum() {
        0 => notices::why_none(0, true),
        _ => "each row of its query has a NULL",
    };
    notifier.say(NoticeLevel::On, || {
        notices::none_given(shape.traversal.name(), param.name, one, why, so)
    });
}

/// The notice for a set of nodes that may name anything, whose `n` ids name
/// no node.
fn none_is_a_node(function: &str, name: &str, graph: &str, n: usize) -> String {
    let ids = match n {
        1 => "the id given is not a node".to_string(),
        n => format!("none of the {n} ids given is a node"),
    };
    format!("{function}({name} =>): {ids} of graph '{graph}', so the set is empty")
}

/// The notice for `n` ids of a query that are not nodes.
pub(super) fn skipped_ids(function: &str, name: &str, graph: &str, n: usize) -> String {
    let ids = match n {
        1 => "1 id from the query that is not a node".to_string(),
        n => format!("{n} ids from the query that are not nodes"),
    };
    format!("{function}({name} =>): skipped {ids} of graph '{graph}'")
}

/// "hop(seeds =>): 99 is not a node of graph 'pg'", or for several, the first
/// three and the count: "hop(seeds =>): 5 ids are not nodes of graph 'pg':
/// 97, 98, 99 and 2 more".
pub(super) fn not_nodes(function: &str, name: &str, graph: &str, missing: &[String]) -> String {
    // A key of several columns is shown as its values, not as its text.
    let missing: Vec<String> = missing
        .iter()
        .map(|id| super::composite::shown_id(id))
        .collect();
    match missing.as_slice() {
        [one] => format!("{function}({name} =>): {one} is not a node of graph '{graph}'"),
        _ => {
            let shown = missing[..missing.len().min(3)].join(", ");
            let more = match missing.len() {
                n if n > 3 => format!(" and {} more", n - 3),
                _ => String::new(),
            };
            format!(
                "{function}({name} =>): {} ids are not nodes of graph '{graph}': {shown}{more}",
                missing.len()
            )
        }
    }
}

/// The first value of `values` that does not cast to `id_type`, as SQL writes
/// it (`'Valjean'`, `2.5`), for a message.
pub(super) fn first_uncast(values: &ArrayRef, id_type: &DataType) -> Option<String> {
    let lenient = cast(values, id_type).ok()?;
    let row = (0..values.len()).find(|&i| values.is_valid(i) && lenient.is_null(i))?;
    sql_text(values, row)
}

/// Row `row` of `values` as SQL writes it (`'Valjean'`, `2.5`).
pub(super) fn sql_text(values: &ArrayRef, row: usize) -> Option<String> {
    let mut value = ScalarValue::try_from_array(values, row).ok()?;
    while let ScalarValue::Dictionary(_, inner) = value {
        value = *inner;
    }
    Some(match value.try_as_str() {
        Some(Some(s)) => format!("'{}'", s.replace('\'', "''")),
        _ => value.to_string(),
    })
}

/// Leaves the edge and vertex inputs of a path search over a held index out
/// of its children, so `EXPLAIN` does not draw inputs that do not run
/// (#384, N48). It runs last, once every other rule has optimized them: they
/// still build the index should the session no longer hold it when the node
/// runs.
#[derive(Debug)]
pub struct CollapseHeldInputs;

impl PhysicalOptimizerRule for CollapseHeldInputs {
    fn optimize(
        &self,
        plan: Arc<dyn ExecutionPlan>,
        _config: &ConfigOptions,
    ) -> Result<Arc<dyn ExecutionPlan>> {
        plan.transform_up(|node| {
            if let Some(exec) = path_search_of(&node) {
                if exec.held.is_some() && !exec.collapsed {
                    let collapsed: Arc<dyn ExecutionPlan> = Arc::new(exec.collapse());
                    return Ok(Transformed::yes(
                        match node.downcast_ref::<WalkCountExec>() {
                            Some(count) => Arc::new(count.with_search(collapsed)),
                            None => collapsed,
                        },
                    ));
                }
            } else if let Some(exec) = node.downcast_ref::<PatternExpandExec>() {
                let root = exec.root();
                if root.held.is_some() && !root.collapsed {
                    return Ok(Transformed::yes(
                        Arc::new(exec.with_root(root.collapse())) as _
                    ));
                }
            }
            Ok(Transformed::no(node))
        })
        .map(|t| t.data)
    }

    fn name(&self) -> &str {
        "collapse_held_inputs"
    }

    fn schema_check(&self) -> bool {
        true
    }
}

/// The path search `node` is, or whose walks it counts: its children are the
/// search's.
fn path_search_of(node: &Arc<dyn ExecutionPlan>) -> Option<&PathSearchExec> {
    node.downcast_ref::<PathSearchExec>().or_else(|| {
        node.downcast_ref::<WalkCountExec>()
            .map(WalkCountExec::search)
    })
}

/// Keeps a graph node's edge rows in the order the plan produces them, and
/// gives them a fixed order where the plan has none.
///
/// DataFusion's `EnforceDistribution` puts a round-robin repartition under an
/// operator that benefits from parallel input, such as the `FilterExec` of a
/// view with a `WHERE` (a subgraph) or the `ProjectionExec` that computes a
/// weight expression. Draining its partitions in order would then read the
/// batches out of file order, changing dense ids (and so labels and float
/// summation order) from what the file's order gives. This rule
/// runs after the default rules and removes every round-robin repartition
/// below a graph node: a round-robin repartition only adds parallelism, so
/// removing it never changes a result.
///
/// What remains may still not preserve order: a join, an aggregate, a hash
/// repartition, a merge of partitions or a `UNION` produces its rows in an
/// order that can change between runs and thread counts (#263). Over such a
/// plan, the rule sorts the edge rows by `(source, destination)`, and a
/// weighted node's rows by their weights after that, so that rows that tie
/// are identical in every column the node reads. A traversal's node-id
/// inputs over such a plan are sorted by value, and so are a graph's vertex
/// keys, which set the order of its nodes. Order-preserving plans
/// (scans, views over files, filters, projections) are left as they are,
/// in file order. The sort is a `SortExec` under the node, so `EXPLAIN`
/// shows it.
#[derive(Debug)]
pub struct KeepEdgeOrder;

impl PhysicalOptimizerRule for KeepEdgeOrder {
    fn optimize(
        &self,
        plan: Arc<dyn ExecutionPlan>,
        _config: &ConfigOptions,
    ) -> Result<Arc<dyn ExecutionPlan>> {
        plan.transform_up(|node| {
            // The columns each child is sorted by, if its order is not fixed.
            let keys: Vec<Vec<usize>> =
                if let Some(exec) = node.downcast_ref::<GraphAlgorithmExec>() {
                    let mut keys = vec![endpoint_keys(exec.shape.edges.endpoints)];
                    keys.extend(exec.weighted.as_ref().map(weighted_keys));
                    keys.extend(exec.shape.edges.vertices.as_ref().map(|_| vec![0]));
                    // A neighbour aggregation's values give one value per
                    // node whatever their order: no sort.
                    keys.extend(exec.values.as_ref().map(|_| vec![]));
                    // The nodes and edges to exclude are sets.
                    keys.extend(exec.exclude.plans().map(|_| vec![]));
                    keys
                } else if let Some(exec) = node.downcast_ref::<GraphTraversalExec>() {
                    let mut keys = vec![endpoint_keys(exec.shape.edges.endpoints)];
                    keys.extend(exec.weighted.as_ref().map(weighted_keys));
                    // Two vertex tables' keys: one table, then the other.
                    let two = exec.shape.sides.is_some();
                    let vertices = exec.shape.edges.vertices.as_ref();
                    keys.extend(vertices.map(|v| match two {
                        true if one_after_another(&v.plan) => vec![],
                        true => vec![1, 0],
                        false => vec![0],
                    }));
                    let params = exec.shape.traversal.spec().node_params().zip(&exec.nodes);
                    keys.extend(params.map(|(p, n)| {
                        let columns = n.schema().fields().len();
                        (0..p.columns_given(columns)).collect()
                    }));
                    // One value each.
                    keys.extend(exec.constants.iter().map(|_| vec![]));
                    keys.extend(exec.exclude.plans().map(|_| vec![]));
                    keys
                } else if let Some(exec) = node.downcast_ref::<super::edge_rows::EdgeRowsExec>() {
                    // An edge table's rows, numbered as the index numbers them.
                    vec![endpoint_keys(exec.endpoints)]
                } else if let Some(exec) = node.downcast_ref::<TriangleExec>() {
                    exec.input_keys()
                } else if let Some(exec) = path_search_of(&node) {
                    if exec.collapsed {
                        return Ok(Transformed::no(node)); // its inputs are done
                    }
                    let mut keys = vec![endpoint_keys(exec.shape.edges.endpoints)];
                    keys.extend(exec.shape.edges.vertices.as_ref().map(|_| vec![0]));
                    keys.extend(exec.shape.filter.as_ref().map(|f| weighted_keys(&f.edges)));
                    keys.push(vec![0]);
                    // The targets are a set: their order does not matter.
                    keys.extend(exec.targets.as_ref().map(|_| vec![]));
                    keys
                } else {
                    return Ok(Transformed::no(node));
                };
            let children = node
                .children()
                .into_iter()
                .zip(keys)
                .map(|(child, keys)| {
                    let child = without_round_robin(Arc::clone(child))?;
                    if preserves_order(&child) {
                        Ok(child)
                    } else {
                        sorted(child, &keys)
                    }
                })
                .collect::<Result<Vec<_>>>()?;
            Ok(Transformed::yes(replace_children_if_necessary(
                Arc::clone(&node),
                children,
            )?))
        })
        .map(|t| t.data)
    }

    fn name(&self) -> &str {
        "keep_edge_order"
    }

    fn schema_check(&self) -> bool {
        true
    }
}

/// `plan` with its round-robin repartitions removed.
pub(super) fn without_round_robin(plan: Arc<dyn ExecutionPlan>) -> Result<Arc<dyn ExecutionPlan>> {
    plan.transform_up(|node| {
        if let Some(repartition) = node.downcast_ref::<RepartitionExec>() {
            if matches!(repartition.partitioning(), Partitioning::RoundRobinBatch(_)) {
                return Ok(Transformed::yes(Arc::clone(repartition.input())));
            }
        }
        Ok(Transformed::no(node))
    })
    .map(|t| t.data)
}

/// Whether `plan` is a union that gives the rows of each of its inputs in
/// turn, each in an order of its own that [`preserves_order`]: a union's
/// partitions are its first input's, then its second's.
fn one_after_another(plan: &Arc<dyn ExecutionPlan>) -> bool {
    without_round_robin(Arc::clone(plan)).is_ok_and(|plan| {
        plan.downcast_ref::<UnionExec>()
            .is_some_and(|union| union.children().into_iter().all(preserves_order))
    })
}

/// The sort key of an edge input: its source, then its destination.
fn endpoint_keys((source, destination): (usize, usize)) -> Vec<usize> {
    vec![source, destination]
}

/// The sort key of a weighted edge input: its endpoints, then every weight,
/// so rows that tie are the same in every column the node reads.
fn weighted_keys(weighted: &WeightedInput) -> Vec<usize> {
    let mut keys = endpoint_keys((weighted.source, weighted.destination));
    keys.extend(&weighted.weights);
    keys
}

/// Whether reading `plan`'s partitions in order gives its rows in an order
/// that does not depend on the run or the thread count: true unless it has
/// a join, an aggregate, a repartition, a merge of partitions or a union. A
/// nested graph node emits its rows in a fixed order, whatever its inputs.
pub(super) fn preserves_order(plan: &Arc<dyn ExecutionPlan>) -> bool {
    let mut preserves = true;
    let _ = plan.apply(|node| {
        if node.downcast_ref::<GraphAlgorithmExec>().is_some()
            || node.downcast_ref::<GraphTraversalExec>().is_some()
            || node.downcast_ref::<PathSearchExec>().is_some()
            || node.downcast_ref::<PatternExpandExec>().is_some()
        {
            return Ok(TreeNodeRecursion::Jump);
        }
        let reorders = node
            .downcast_ref::<PartitionRowsExec>()
            .is_some_and(|rows| !rows.ordered())
            || node.downcast_ref::<RepartitionExec>().is_some()
            || node.downcast_ref::<CoalescePartitionsExec>().is_some()
            || node.downcast_ref::<AggregateExec>().is_some()
            || node.downcast_ref::<UnionExec>().is_some()
            || node.downcast_ref::<InterleaveExec>().is_some()
            // Its partitions share the matches by node, whatever their number.
            || node.downcast_ref::<TriangleExec>().is_some()
            || node.name().contains("Join");
        if reorders {
            preserves = false;
            return Ok(TreeNodeRecursion::Stop);
        }
        Ok(TreeNodeRecursion::Continue)
    });
    preserves
}

/// `plan`'s rows sorted by the columns `keys`, ascending with nulls last,
/// as one partition: each partition is sorted, then they are merged.
fn sorted(plan: Arc<dyn ExecutionPlan>, keys: &[usize]) -> Result<Arc<dyn ExecutionPlan>> {
    let schema = plan.schema();
    let exprs = keys.iter().map(|&i| {
        PhysicalSortExpr::new(
            Arc::new(Column::new(schema.field(i).name(), i)) as Arc<dyn PhysicalExpr>,
            SortOptions {
                descending: false,
                nulls_first: false,
            },
        )
    });
    let Some(ordering) = LexOrdering::new(exprs) else {
        return Ok(plan);
    };
    let partitions = plan.output_partitioning().partition_count();
    let sort =
        Arc::new(SortExec::new(ordering.clone(), plan).with_preserve_partitioning(partitions > 1));
    Ok(if partitions > 1 {
        Arc::new(SortPreservingMergeExec::new(ordering, sort))
    } else {
        sort
    })
}

/// The index cache key for the edges `input` reads, if they can be cached:
/// with a vertex table, the keys' plan and files too, so a change to the
/// vertex table builds the index afresh.
pub(super) async fn index_key(
    shape: &Edges,
    input: &Arc<dyn ExecutionPlan>,
    context: &TaskContext,
) -> Result<Option<(String, Vec<FileIdentity>)>> {
    let Some(edges) = &shape.fingerprint else {
        return Ok(None);
    };
    let mut files = file_identities(input, context).await?;
    let fingerprint = match &shape.vertices {
        None => edges.clone(),
        Some(VertexInput {
            fingerprint: None, ..
        }) => return Ok(None),
        Some(VertexInput {
            plan,
            fingerprint: Some(vertices),
            unique,
        }) => {
            files.extend(file_identities(plan, context).await?);
            files.sort();
            files.dedup();
            // An index whose build refused a key that repeats or is NULL
            // (#411) says so in its key: one stored before builds checked
            // has another key and is built afresh, and a stored index with
            // this key shows its vertex table's keys are one row each
            // (see `vertex_keys`).
            match unique {
                Some(_) => format!("{edges}{}{vertices}", super::vertex_keys::UNIQUE_KEYS),
                None => format!("{edges}\n-- vertex keys --\n{vertices}"),
            }
        }
    };
    // A compressed index (#173) is another index of the same rows: cached
    // and stored under a key of its own.
    let fingerprint = match crate::options::index_layout(context.session_config()) {
        IndexLayout::Plain => fingerprint,
        IndexLayout::Compressed => format!("{fingerprint}{COMPRESSED_KEY}"),
    };
    // So is one built with its nodes in first-seen order
    // (`ursa.relabel = false`), so the two orders never mix.
    let fingerprint = match crate::options::relabel(context.session_config()) {
        true => fingerprint,
        false => format!("{fingerprint}{AS_GIVEN_KEY}"),
    };
    Ok(Some((fingerprint, files)))
}

/// What a compressed index's key adds to the edge plan's fingerprint (#173).
const COMPRESSED_KEY: &str = "\n-- index layout: compressed --";

/// What an index built without the in-degree relabel (`ursa.relabel =
/// false`) adds to its key.
const AS_GIVEN_KEY: &str = "\n-- node order: as given --";

/// How a new index is built: its layout (`ursa.index_layout`) and whether
/// its nodes are relabelled by in-degree (`ursa.relabel`).
#[derive(Debug, Clone, Copy)]
struct IndexBuild {
    layout: IndexLayout,
    relabel: bool,
}

impl IndexBuild {
    /// The default: the plain layout, relabelled.
    #[cfg(test)]
    const PLAIN: Self = Self {
        layout: IndexLayout::Plain,
        relabel: true,
    };

    /// The session's.
    fn of(config: &datafusion::prelude::SessionConfig) -> Self {
        Self {
            layout: crate::options::index_layout(config),
            relabel: crate::options::relabel(config),
        }
    }
}

/// The index of the graph the first algorithm in `plan` runs over, as the
/// algorithm itself would find it: the session's cached one, or built (and
/// cached) from the plan's edge input. `None` if `plan` runs no algorithm.
///
/// For a caller that reads the topology and not a kernel's answer: the
/// graph view draws a property graph from it (`super::view`, #525).
pub(crate) async fn index_under(
    plan: &Arc<dyn ExecutionPlan>,
    context: &Arc<TaskContext>,
) -> Result<Option<Arc<GraphIndex>>> {
    let mut found = None;
    plan.apply(|node| {
        Ok(match node.downcast_ref::<GraphAlgorithmExec>() {
            Some(exec) => {
                found = Some((exec.shape.edges.clone(), Arc::clone(&exec.input)));
                TreeNodeRecursion::Stop
            }
            None => TreeNodeRecursion::Continue,
        })
    })?;
    match found {
        Some((edges, input)) => {
            let (index, _) = verified_index(&edges, input, None, context).await?;
            Ok(Some(index))
        }
        None => Ok(None),
    }
}

/// The index, cached or built from the endpoint-only input.
pub(super) async fn unweighted_index(
    shape: &Edges,
    input: Arc<dyn ExecutionPlan>,
    context: &Arc<TaskContext>,
) -> Result<Arc<GraphIndex>> {
    let build = {
        let (shape, input, context) = (shape.clone(), Arc::clone(&input), Arc::clone(context));
        async move {
            let mut no_weights = WeightReader::new(&[], 0);
            build_streamed(&shape, &input, shape.endpoints, &context, &mut no_weights).await
        }
    };
    match context.session_config().get_extension::<IndexCache>() {
        Some(cache) => {
            let key = index_key(shape, &input, context).await?;
            cache
                .get_or_build_for(
                    context.session_config(),
                    key,
                    &build_info(shape, &input),
                    build.boxed(),
                )
                .await
        }
        None => build.await.map(Arc::new),
    }
}

/// The index a path search runs on, that of every edge of its edge table,
/// and the edges its condition keeps, if it has one.
///
/// The edges kept are held on the index, under a key of the condition's own
/// (the plan that evaluates it and the files it reads): the same condition
/// again reads no edges, and no other query mistakes them for the graph. They
/// are not stored in a database; there the condition is read again by each
/// process, over the stored index.
pub(super) async fn searched_index(
    shape: &PathShape,
    input: Arc<dyn ExecutionPlan>,
    context: &Arc<TaskContext>,
) -> Result<(Arc<GraphIndex>, Option<Arc<KeptEdges>>)> {
    let Some(filter) = &shape.filter else {
        let index = unweighted_index(&shape.edges, input, context).await?;
        return Ok((index, None));
    };
    let key = match &filter.edges.fingerprint {
        Some(f) => Some(format!(
            "{f}\n{:?}\n{}",
            file_identities(&filter.edges.plan, context).await?,
            filter.written
        )),
        None => None,
    };
    if let (Some(cache), Some(key)) = (context.session_config().get_extension::<IndexCache>(), &key)
    {
        if let Some(index_key) = index_key(&shape.edges, &input, context).await? {
            if let Some(index) = cache.get(&index_key) {
                if let Some(kept) = index.kept_edges(key) {
                    return Ok((index, Some(kept)));
                }
            }
        }
    }
    // Read as a weight is, so it lines up with the index's edges, but not
    // kept or stored as one.
    let weighted = WeightedInput {
        fingerprint: None,
        ..filter.edges.clone()
    };
    let (index, weights) = weighted_index(&shape.edges, input, weighted, context).await?;
    let keep: Vec<bool> = weights[0].iter().map(|&w| w != 0.0).collect();
    let kept = KeptEdges::new(EdgeMask::from_bools(&keep));
    let kept = Arc::new(match shape.search.selector {
        super::pattern::Selector::Cheapest => kept.with_costs(Arc::clone(&weights[0])),
        _ => kept,
    });
    if let Some(key) = key {
        index.keep_edges(key, Arc::clone(&kept));
    }
    Ok((index, Some(kept)))
}

/// The index and the weight columns, for a node that reads weights (see the
/// module docs).
async fn weighted_index(
    shape: &Edges,
    input: Arc<dyn ExecutionPlan>,
    weighted: WeightedInput,
    context: &Arc<TaskContext>,
) -> Result<(Arc<GraphIndex>, Weights)> {
    let cache = context.session_config().get_extension::<IndexCache>();
    let key = match &cache {
        Some(_) => index_key(shape, &input, context).await?,
        None => None,
    };
    let weights_key = match &weighted.fingerprint {
        Some(f) => Some(format!(
            "{}\n{:?}",
            portable_in(f, context.session_config()),
            file_identities(&weighted.plan, context).await?
        )),
        None => None,
    };
    let n_weights = weighted.weights.len();
    // Weights already evaluated over the cached index's rows: nothing to read.
    if let (Some(cache), Some(key), Some(weights_key)) = (&cache, &key, &weights_key) {
        if let Some(index) = cache.get(key) {
            if let Some(weights) = known_weights(&index, weights_key, n_weights).await {
                return Ok((index, weights));
            }
        }
    }

    let (index, weights, shared) = match &cache {
        Some(cache) => {
            // Weights read by this node's own build, if the cache ran it.
            let slot = Arc::new(Mutex::new(None));
            let build = {
                let (shape, weighted) = (shape.clone(), weighted.clone());
                let (context, slot) = (Arc::clone(context), Arc::clone(&slot));
                async move {
                    let (index, weights) = build_weighted(&shape, &weighted, &context).await?;
                    *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(weights);
                    Ok(index)
                }
            };
            let index = cache
                .get_or_build_for(
                    context.session_config(),
                    key,
                    &build_info(shape, &weighted.plan),
                    build.boxed(),
                )
                .await?;
            let built_here = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
            // A stored index may have these weights stored with it.
            if built_here.is_none() {
                if let Some(weights_key) = &weights_key {
                    if let Some(weights) = known_weights(&index, weights_key, n_weights).await {
                        return Ok((index, weights));
                    }
                }
            }
            match built_here {
                Some(weights) => (index, weights, true),
                None => {
                    let mut weights = WeightReader::of(&weighted, index.topology.n_edges());
                    if read_aligned(&index, &weighted, shape, context, &mut weights).await? {
                        (index, weights, true)
                    } else {
                        // The cached index's rows are in another order: these
                        // weights belong to an index of these rows.
                        cache.record_build();
                        let (private, weights) = build_weighted(shape, &weighted, context).await?;
                        (Arc::new(private), weights, false)
                    }
                }
            }
        }
        None => {
            let (index, weights) = build_weighted(shape, &weighted, context).await?;
            (Arc::new(index), weights, false)
        }
    };

    let weights: Weights = Arc::new(weights.finish()?.into_iter().map(Arc::new).collect());
    if let (true, Some(weights_key)) = (shared, weights_key) {
        index.store_weights(weights_key, Arc::clone(&weights));
    }
    Ok((index, weights))
}

/// The weights `index` holds under `key` (with `n_weights` columns), in
/// memory or stored with it on disk.
async fn known_weights(index: &Arc<GraphIndex>, key: &str, n_weights: usize) -> Option<Weights> {
    if let Some(weights) = index.weights(key) {
        return Some(weights);
    }
    if !index.has_stored_weights(key) {
        return None;
    }
    let (index, key) = (Arc::clone(index), key.to_string());
    // Reading a file is blocking work.
    crate::run_blocking(move || index.stored_weights(&key, n_weights))
        .await
        .ok()
        .flatten()
}

/// Build the index of the weighted rows, reading their weights in the same
/// pass, so they line up by construction.
async fn build_weighted(
    shape: &Edges,
    weighted: &WeightedInput,
    context: &Arc<TaskContext>,
) -> Result<(GraphIndex, WeightReader)> {
    let mut weights = WeightReader::of(weighted, weight_rows_hint(&weighted.plan));
    let endpoints = (weighted.source, weighted.destination);
    let index = build_streamed(shape, &weighted.plan, endpoints, context, &mut weights).await?;
    Ok((index, weights))
}

/// Read the weighted rows once, reading their weights, and say whether
/// their endpoints are the rows `index` was built from, row for row. Stops
/// at the first row that is not.
async fn read_aligned(
    index: &GraphIndex,
    weighted: &WeightedInput,
    shape: &Edges,
    context: &Arc<TaskContext>,
    weights: &mut WeightReader,
) -> Result<bool> {
    let id_type = &shape.id_type;
    let mut rows = RowCheck::new(index);
    // The scan cut into small units, as a build reads it (URSA-70, see
    // [`in_units`]): the same rows in the same order, decoded on every core
    // rather than about a partition at a time.
    let plan = match cfg!(target_arch = "wasm32") {
        true => Arc::clone(&weighted.plan),
        false => in_units(
            &weighted.plan,
            context.session_config().options(),
            UNIT_BYTES,
        ),
    };
    let mut batches = InOrder::new(&plan, context);
    let mut freed = FreedMemory::default();
    while let Some(batch) = batches.next().await {
        let mut batch = batch?;
        let mut src = cast(batch.column(weighted.source), id_type)?;
        let mut dst = cast(batch.column(weighted.destination), id_type)?;
        // The index holds only the edges between its nodes (keys of a
        // vertex table, and never a NULL end, #336): skip the others, as
        // the build did. A build that dropped none kept every row, so then
        // there is nothing to look up: a row that is not between nodes now
        // fails the check below as any other changed row does.
        if index.n_dropped() > 0 {
            let keep = between_nodes(index, &src, &dst)?;
            if keep.true_count() < keep.len() {
                batch = filter_record_batch(&batch, &keep)?;
                src = filter(&src, &keep)?;
                dst = filter(&dst, &keep)?;
            }
        }
        if batch.num_rows() == 0 {
            continue;
        }
        if !rows.check(&src, &dst)? {
            return Ok(false);
        }
        weights.push(&batch);
        let read = batch.num_rows();
        drop((batch, src, dst));
        freed.read(read);
    }
    freed.done();
    Ok(rows.complete())
}

/// Which edges `src` -> `dst` (of the index's id type) join two nodes of
/// `index`.
fn between_nodes(index: &GraphIndex, src: &ArrayRef, dst: &ArrayRef) -> Result<BooleanArray> {
    let lookup = |a: &ArrayRef| {
        index
            .ids
            .dense_from_array(a.as_ref())
            .map_err(|e| DataFusionError::Execution(e.to_string()))
    };
    let (s, d) = (lookup(src)?, lookup(dst)?);
    Ok(s.iter()
        .zip(&d)
        .map(|(s, d)| Some(s.is_some() && d.is_some()))
        .collect())
}

/// The weight columns of a weighted node's rows, evaluated a batch at a
/// time as the rows are read. The first bad weight is reported once every
/// row has been read, after any error in building the index from those
/// rows, as when the weights were evaluated after the build.
pub(super) struct WeightReader {
    columns: Vec<usize>,
    kind: EdgeValues,
    values: Vec<Vec<f64>>,
    error: Option<DataFusionError>,
}

impl WeightReader {
    /// A reader of the columns `columns`, sized for `rows` rows.
    pub(super) fn new(columns: &[usize], rows: usize) -> Self {
        Self {
            columns: columns.to_vec(),
            kind: EdgeValues::Weights,
            values: columns.iter().map(|_| Vec::with_capacity(rows)).collect(),
            error: None,
        }
    }

    /// A reader of `weighted`'s columns, of what they hold.
    fn of(weighted: &WeightedInput, rows: usize) -> Self {
        Self {
            kind: weighted.values,
            ..Self::new(&weighted.weights, rows)
        }
    }

    pub(super) fn push(&mut self, batch: &RecordBatch) {
        if self.error.is_some() {
            return;
        }
        let extend = match self.kind {
            EdgeValues::Weights => extend_weights,
            EdgeValues::Times => times::extend_ticks,
        };
        for (&c, values) in self.columns.iter().zip(&mut self.values) {
            if let Err(e) = extend(batch.column(c), values) {
                self.error = Some(e);
                return;
            }
        }
    }

    /// Keep only the rows `kept` marks, one bit per row read.
    fn keep(&mut self, kept: &BooleanBuffer) {
        for values in &mut self.values {
            let mut bits = kept.iter();
            values.retain(|_| bits.next().unwrap_or(false));
        }
    }

    /// One `f64` per row read, per column, or the first bad weight.
    pub(super) fn finish(self) -> Result<Vec<Vec<f64>>> {
        match self.error {
            Some(e) => Err(e),
            None => Ok(self.values),
        }
    }
}

/// Every batch of `input`, partition by partition in order (decoded in
/// parallel, see [`InOrder`]), as the columns
/// `columns` of each non-empty batch.
pub(super) async fn drain(
    input: &Arc<dyn ExecutionPlan>,
    columns: &[usize],
    context: &Arc<TaskContext>,
) -> Result<Vec<Vec<ArrayRef>>> {
    let mut out = Vec::new();
    let mut batches = InOrder::new(input, context);
    while let Some(batch) = batches.next().await {
        let batch = batch?;
        if batch.num_rows() == 0 {
            continue;
        }
        out.push(
            columns
                .iter()
                .map(|&c| Arc::clone(batch.column(c)))
                .collect(),
        );
    }
    Ok(out)
}

/// Rows the index build interns at a time. A scan's batches are 8,192 rows,
/// and `EdgeInterner` resolves known ids in parallel only in larger chunks,
/// so the build gathers batches up to this many rows first. A chunk is
/// 2 MiB of `Int64` endpoints.
const INTERN_ROWS: usize = 1 << 17;

/// Endpoint chunks gathered up to [`INTERN_ROWS`] rows, in row order.
/// String endpoints are `Utf8View` ([`endpoint_column`]): joining them
/// copies their 16-byte views and shares the batches' string bytes, so an id
/// is not copied on its way to the interner (URSA-70).
#[derive(Default)]
struct Gather {
    src: Vec<ArrayRef>,
    dst: Vec<ArrayRef>,
    rows: usize,
}

impl Gather {
    /// Add a chunk; once [`INTERN_ROWS`] rows are gathered, take them.
    fn push(&mut self, src: ArrayRef, dst: ArrayRef) -> Result<Option<(ArrayRef, ArrayRef)>> {
        self.rows += src.len();
        self.src.push(src);
        self.dst.push(dst);
        if self.rows >= INTERN_ROWS {
            self.take()
        } else {
            Ok(None)
        }
    }

    /// The rows gathered so far, as one chunk, if there are any.
    fn take(&mut self) -> Result<Option<(ArrayRef, ArrayRef)>> {
        self.rows = 0;
        let (src, dst) = (std::mem::take(&mut self.src), std::mem::take(&mut self.dst));
        Ok(match src.len() {
            0 => None,
            1 => src.into_iter().zip(dst).next(),
            _ => {
                let join = |arrays: &[ArrayRef]| {
                    let refs: Vec<&dyn Array> = arrays.iter().map(|a| a.as_ref()).collect();
                    concat(&refs)
                };
                Some((join(&src)?, join(&dst)?))
            }
        })
    }
}

/// The index of everything `interner` was given; an empty graph of
/// `id_type` ids if it was given no node and no edge.
fn finish_index(
    mut interner: EdgeInterner,
    id_type: &DataType,
    notifier: &Notifier,
    build: IndexBuild,
) -> GraphIndex {
    let (n_dropped, kept) = (interner.n_dropped(), interner.kept_rows());
    let (ids, source, destination) = interner.finish();
    if ids.is_empty() {
        let (topology, ids) = ursa_io::topology::empty_topology(id_type);
        return GraphIndex::new(topology, ids).with_dropped(n_dropped, kept);
    }
    let (topology, ids) = relabelled(ids, source, destination, notifier, build);
    GraphIndex::new(Arc::new(topology), Arc::new(ids)).with_dropped(n_dropped, kept)
}

/// Where an index keeps its edges' rows (#170): an index of
/// [`RELABEL_MIN_EDGES`] edges or more writes each row's source to an
/// anonymous temporary file (4 B an edge, in the system's temporary
/// directory, `TMPDIR`), and builds its edge ids from it only when a query
/// reads them (a weight, a mask, an edge's row); a query that reads none never
/// holds them, 4 B an edge in each direction. The file is unlinked as soon as
/// it is created, so it goes with the index, or with the process.
///
/// A smaller index, a platform without one, or a file that cannot be written
/// (no temporary directory, or no room in it: a full disk fails the write,
/// and what was written is freed at once) builds the ids with the index, as
/// before #170: the query goes on, with a notice for a failed write. Rows
/// already in source order need neither: their ids are the identity.
///
/// In the plain layout each row's target is written too (another 4 B an
/// edge), so the in-adjacency, when a query asks for it, is one counting
/// sort over the two files rather than a gather through the out-adjacency
/// (URSA-73).
fn spill(sources: &[u32], notifier: &Notifier) -> Option<Arc<dyn RowSource>> {
    #[cfg(all(unix, not(target_arch = "wasm32")))]
    if sources.len() >= RELABEL_MIN_EDGES {
        return spill_in(&std::env::temp_dir(), sources, notifier);
    }
    let _ = (sources, notifier);
    None
}

/// [`spill`], into the directory `dir`.
#[cfg(all(unix, not(target_arch = "wasm32")))]
fn spill_in(
    dir: &std::path::Path,
    sources: &[u32],
    notifier: &Notifier,
) -> Option<Arc<dyn RowSource>> {
    match ursa_core::topology::SpilledRows::write_in(dir, sources) {
        Ok(rows) => Some(Arc::new(rows)),
        Err(e) => {
            notifier.say(NoticeLevel::On, || {
                format!(
                    "could not write the index's edge rows to {} ({e}); \
                     its edge ids are kept in memory ({})",
                    dir.display(),
                    crate::notices::size(4 * sources.len() as u64)
                )
            });
            None
        }
    }
}

/// Now, if the build's phases are said (`ursa.notices = 'all'`): the clock is
/// not read otherwise, and never in the browser, whose build is silent.
fn phase_clock(notifier: &Notifier) -> Option<Instant> {
    (notifier.level() >= NoticeLevel::All).then(Instant::now)
}

/// The fewest edges an index relabels its nodes for (#172): a smaller graph's
/// arrays fit in cache in any order, so it keeps its first-seen numbering.
const RELABEL_MIN_EDGES: usize = 1 << 16;

/// The topology of the edges `source -> destination` (dense ids of `ids`),
/// its nodes relabelled for locality (#172) when it has
/// [`RELABEL_MIN_EDGES`] edges or more (unless `ursa.relabel = false`), and
/// `ids` renumbered with them.
///
/// In the compressed layout (`ursa.index_layout`, #173), the topology is
/// then compressed, and its edge ids follow its sorted segments. They are
/// built when first read, as the plain layout's are, from the rows' sources
/// and targets: the targets are spilled too, before the build renames them.
fn relabelled(
    ids: IdMap,
    source: Vec<u32>,
    destination: Vec<u32>,
    notifier: &Notifier,
    build: IndexBuild,
) -> (Topology, IdMap) {
    let order = match build.relabel && source.len() >= RELABEL_MIN_EDGES {
        true => NodeOrder::InDegree,
        false => NodeOrder::AsGiven,
    };
    // The nodes are renumbered below, which leaves the table the ids were
    // interned through behind: let it go before the build's peak.
    let ids = match order {
        NodeOrder::InDegree => ids.without_table(),
        NodeOrder::AsGiven => ids,
    };
    // The phases after the last row, said at `ursa.notices = 'all'`
    // (URSA-39). The spill of edge rows happens inside the topology's build.
    let since = |started: Option<Instant>| started.map_or(Duration::ZERO, |s| s.elapsed());
    let mut spilling = Duration::ZERO;
    let mut timed_spill = |rows: &[u32]| {
        let started = phase_clock(notifier);
        let spilled = spill(rows, notifier);
        spilling += since(started);
        spilled
    };
    let started = phase_clock(notifier);
    let targets = match build.layout {
        IndexLayout::Plain => None,
        IndexLayout::Compressed => timed_spill(&destination),
    };
    // In the plain layout, the rows' targets are kept beside their sources,
    // so the in-adjacency is one counting sort over them (URSA-73). The
    // compressed layout transposes its sorted segments instead.
    let keep_targets = matches!(build.layout, IndexLayout::Plain);
    let topology = Topology::build_keeping_rows(
        ids.len(),
        source,
        destination,
        order,
        &mut timed_spill,
        keep_targets,
    );
    let building = since(started);
    let started = phase_clock(notifier);
    let topology = match build.layout {
        IndexLayout::Plain => topology,
        IndexLayout::Compressed => topology.compressed(targets),
    };
    let compressing = since(started);
    let started = phase_clock(notifier);
    let ids = match topology.original_ids() {
        Some(original) => ids.reordered(original),
        None => ids,
    };
    let renumbering = since(started);
    if phase_clock(notifier).is_some() {
        notifier.say(NoticeLevel::All, || {
            let duration = crate::notices::duration;
            let relabel = match order {
                NodeOrder::InDegree => "relabel and adjacency",
                NodeOrder::AsGiven => "adjacency",
            };
            let compressed = match build.layout {
                IndexLayout::Plain => String::new(),
                IndexLayout::Compressed => format!("; compressed in {}", duration(compressing)),
            };
            format!(
                "index build: {relabel} in {} (of it {} writing edge rows to the temporary \
                 directory){compressed}; ids renumbered in {}; the file is written after, in \
                 the background",
                duration(building),
                duration(spilling),
                duration(renumbering)
            )
        });
    }
    (topology, ids)
}

/// The number of rows `plan` will produce, if its statistics say: sizes the
/// interner, as `ursa-io`'s scan sizes it from the Parquet metadata.
fn row_hint(plan: &Arc<dyn ExecutionPlan>) -> usize {
    StatisticsContext::new()
        .compute(plan.as_ref(), &StatisticsArgs::new())
        .ok()
        .and_then(|s| s.num_rows.get_value().copied())
        .unwrap_or(0)
}

/// The rows to size a weighted build's weight columns for: `plan`'s row
/// count when its statistics know it exactly, otherwise at most
/// [`INEXACT_WEIGHT_ROWS`]. An estimate can be the whole file's rows under a
/// filter that keeps a few percent of them, and eight bytes a row of that
/// was a 19 GB reservation for a 96M-edge cut of the 2.4B-edge Bluesky file,
/// which a 16 GB machine refused outright; the columns grow as rows come.
fn weight_rows_hint(plan: &Arc<dyn ExecutionPlan>) -> usize {
    match plan_rows(plan) {
        Some((n, true)) => usize::try_from(n).unwrap_or(usize::MAX),
        Some((n, false)) => usize::try_from(n)
            .unwrap_or(usize::MAX)
            .min(INEXACT_WEIGHT_ROWS),
        None => 0,
    }
}

/// The most rows [`weight_rows_hint`] reserves for on an estimate.
const INEXACT_WEIGHT_ROWS: usize = 1 << 24;

/// What a build over `input` is for, as its notices say: the graph, and how
/// much it reads, as far as `input`'s statistics know (#351). An exact count
/// is the edge rows. A filter the statistics cannot settle (one no file or
/// row-group statistics prune) leaves only a guess at the edges, DataFusion's
/// default selectivity, which can be off a hundredfold either way: then the
/// notice gives the rows the scans read instead, which the statistics do
/// know. Otherwise the estimate is of edge rows.
fn build_info(shape: &Edges, input: &Arc<dyn ExecutionPlan>) -> BuildInfo {
    let rows = plan_rows(input);
    let size = match rows {
        Some((n, true)) => Some(BuildSize::Edges(n, true)),
        _ if filters(input) => scanned_rows(input).map(BuildSize::Reads),
        Some((n, false)) => Some(BuildSize::Edges(n, false)),
        None => None,
    };
    BuildInfo {
        graph: Some(shape.graph.clone()),
        size,
    }
}

/// The rows `plan`'s statistics say it gives, and whether that is exact.
pub(super) fn plan_rows(plan: &Arc<dyn ExecutionPlan>) -> Option<(u64, bool)> {
    StatisticsContext::new()
        .compute(plan.as_ref(), &StatisticsArgs::new())
        .ok()
        .and_then(|s| {
            let exact = s.num_rows.is_exact().unwrap_or(false);
            s.num_rows.get_value().map(|n| (*n as u64, exact))
        })
}

/// Whether `plan` filters rows: a filter node, or a predicate pushed into a
/// file scan.
fn filters(plan: &Arc<dyn ExecutionPlan>) -> bool {
    let mut found = false;
    let _ = plan.apply(|node| {
        let scan_predicate = node
            .downcast_ref::<DataSourceExec>()
            .and_then(|exec| exec.data_source().downcast_ref::<FileScanConfig>())
            .is_some_and(|config| config.file_source().filter().is_some());
        if scan_predicate || node.downcast_ref::<FilterExec>().is_some() {
            found = true;
            return Ok(TreeNodeRecursion::Stop);
        }
        Ok(TreeNodeRecursion::Continue)
    });
    found
}

/// The rows the scans under `plan` read, if every scan's statistics say:
/// the rows of its leaves.
fn scanned_rows(plan: &Arc<dyn ExecutionPlan>) -> Option<u64> {
    let mut total = Some(0u64);
    let _ = plan.apply(|node| {
        if node.children().is_empty() {
            let leaf = plan_rows(node).map(|(n, _)| n);
            total = total.zip(leaf).map(|(a, b)| a + b);
        }
        Ok(TreeNodeRecursion::Continue)
    });
    total.filter(|n| *n > 0)
}

/// What the reader hands an interning thread.
enum Chunk {
    /// Vertex keys, before any edge.
    Nodes(ArrayRef),
    /// Every vertex key has been read: the node set is fixed.
    NodesDone,
    Edges(ArrayRef, ArrayRef),
    /// Every row has been read: build the index. With how long the reader
    /// waited for rows and spent making chunks of them (the browser's build
    /// says nothing of its phases, and does not read them).
    End(#[cfg_attr(target_arch = "wasm32", allow(dead_code))] ReadTimes),
}

/// Where the edges' reader spent its time, for the build's phase notice
/// (timed only at `ursa.notices = 'all'`).
#[derive(Default, Clone, Copy)]
struct ReadTimes {
    /// Waiting for the scan to hand on a decoded batch.
    waiting: Duration,
    /// Making the interner's chunks of the batches.
    preparing: Duration,
}

/// Hand one chunk to `interner`, which takes the keys and then the edges in
/// turn (the browser's build, see [`build_streamed`]); the index once every
/// row has been read.
#[cfg(target_arch = "wasm32")]
fn take_chunk(
    interner: &mut EdgeInterner,
    chunk: Chunk,
    graph: &str,
    id_type: &DataType,
    unique: Option<&KeyNames>,
    build: IndexBuild,
) -> Result<Option<GraphIndex>> {
    match chunk {
        Chunk::Nodes(keys) => interner
            .push_nodes(keys.as_ref())
            .map_err(|e| build_error(graph, e))?,
        Chunk::NodesDone => close_keys(interner, unique, graph, id_type)?,
        Chunk::Edges(src, dst) => interner
            .push(src.as_ref(), dst.as_ref())
            .map_err(|e| build_error(graph, e))?,
        Chunk::End(_) => {
            let interner = std::mem::replace(interner, EdgeInterner::with_capacity(0));
            return Ok(Some(finish_index(
                interner,
                id_type,
                &Notifier::silent(),
                build,
            )));
        }
    }
    Ok(None)
}

/// Send the vertex keys `batches` gives, cast to `id_type`, to `tx`, then
/// [`Chunk::NodesDone`]. Stops without error if the receiver is gone (it
/// stopped on an error of its own).
async fn send_keys(
    mut batches: InOrder,
    id_type: &DataType,
    tx: &tokio::sync::mpsc::Sender<Chunk>,
) -> Result<()> {
    while let Some(batch) = batches.next().await {
        let batch = batch?;
        if batch.num_rows() == 0 {
            continue;
        }
        let keys = endpoint_column(batch.column(0), id_type)?;
        if tx.send(Chunk::Nodes(keys)).await.is_err() {
            return Ok(());
        }
    }
    let _ = tx.send(Chunk::NodesDone).await;
    Ok(())
}

/// Send the endpoints of the edge rows `batches` gives to `tx`, gathered
/// into chunks of [`INTERN_ROWS`] rows, then [`Chunk::End`]; and read each
/// batch's weights into `weights`. Stops without error if the receiver is
/// gone (it stopped on an error of its own).
///
/// String endpoints go to the interner as `Utf8View` without their bytes
/// being copied ([`endpoint_column`]), and a chunk of them is joined by its
/// views alone (URSA-70). The time this reader waits for decoded batches,
/// and spends making chunks of them, goes with [`Chunk::End`], for the
/// build's phase notice.
async fn send_edges(
    mut batches: InOrder,
    shape: &Edges,
    (source, destination): (usize, usize),
    weights: &mut WeightReader,
    tx: &tokio::sync::mpsc::Sender<Chunk>,
    timed: bool,
) -> Result<()> {
    let mut gather = Gather::default();
    let mut read = ReadTimes::default();
    let clock = |on: bool| on.then(Instant::now);
    let since = |started: Option<Instant>| started.map_or(Duration::ZERO, |s| s.elapsed());
    loop {
        let started = clock(timed);
        let Some(batch) = batches.next().await else {
            break;
        };
        read.waiting += since(started);
        let batch = batch?;
        if batch.num_rows() == 0 {
            continue;
        }
        let started = clock(timed);
        let src = endpoint_column(batch.column(source), &shape.id_type)?;
        let dst = endpoint_column(batch.column(destination), &shape.id_type)?;
        weights.push(&batch);
        drop(batch);
        let chunk = gather.push(src, dst)?;
        read.preparing += since(started);
        if let Some((src, dst)) = chunk {
            if tx.send(Chunk::Edges(src, dst)).await.is_err() {
                return Ok(());
            }
        }
    }
    if let Some((src, dst)) = gather.take()? {
        if tx.send(Chunk::Edges(src, dst)).await.is_err() {
            return Ok(());
        }
    }
    let _ = tx.send(Chunk::End(read)).await;
    Ok(())
}

/// An endpoint (or vertex key) column as the interner is given it: a string
/// column as a `Utf8View`, which the interner reads as it is (URSA-70). A
/// scan of Parquet gives `Utf8View` already, and it is passed on; `Utf8`
/// and `LargeUtf8` become views over their own bytes, not a copy of them.
/// Any other column is cast to `id_type`, as before. The interner reads the
/// same strings either way, so the index is the same.
fn endpoint_column(column: &ArrayRef, id_type: &DataType) -> Result<ArrayRef> {
    Ok(match (column.data_type(), id_type) {
        (DataType::Utf8View, DataType::Utf8) => Arc::clone(column),
        (DataType::Utf8 | DataType::LargeUtf8, DataType::Utf8) => {
            cast(column, &DataType::Utf8View)?
        }
        _ => cast(column, id_type)?,
    })
}

/// Intern the vertex keys `rx` brings, on a thread of their own, and once the
/// last is in, hand the interner, its node set fixed, to the edges' thread
/// (`done`; see [`build_streamed`]).
#[cfg(not(target_arch = "wasm32"))]
fn intern_keys(
    mut rx: tokio::sync::mpsc::Receiver<Chunk>,
    done: tokio::sync::oneshot::Sender<EdgeInterner>,
    hint: usize,
    graph: &str,
    id_type: &DataType,
    unique: Option<&KeyNames>,
) -> Result<()> {
    let mut interner = edge_interner(hint);
    while let Some(chunk) = rx.blocking_recv() {
        match chunk {
            Chunk::Nodes(keys) => interner
                .push_nodes(keys.as_ref())
                .map_err(|e| build_error(graph, e))?,
            Chunk::NodesDone => {
                close_keys(&mut interner, unique, graph, id_type)?;
                // The edges' thread is gone only if it stopped on an error.
                let _ = done.send(interner);
                return Ok(());
            }
            Chunk::Edges(..) | Chunk::End(_) => {
                return Err(DataFusionError::Internal(format!(
                    "building graph '{graph}': an edge chunk reached the vertex keys"
                )))
            }
        }
    }
    // The key read stopped before the end: its error is the one reported.
    Ok(())
}

/// The edges' side of a build with a vertex table (see [`build_streamed`]):
/// edges interned provisionally until the node set is fixed, then into it.
#[cfg(not(target_arch = "wasm32"))]
struct EdgeSide {
    /// The interner the edges go into once the node set is fixed; from the
    /// start without a vertex table.
    interner: Option<EdgeInterner>,
    /// The edges interned before then ([`EdgeInterner::provisional`]).
    provisional: Option<EdgeInterner>,
    /// Where the keys' interner comes from, until it has.
    nodes: Option<tokio::sync::oneshot::Receiver<EdgeInterner>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl EdgeSide {
    fn new(nodes: Option<tokio::sync::oneshot::Receiver<EdgeInterner>>, hint: usize) -> Self {
        match nodes {
            None => Self {
                interner: Some(edge_interner(hint)),
                provisional: None,
                nodes: None,
            },
            Some(nodes) => Self {
                interner: None,
                provisional: Some(EdgeInterner::provisional(hint)),
                nodes: Some(nodes),
            },
        }
    }

    /// Take the node set in if it is fixed (waiting for it, with `wait`),
    /// renumbering the edges interned so far into it. `false` if it never
    /// will be: the keys' read or interning stopped on an error.
    fn take_nodes(&mut self, wait: bool) -> std::result::Result<bool, IdError> {
        use tokio::sync::oneshot::error::TryRecvError;
        let Some(mut rx) = self.nodes.take() else {
            return Ok(true);
        };
        let mut nodes = match wait {
            true => match rx.blocking_recv() {
                Ok(nodes) => nodes,
                Err(_) => return Ok(false),
            },
            false => match rx.try_recv() {
                Ok(nodes) => nodes,
                Err(TryRecvError::Empty) => {
                    self.nodes = Some(rx);
                    return Ok(true);
                }
                Err(TryRecvError::Closed) => return Ok(false),
            },
        };
        if let Some(provisional) = self.provisional.take() {
            nodes.adopt(provisional)?;
        }
        self.interner = Some(nodes);
        Ok(true)
    }

    fn push(&mut self, src: &dyn Array, dst: &dyn Array) -> std::result::Result<(), IdError> {
        match (&mut self.interner, &mut self.provisional) {
            (Some(interner), _) => interner.push(src, dst),
            (None, Some(provisional)) => provisional.push(src, dst),
            (None, None) => unreachable!("edges interned before the node set, or into it"),
        }
    }
}

/// Intern the edges `rx` brings, on a thread of their own (see
/// [`build_streamed`]); the index once every row has been read, `None` if a
/// read stopped first (its error is the one reported).
#[cfg(not(target_arch = "wasm32"))]
fn intern_edges(
    mut rx: tokio::sync::mpsc::Receiver<Chunk>,
    nodes: Option<tokio::sync::oneshot::Receiver<EdgeInterner>>,
    hint: usize,
    graph: &str,
    id_type: &DataType,
    notifier: &Notifier,
    build: IndexBuild,
) -> Result<Option<GraphIndex>> {
    let error = |e| build_error(graph, e);
    let mut side = EdgeSide::new(nodes, hint);
    // The build's phases, said at `ursa.notices = 'all'` (URSA-39): this
    // thread's time from the first chunk to the last, and how much of it
    // was interning (the rest is waiting for the scan to bring rows).
    let phases = phase_clock(notifier);
    let mut interning = Duration::ZERO;
    let mut freed = FreedMemory::default();
    while let Some(chunk) = rx.blocking_recv() {
        if !side.take_nodes(false).map_err(error)? {
            return Ok(None);
        }
        match chunk {
            Chunk::Edges(src, dst) => {
                let pushed = phase_clock(notifier);
                side.push(src.as_ref(), dst.as_ref()).map_err(error)?;
                interning += pushed.map_or(Duration::ZERO, |p| p.elapsed());
                let rows = src.len();
                drop((src, dst));
                freed.read(rows);
            }
            Chunk::End(reader) => {
                if !side.take_nodes(true).map_err(error)? {
                    return Ok(None);
                }
                if let Some(started) = phases {
                    let read = started.elapsed();
                    let duration = crate::notices::duration;
                    notifier.say(NoticeLevel::All, || {
                        format!(
                            "index build of {graph}: read and interned the edges in {} \
                             ({} interning, the rest waiting for rows); the reader waited \
                             {} for the scan to decode rows and took {} to gather them",
                            duration(read),
                            duration(interning),
                            duration(reader.waiting),
                            duration(reader.preparing)
                        )
                    });
                }
                let interner = side.interner.take().expect("the node set is taken in");
                freed.done();
                return Ok(Some(finish_index(interner, id_type, notifier, build)));
            }
            Chunk::Nodes(_) | Chunk::NodesDone => {
                return Err(DataFusionError::Internal(format!(
                    "building graph '{graph}': a vertex key chunk reached the edges"
                )))
            }
        }
    }
    Ok(None)
}

/// Build the index of the edge rows `input` produces, interning each chunk
/// as it is read rather than collecting every endpoint array first, so the
/// Arrow input does not accumulate: the build holds the dense endpoints, a
/// chunk or two in flight, and what the partitions decoded ahead of their
/// turn hold, within the session's read-ahead ([`read_ahead`]). The
/// partitions decode in parallel and are interned in partition order
/// ([`InOrder`]), and reading (here) and interning (on a blocking thread)
/// overlap. The rows are interned in the order [`drain`] would collect them,
/// so the index is the one `ursa_io::build_topology_batches` gives over the
/// collected rows. A weighted node's weights are read from the same rows
/// (`weights`), and with a vertex table kept only for the edges kept (see
/// the module docs).
///
/// A vertex table's keys number the nodes, in the order they are read, and
/// an edge between two keys is kept. The keys used to be read and interned
/// first, then the edges; now (#385) both are read and interned at once, on
/// two threads: the keys into their interner, the edges into a provisional
/// one ([`EdgeInterner::provisional`]) until the last key is in. Then the
/// edges interned so far are renumbered into the keys' numbering
/// ([`EdgeInterner::adopt`]), and the rest go straight into it. The index is
/// exactly the one interning the keys first gives, wherever that switch
/// falls. The two reads share the read-ahead: a quarter for the keys, the
/// rest for the edges. In the browser (wasm32), with one thread, the keys
/// are still read first.
async fn build_streamed(
    shape: &Edges,
    input: &Arc<dyn ExecutionPlan>,
    endpoints: (usize, usize),
    context: &Arc<TaskContext>,
    weights: &mut WeightReader,
) -> Result<GraphIndex> {
    let partitions = input.output_partitioning().partition_count();
    let read_ahead = read_ahead(context.session_config(), partitions);
    build_streamed_with(
        shape, input, endpoints, context, weights, read_ahead, UNIT_BYTES,
    )
    .await
}

/// [`build_streamed`], reading the partitions in parallel within
/// `read_ahead` bytes (see [`InOrder`]), the scans cut into units of about
/// `unit` bytes of file ([`in_units`]), or one after another with `None`:
/// the index is the same either way.
async fn build_streamed_with(
    shape: &Edges,
    input: &Arc<dyn ExecutionPlan>,
    endpoints: (usize, usize),
    context: &Arc<TaskContext>,
    weights: &mut WeightReader,
    read_ahead: Option<usize>,
    unit: u64,
) -> Result<GraphIndex> {
    let hint = row_hint(input);
    // Read in parallel, the scans are cut into small units, read a window
    // at a time (URSA-70; see [`in_units`]): the same rows in the same order.
    let units = |plan: &Arc<dyn ExecutionPlan>| match read_ahead {
        Some(_) if cfg!(not(target_arch = "wasm32")) => {
            in_units(plan, context.session_config().options(), unit)
        }
        _ => Arc::clone(plan),
    };
    let input = &units(input);
    let (key_budget, edge_budget) = match (&shape.vertices, read_ahead) {
        (Some(_), Some(bytes)) => (Some(bytes / 4), Some(bytes - bytes / 4)),
        _ => (read_ahead, read_ahead),
    };
    let edges = InOrder::with_budget(input, context, edge_budget);
    // Whether the reader times itself for the build's phase notice: never
    // in the browser, whose build is silent.
    let timed = cfg!(not(target_arch = "wasm32"))
        && Notifier::of(context.session_config()).level() >= NoticeLevel::All;

    // Native: the keys are read on a task of their own and interned on a
    // thread of their own, while the edges are read here and interned on a
    // third (see the docs above). The threads are spawned before the reads
    // start (`run_blocking` would start one only when awaited).
    #[cfg(not(target_arch = "wasm32"))]
    let (read, built) = {
        use datafusion::common::runtime::SpawnedTask;
        let failed = |e: tokio::task::JoinError| {
            DataFusionError::Execution(format!("building graph '{}' failed: {e}", shape.graph))
        };
        let (tx, rx) = tokio::sync::mpsc::channel::<Chunk>(2);
        let mut keys = None;
        let mut nodes = None;
        if let Some(vertices) = &shape.vertices {
            let (keys_tx, keys_rx) = tokio::sync::mpsc::channel::<Chunk>(2);
            let (done_tx, done_rx) = tokio::sync::oneshot::channel();
            nodes = Some(done_rx);
            let (graph, id_type) = (shape.graph.clone(), shape.id_type.clone());
            let unique = vertices.unique.clone();
            let interning = tokio::task::spawn_blocking(move || {
                intern_keys(keys_rx, done_tx, hint, &graph, &id_type, unique.as_ref())
            });
            let batches = InOrder::with_budget(&units(&vertices.plan), context, key_budget);
            let id_type = shape.id_type.clone();
            let reading =
                SpawnedTask::spawn(async move { send_keys(batches, &id_type, &keys_tx).await });
            keys = Some((reading, interning));
        }
        let (graph, id_type) = (shape.graph.clone(), shape.id_type.clone());
        let notifier = Notifier::of(context.session_config());
        let build = IndexBuild::of(context.session_config());
        let interning = tokio::task::spawn_blocking(move || {
            intern_edges(rx, nodes, hint, &graph, &id_type, &notifier, build)
        });
        // The reader owns the sender, so the interner sees the channel close
        // when the reader stops, on an error as at the end.
        let edges_read = send_edges(edges, shape, endpoints, weights, &tx, timed).await;
        drop(tx);
        // A key's error comes first, as when the keys were read first.
        let keys_done = match keys {
            Some((reading, interning)) => {
                let read = reading.join().await.map_err(failed)?;
                let interned = interning.await.map_err(failed)?;
                read.and(interned)
            }
            None => Ok(()),
        };
        let built = interning.await.map_err(failed)?;
        (keys_done.and(edges_read), built)
    };

    // The browser (wasm32) has one thread: the interner is a future polled
    // alongside the reader, taking each chunk as it is sent, the keys first.
    // The channel's bound still keeps at most two chunks in flight, and the
    // chunks arrive in the same order, so the index is the same (#278).
    #[cfg(target_arch = "wasm32")]
    let (read, built) = {
        let (tx, mut rx) = tokio::sync::mpsc::channel::<Chunk>(2);
        let (graph, id_type) = (shape.graph.clone(), shape.id_type.clone());
        let unique = shape.vertices.as_ref().and_then(|v| v.unique.clone());
        let build = IndexBuild::of(context.session_config());
        let interning = async move {
            let mut interner = edge_interner(hint);
            while let Some(chunk) = rx.recv().await {
                if let Some(index) = take_chunk(
                    &mut interner,
                    chunk,
                    &graph,
                    &id_type,
                    unique.as_ref(),
                    build,
                )? {
                    return Ok(Some(index));
                }
            }
            Ok::<_, DataFusionError>(None)
        };
        let read = async {
            let tx = tx;
            if let Some(vertices) = &shape.vertices {
                let batches = InOrder::with_budget(&vertices.plan, context, key_budget);
                send_keys(batches, &shape.id_type, &tx).await?;
            }
            send_edges(edges, shape, endpoints, weights, &tx, timed).await
        };
        futures::join!(read, interning)
    };
    read?;
    let index = built?.ok_or_else(|| {
        DataFusionError::Internal(format!(
            "building graph '{}' stopped before the last edge",
            shape.graph
        ))
    })?;
    if let Some(kept) = index.kept_rows() {
        weights.keep(kept);
    }
    Ok(index)
}

/// Checks, a chunk at a time, that rows are the edge rows an index was
/// built from, in order.
struct RowCheck<'a> {
    index: &'a GraphIndex,
    /// Each row's endpoints as dense ids, read a chunk at a time where the
    /// build kept them, or else from the CSR and its row permutation.
    ends: RowEndsReader,
    /// Rows checked so far.
    start: usize,
}

impl<'a> RowCheck<'a> {
    fn new(index: &'a GraphIndex) -> Self {
        Self {
            index,
            ends: index.topology.out().row_ends_reader(),
            start: 0,
        }
    }

    /// Whether the next rows are `src` → `dst`. Each chunk's ids are
    /// compared on their own, so no column of every row's ids is made.
    fn check(&mut self, src: &ArrayRef, dst: &ArrayRef) -> Result<bool> {
        let rows = self.start..self.start + src.len();
        if rows.end > self.ends.len() {
            return Ok(false);
        }
        self.start = rows.end;
        let (source, destination) = self.ends.read(rows);
        Ok(self.same(&source, src)? && self.same(&destination, dst)?)
    }

    /// Whether `column` is the ids of `nodes`: in halves where they do not
    /// fit one column of strings (URSA-45).
    fn same(&self, nodes: &[u32], column: &ArrayRef) -> Result<bool> {
        let ids = &self.index.ids;
        match ids.try_gather_user(nodes) {
            Ok(ids_of) => Ok(ids_of.as_ref() == cast(column, &ids.user_type())?.as_ref()),
            Err(IdError::IdBytesOverflow) if nodes.len() > 1 => {
                let half = nodes.len() / 2;
                let rest = column.slice(half, nodes.len() - half);
                Ok(self.same(&nodes[..half], &column.slice(0, half))?
                    && self.same(&nodes[half..], &rest)?)
            }
            Err(e) => Err(id_error(e)),
        }
    }

    /// Whether every row of the index has been checked.
    fn complete(&self) -> bool {
        self.start == self.ends.len()
    }
}

/// Whether `endpoints` are the edge rows `index` was built from, row for row.
#[cfg(test)]
fn aligned(index: &GraphIndex, endpoints: &[(ArrayRef, ArrayRef)]) -> Result<bool> {
    let mut rows = RowCheck::new(index);
    for (src, dst) in endpoints {
        if !rows.check(src, dst)? {
            return Ok(false);
        }
    }
    Ok(rows.complete())
}

/// A weight expression's values, one `f64` per edge row, checked as
/// [`extend_weights`] checks them.
#[cfg(test)]
fn edge_weights(columns: &[ArrayRef]) -> Result<Vec<f64>> {
    let mut out = Vec::with_capacity(columns.iter().map(|c| c.len()).sum());
    for column in columns {
        extend_weights(column, &mut out)?;
    }
    Ok(out)
}

/// Append one chunk of a weight expression's values to `out`, checked: no
/// nulls and no negative values.
fn extend_weights(column: &ArrayRef, out: &mut Vec<f64>) -> Result<()> {
    let column = cast(column, &DataType::Float64)?;
    let column = column
        .as_any()
        .downcast_ref::<Float64Array>()
        .expect("cast to Float64 yields Float64Array");
    if column.null_count() > 0 {
        return Err(DataFusionError::Execution(
            "weight expression produced a null value; weights must be non-null".into(),
        ));
    }
    let values = column.values();
    if let Some(&w) = values.iter().find(|&&w| w < 0.0) {
        return Err(DataFusionError::Execution(format!(
            "weight expression produced a negative value ({w}); weights must be \
             non-negative"
        )));
    }
    out.extend_from_slice(values);
    Ok(())
}

/// An interner for an index build: the SQL engine's rule for an edge row
/// (#336). An edge with a NULL source or destination is not part of the
/// graph, with or without a vertex table: the build drops it, counts it in
/// [`GraphIndex::n_dropped`] (`describe`'s `n_dropped_edges`) and leaves it
/// out of [`GraphIndex::kept_rows`], as it does an edge to no vertex key.
/// Neither end of such an edge is a node by it. This is what an inner join
/// of the edges with their nodes does, so the index agrees with `GRAPH_TABLE`
/// planned as joins and with `<graph>.nodes` (`super::schema`); the edges
/// read before a vertex table's keys are in are held the same way
/// ([`EdgeInterner::provisional`]).
fn edge_interner(hint: usize) -> EdgeInterner {
    EdgeInterner::with_capacity(hint).dropping_nulls()
}

fn build_error(graph: &str, e: IdError) -> DataFusionError {
    DataFusionError::Execution(format!("graph '{graph}': {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::in_order::MAX_READ_AHEAD;
    use datafusion::arrow::array::{Int64Array, StringArray};

    /// Units of a scan read in parallel in the tests: small enough to cut
    /// their files into many.
    const TEST_UNIT: u64 = 64 << 10;

    fn index(src: &dyn Array, dst: &dyn Array) -> GraphIndex {
        let (topology, ids) = ursa_io::build_topology_batches(&[(src, dst)]).unwrap();
        GraphIndex::new(topology, ids)
    }

    fn ints(v: &[i64]) -> ArrayRef {
        Arc::new(Int64Array::from(v.to_vec()))
    }

    #[test]
    fn weights_line_up_only_with_the_rows_the_index_was_built_from() {
        let (src, dst) = (ints(&[10, 20, 10, 30]), ints(&[20, 30, 30, 10]));
        let built = index(src.as_ref(), dst.as_ref());
        // The same rows, in two batches: aligned.
        let split = vec![
            (src.slice(0, 1), dst.slice(0, 1)),
            (src.slice(1, 3), dst.slice(1, 3)),
        ];
        assert!(aligned(&built, &split).unwrap());
        // The same edge set in another order: not.
        let swapped = vec![(ints(&[20, 10, 10, 30]), ints(&[30, 20, 30, 10]))];
        assert!(!aligned(&built, &swapped).unwrap());
        // Fewer rows: not.
        assert!(!aligned(&built, &split[1..]).unwrap());

        let names = |v: &[&str]| Arc::new(StringArray::from(v.to_vec())) as ArrayRef;
        let (s, d) = (names(&["a", "b"]), names(&["b", "c"]));
        let built = index(s.as_ref(), d.as_ref());
        assert!(aligned(&built, &[(Arc::clone(&s), Arc::clone(&d))]).unwrap());
        assert!(!aligned(&built, &[(d, s)]).unwrap());
    }

    /// The bytes a database stores `index` as.
    fn stored_bytes(index: &GraphIndex) -> Vec<u8> {
        let key = crate::database::IndexKey::new("edges".into(), Vec::new());
        let encoded =
            crate::database::index_file::Encoded::new(&key, &index.topology, &index.ids).unwrap();
        let mut bytes = Vec::new();
        encoded.write_to(&mut bytes).unwrap();
        bytes
    }

    /// A session over a Parquet file of many row groups, split into several
    /// partitions, and the plan of its edges behind a filter no statistics
    /// prune.
    async fn filtered_edges() -> (tempfile::TempDir, Arc<dyn ExecutionPlan>, Arc<TaskContext>) {
        use datafusion::prelude::SessionConfig;
        let dir = tempfile::tempdir().unwrap();
        let mut config = SessionConfig::new().with_target_partitions(8);
        config.options_mut().optimizer.repartition_file_min_size = 1;
        let ctx = crate::new_session_with_config(config);
        let file = dir.path().join("edges.parquet");
        let sql = [
            "SET datafusion.execution.parquet.max_row_group_size = 4096".to_string(),
            // Ids scattered over the rows, so first-seen order numbers them
            // differently from sorted order.
            format!(
                "COPY (SELECT (value * 7919) % 50021 AS s, (value * 104729 + 13) % 50021 AS d \
                 FROM generate_series(0, 299999)) TO '{}'",
                file.display()
            ),
        ];
        for sql in sql {
            ctx.sql(&sql).await.unwrap().collect().await.unwrap();
        }
        let plan = ctx
            .sql(&format!(
                "SELECT s, d FROM '{}' WHERE s % 7 <> 3",
                file.display()
            ))
            .await
            .unwrap()
            .create_physical_plan()
            .await
            .unwrap();
        (dir, plan, ctx.task_ctx())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_index_built_from_partitions_read_in_parallel_is_the_serial_one() {
        let (_dir, plan, context) = filtered_edges().await;
        let partitions = plan.output_partitioning().partition_count();
        assert!(partitions > 1, "{partitions} partition(s)");
        let shape = Edges {
            graph: "g".into(),
            endpoints: (0, 1),
            id_type: DataType::Int64,
            fingerprint: None,
            vertices: None,
        };
        let build = |read_ahead| {
            let (shape, plan, context) = (shape.clone(), Arc::clone(&plan), Arc::clone(&context));
            async move {
                let mut no_weights = WeightReader::new(&[], 0);
                build_streamed_with(
                    &shape,
                    &plan,
                    (0, 1),
                    &context,
                    &mut no_weights,
                    read_ahead,
                    TEST_UNIT,
                )
                .await
                .unwrap()
            }
        };
        let serial = build(None).await;
        assert!(serial.topology.n_edges() > 200_000);
        // The serial build is the one over the rows collected in order.
        let rows = drain(&plan, &[0, 1], &context).await.unwrap();
        let rows: Vec<(&dyn Array, &dyn Array)> = rows
            .iter()
            .map(|c| (c[0].as_ref(), c[1].as_ref()))
            .collect();
        let (ids, s, d) = IdMap::from_edge_batches(&rows).unwrap();
        let (topology, ids) = relabelled(ids, s, d, &Notifier::silent(), IndexBuild::PLAIN);
        let collected = GraphIndex::new(Arc::new(topology), Arc::new(ids));
        let expected = stored_bytes(&serial);
        assert_eq!(stored_bytes(&collected), expected);
        // In parallel, with room to read ahead and with none: the same node
        // numbering, the same CSR, the same stored bytes.
        for read_ahead in [Some(MAX_READ_AHEAD), Some(1)] {
            let parallel = build(read_ahead).await;
            assert_eq!(
                parallel.ids.user_id_array().as_ref(),
                serial.ids.user_id_array().as_ref(),
                "node numbering, read ahead {read_ahead:?}"
            );
            assert_eq!(
                stored_bytes(&parallel),
                expected,
                "read ahead {read_ahead:?}"
            );
        }
    }

    /// String ids over several Parquet files of many row groups build the
    /// same index, node numbering and all, however the read is cut (URSA-70):
    /// read serially in one partition, or in parallel over 2 to 8 partitions
    /// cut into small units, with batches of 8,192 rows or of 1,000, and as
    /// `Utf8View` or `Utf8` (which the build turns into views).
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn string_ids_build_the_same_index_however_the_read_is_cut() {
        use crate::graph::in_order::in_units;
        use datafusion::prelude::SessionConfig;
        let dir = tempfile::tempdir().unwrap();
        let writer = crate::new_session();
        writer
            .sql("SET datafusion.execution.parquet.max_row_group_size = 3000")
            .await
            .unwrap()
            .collect()
            .await
            .unwrap();
        for f in 0..3 {
            // Ids scattered over the rows, each file numbering some first.
            let copy = format!(
                "COPY (SELECT 'node-' || ((value * 7919 + {f} * 13) % 5003) AS s, \
                 'node-' || ((value * 104729 + 7) % 6007) AS d \
                 FROM generate_series({}, {})) TO '{}'",
                f * 40_000,
                f * 40_000 + 39_999,
                dir.path().join(format!("edges_{f}.parquet")).display()
            );
            writer.sql(&copy).await.unwrap().collect().await.unwrap();
        }
        let shape = Edges {
            graph: "g".into(),
            endpoints: (0, 1),
            id_type: DataType::Utf8,
            fingerprint: None,
            vertices: None,
        };
        let build = |partitions: usize, batch: usize, views: bool, read_ahead: Option<usize>| {
            let (shape, dir) = (shape.clone(), dir.path().to_path_buf());
            async move {
                let mut config = SessionConfig::new()
                    .with_target_partitions(partitions)
                    .with_batch_size(batch);
                config
                    .options_mut()
                    .execution
                    .parquet
                    .schema_force_view_types = views;
                let ctx = crate::new_session_with_config(config);
                let plan = ctx
                    .sql(&format!("SELECT s, d FROM '{}/'", dir.display()))
                    .await
                    .unwrap()
                    .create_physical_plan()
                    .await
                    .unwrap();
                let context = ctx.task_ctx();
                if read_ahead.is_some() {
                    // The scan is cut into more units than partitions.
                    let units = in_units(&plan, context.session_config().options(), TEST_UNIT);
                    let cut = units.output_partitioning().partition_count();
                    assert!(cut > partitions, "{cut} units of {partitions}");
                }
                let mut no_weights = WeightReader::new(&[], 0);
                build_streamed_with(
                    &shape,
                    &plan,
                    (0, 1),
                    &context,
                    &mut no_weights,
                    read_ahead,
                    TEST_UNIT,
                )
                .await
                .unwrap()
            }
        };
        let serial = build(1, 8192, true, None).await;
        assert_eq!(serial.topology.n_edges(), 120_000);
        let expected = stored_bytes(&serial);
        // The serial build is the one the build made before URSA-70: every
        // batch cast to `Utf8`, in order, and interned.
        let ctx = crate::new_session_with_config(SessionConfig::new().with_target_partitions(1));
        let plan = ctx
            .sql(&format!("SELECT s, d FROM '{}/'", dir.path().display()))
            .await
            .unwrap()
            .create_physical_plan()
            .await
            .unwrap();
        let rows: Vec<(ArrayRef, ArrayRef)> = drain(&plan, &[0, 1], &ctx.task_ctx())
            .await
            .unwrap()
            .into_iter()
            .map(|c| {
                assert_eq!(c[0].data_type(), &DataType::Utf8View);
                let utf8 = |a: &ArrayRef| cast(a, &DataType::Utf8).unwrap();
                (utf8(&c[0]), utf8(&c[1]))
            })
            .collect();
        let rows: Vec<(&dyn Array, &dyn Array)> =
            rows.iter().map(|(s, d)| (s.as_ref(), d.as_ref())).collect();
        let (ids, s, d) = IdMap::from_edge_batches(&rows).unwrap();
        let (topology, ids) = relabelled(ids, s, d, &Notifier::silent(), IndexBuild::PLAIN);
        let cast_first = GraphIndex::new(Arc::new(topology), Arc::new(ids));
        assert_eq!(stored_bytes(&cast_first), expected);
        for (partitions, batch, views, read_ahead) in [
            (1, 8192, false, None),
            (2, 8192, true, Some(MAX_READ_AHEAD)),
            (3, 1000, true, Some(MAX_READ_AHEAD)),
            (8, 8192, false, Some(MAX_READ_AHEAD)),
            (4, 1000, false, Some(1)),
            (8, 8192, true, Some(1)),
        ] {
            let built = build(partitions, batch, views, read_ahead).await;
            let case =
                format!("{partitions} partitions, {batch} rows, views {views}, {read_ahead:?}");
            assert_eq!(
                built.ids.user_id_array().as_ref(),
                serial.ids.user_id_array().as_ref(),
                "node numbering, {case}"
            );
            assert_eq!(stored_bytes(&built), expected, "{case}");
        }
    }

    /// The plan of a vertex table of `keys` keys written as `file` (by its
    /// extension: CSV, gzipped CSV or Parquet of many row groups), read in
    /// several partitions where the format splits.
    async fn vertex_keys(dir: &std::path::Path, file: &str) -> Arc<dyn ExecutionPlan> {
        use datafusion::prelude::SessionConfig;
        let mut config = SessionConfig::new().with_target_partitions(8);
        config.options_mut().optimizer.repartition_file_min_size = 1;
        let ctx = crate::new_session_with_config(config);
        let path = dir.join(file);
        // Keys scattered over a range wider than the edges' ids, so some keys
        // are on no edge and some edges have an endpoint that is no key.
        let keys = "SELECT (value * 31337) % 60013 AS id FROM generate_series(0, 45000)";
        let copy = match file {
            f if f.ends_with(".csv.gz") => format!(
                "COPY ({keys}) TO '{}' STORED AS CSV OPTIONS ('format.compression' 'gzip')",
                path.display()
            ),
            f if f.ends_with(".csv") => {
                format!("COPY ({keys}) TO '{}' STORED AS CSV", path.display())
            }
            _ => format!("COPY ({keys}) TO '{}'", path.display()),
        };
        for sql in [
            "SET datafusion.execution.parquet.max_row_group_size = 2048".to_string(),
            copy,
        ] {
            ctx.sql(&sql).await.unwrap().collect().await.unwrap();
        }
        ctx.sql(&format!("SELECT id FROM '{}'", path.display()))
            .await
            .unwrap()
            .create_physical_plan()
            .await
            .unwrap()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn keys_and_edges_interned_at_once_build_the_index_keys_first_did() {
        let (dir, plan, context) = filtered_edges().await;
        for file in ["keys.csv", "keys.csv.gz", "keys.parquet"] {
            let vertices = vertex_keys(dir.path(), file).await;
            let shape = Edges {
                graph: "g".into(),
                endpoints: (0, 1),
                id_type: DataType::Int64,
                fingerprint: None,
                vertices: Some(VertexInput {
                    plan: vertices,
                    fingerprint: None,
                    unique: None,
                }),
            };
            let build = |read_ahead| {
                let (shape, plan, context) =
                    (shape.clone(), Arc::clone(&plan), Arc::clone(&context));
                async move {
                    let mut no_weights = WeightReader::new(&[], 0);
                    build_streamed_with(
                        &shape,
                        &plan,
                        (0, 1),
                        &context,
                        &mut no_weights,
                        read_ahead,
                        TEST_UNIT,
                    )
                    .await
                    .unwrap()
                }
            };
            // The index as the build made it before #385: every key interned,
            // then every edge, in the order a serial read gives them.
            let mut interner = EdgeInterner::with_capacity(0);
            for keys in drain(&shape.vertices.as_ref().unwrap().plan, &[0], &context)
                .await
                .unwrap()
            {
                let keys = cast(&keys[0], &DataType::Int64).unwrap();
                interner.push_nodes(keys.as_ref()).unwrap();
            }
            interner.close_nodes();
            for edges in drain(&plan, &[0, 1], &context).await.unwrap() {
                interner.push(edges[0].as_ref(), edges[1].as_ref()).unwrap();
            }
            let before = finish_index(
                interner,
                &DataType::Int64,
                &Notifier::silent(),
                IndexBuild::PLAIN,
            );
            assert!(before.ids.len() > 45_000, "{file}: {}", before.ids.len());
            assert!(before.n_dropped() > 0, "{file}");
            assert!(before.topology.n_edges() > 100_000, "{file}");
            let expected = stored_bytes(&before);
            // The keys and the edges read and interned at once: serially, in
            // parallel with room to read ahead, with little, and with none.
            // Wherever the edges switch from provisional interning to the
            // keys' numbering, the same node numbering, the same edges kept
            // and the same stored bytes.
            for _ in 0..3 {
                for read_ahead in [None, Some(MAX_READ_AHEAD), Some(1 << 20), Some(1), Some(0)] {
                    let built = build(read_ahead).await;
                    assert_eq!(
                        built.ids.user_id_array().as_ref(),
                        before.ids.user_id_array().as_ref(),
                        "{file}: node numbering, read ahead {read_ahead:?}"
                    );
                    assert_eq!(
                        (built.n_dropped(), built.kept_rows()),
                        (before.n_dropped(), before.kept_rows()),
                        "{file}: edges kept, read ahead {read_ahead:?}"
                    );
                    assert_eq!(
                        stored_bytes(&built),
                        expected,
                        "{file}: read ahead {read_ahead:?}"
                    );
                }
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_index_whose_rows_cannot_be_spilled_keeps_its_ids_with_a_notice() {
        let said = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = Arc::clone(&said);
        let notifier = Notifier::new(
            Arc::new(move |s: &str| sink.lock().unwrap().push(s.to_string())),
            NoticeLevel::On,
        );
        let missing = std::env::temp_dir().join("ursa-no-such-dir-170-engine");
        assert!(spill_in(&missing, &[2, 1, 0], &notifier).is_none());
        let said = said.lock().unwrap().clone();
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].starts_with("could not write the index's edge rows to "));
        assert!(
            said[0].ends_with("its edge ids are kept in memory (12 B)"),
            "{said:?}"
        );
        // A writable directory spills, and says nothing.
        let dir = tempfile::tempdir().unwrap();
        let quiet = Notifier::silent();
        let rows = spill_in(dir.path(), &[2, 1, 0], &quiet).expect("spilled");
        assert_eq!(rows.sources(), vec![2, 1, 0]);
        // The file is unlinked as soon as it is written.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn weights_are_checked() {
        let ok = edge_weights(&[ints(&[1, 2]), ints(&[0])]).unwrap();
        assert_eq!(ok, vec![1.0, 2.0, 0.0]);
        let negative = edge_weights(&[ints(&[1, -1])]).unwrap_err();
        assert_eq!(
            crate::user_message(&negative),
            "weight expression produced a negative value (-1); weights must be non-negative"
        );
        let null: ArrayRef = Arc::new(Int64Array::from(vec![Some(1), None]));
        assert_eq!(
            crate::user_message(&edge_weights(&[null]).unwrap_err()),
            "weight expression produced a null value; weights must be non-null"
        );
    }
}
