//! The graph function plan node.
//!
//! [`GraphAlgorithmNode`] takes its edges as a child plan: the graph's edge
//! table, projected to the source and destination columns. Anything that
//! produces edge rows can sit under it (a scan, a view's filter, a join), and
//! DataFusion's optimizer works on that child as on any plan: projections and
//! filters reach the scan.
//!
//! A node whose calls take a `weight =>` has a second child: the same edge
//! table projected to the endpoints and one column per distinct weight
//! expression ([`WEIGHTED_SOURCE`], [`WEIGHTED_DESTINATION`],
//! [`weight_column`]). The first child stays exactly the plan an unweighted
//! call has, so its fingerprint, which keys the index cache, does not depend on
//! the weights: a weighted and an unweighted query over one graph share one
//! index. When the node runs with weights it reads only the second child (see
//! [`super::exec`]).
//!
//! A graph with a vertex table has its keys as its nodes (#311): the node
//! then has one more child after the edge plans, the vertex table projected
//! to its key ([`GraphAlgorithmNode::vertices`]). It runs when the node
//! builds its index, before the edges.
//!
//! A neighbour aggregation (`neighbors_agg`) reads one value per node. Its
//! node has one more child, last: the values, a plan of two columns, node ids
//! then values (see [`GraphAlgorithmNode::values`]). Like a traversal's node
//! ids, it runs when the node runs.
//!
//! A call that leaves nodes or edges out of the graph (`exclude =>`,
//! `exclude_edges =>`, URSA-131; see [`super::exclude`]) has one more child
//! for each, last: node ids, one column, then edges, two columns of endpoint
//! ids. They run when the node runs, and leave the first child, and so the
//! index it keys, as it is.
//!
//! The node's output is `id` (for per-node functions) plus one column per
//! [`Output`]: one per algorithm, two per layout (`x` and `y`), and a
//! statistic's columns, in one row and with no `id`. A per-edge function
//! (`bridges`) has no `id` either: its rows are edges, its first columns
//! their keys, `src`, `dst` (node ids) and `edge` (the edge table's row).

use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use datafusion::arrow::datatypes::{DataType, Field, Schema};
use datafusion::common::{DFSchema, DFSchemaRef};
use datafusion::error::Result;
use datafusion::logical_expr::{Expr, ExprSchemable, LogicalPlan, UserDefinedLogicalNodeCore};
use ursa_core::catalog::{Call, ColumnType, FunctionSpec, OutputKind};

use super::functions::{display_call, plan};
use super::provenance;
use super::sides::{self, Sides};
use super::traversal::{Traversal, TraversalParamType};
use crate::options::IdOutput;

/// The source column of a node's weighted edge plan.
pub const WEIGHTED_SOURCE: &str = "__ursa_source";
/// The destination column of a node's weighted edge plan.
pub const WEIGHTED_DESTINATION: &str = "__ursa_destination";

/// The column of a node's weighted edge plan that holds weight expression `i`.
pub fn weight_column(i: usize) -> String {
    format!("__ursa_weight_{i}")
}

/// The column of a node's weighted edge plan that holds the edges' times
/// `i` ([`super::times`]), in place of [`weight_column`].
pub fn time_column(i: usize) -> String {
    format!("__ursa_time_{i}")
}

/// One output column of a graph node: output `field` of `call`, named `name`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Output {
    /// The column's name.
    pub name: String,
    pub call: Call,
    /// Which of the call's outputs (a layout's `x` is 0 and `y` is 1).
    pub field: usize,
    /// The weight expression the call reads, as an index into the node's
    /// weights; `None` is unweighted.
    pub weight: Option<usize>,
    /// The call takes a `direction` and was given none, so it follows
    /// out-edges by default: said in a notice when the graph looks undirected
    /// (URSA-149).
    pub assumed_direction: bool,
}

/// Run graph functions over the edges its input produces.
#[derive(Debug, Clone)]
pub struct GraphAlgorithmNode {
    /// The graph's name, for plans and messages. The index is keyed by the
    /// edges, not by this.
    pub graph: String,
    /// The edge rows, projected to the endpoints.
    pub input: Arc<LogicalPlan>,
    /// The edge rows projected to the endpoints and the weights, when an
    /// output reads a weight (see the module docs).
    pub weighted: Option<Arc<LogicalPlan>>,
    /// The graph's vertex table projected to its key, one column, when it
    /// has one: its keys are the graph's nodes (see the module docs).
    pub vertices: Option<Arc<LogicalPlan>>,
    /// The node values a neighbour aggregation reads: a plan of two columns,
    /// node ids then values.
    pub values: Option<Arc<LogicalPlan>>,
    /// The nodes the call leaves out of the graph (`exclude =>`, URSA-131):
    /// a plan of one column of node ids.
    pub exclude: Option<Arc<LogicalPlan>>,
    /// The edges the call leaves out (`exclude_edges =>`): a plan of two
    /// columns, the source and destination ids of each edge.
    pub exclude_edges: Option<Arc<LogicalPlan>>,
    /// The two as written, for `EXPLAIN`.
    pub excluded: Excluded,
    /// The source and destination of each edge: column references into
    /// `input`.
    pub source: Expr,
    pub destination: Expr,
    /// The distinct weight expressions, as written, for `EXPLAIN`.
    pub weights: Vec<String>,
    /// What the node computes, one value column each.
    pub outputs: Vec<Output>,
    /// One row per node with an `id` column; otherwise one row for the whole
    /// graph, or one per edge a per-edge function picks out.
    pub per_node: bool,
    /// The node id type: the endpoints' type, with every integer type read as
    /// `Int64` and every string type as `Utf8`.
    pub id_type: DataType,
    /// The graph's vertex table (its element name), if it has one: the label
    /// of the node keys, for the output's field metadata
    /// ([`super::provenance`]).
    pub vertex_label: Option<String>,
    /// How the `id` column gives string ids (`ursa.id_output`, URSA-78):
    /// set after planning by [`super::id_output::IdOutputRule`].
    pub id_output: IdOutput,
    schema: DFSchemaRef,
}

impl GraphAlgorithmNode {
    #[allow(clippy::too_many_arguments)]
    pub fn try_new(
        graph: String,
        input: Arc<LogicalPlan>,
        weighted: Option<Arc<LogicalPlan>>,
        vertices: Option<Arc<LogicalPlan>>,
        values: Option<Arc<LogicalPlan>>,
        source: Expr,
        destination: Expr,
        weights: Vec<String>,
        outputs: Vec<Output>,
        per_node: bool,
        vertex_label: Option<String>,
    ) -> Result<Self> {
        let id_type = endpoint_id_type(&graph, &input, &source, &destination)?;
        check_vertices(&graph, vertices.as_deref())?;
        if let Some(values) = &values {
            let columns = values.schema().fields().len();
            if columns != 2 {
                return Err(plan(format!(
                    "the node values of graph '{graph}' must be two columns, node ids then \
                     values; the query returns {columns}"
                )));
            }
        }
        let mut fields = Vec::new();
        // Each field says what it is (`provenance`): the node key, then a
        // metric or a category per algorithm. A statistic's columns and a
        // layout's positions have no role.
        if per_node {
            fields.push(provenance::field(
                Field::new("id", id_type.clone(), false),
                provenance::ROLE_NODE,
                &graph,
                vertex_label.as_deref(),
            ));
        }
        for o in &outputs {
            let spec = super::functions::outputs(o.call.spec())[o.field];
            // A neighbour aggregation's type depends on its values' type.
            let ty = match (&o.call, &values) {
                (Call::NeighborAgg { agg, .. }, Some(values)) => {
                    super::kernels::neighbors_agg_type(*agg, values.schema().field(1).data_type())
                }
                // Known labels spread as they are.
                (Call::LabelPropagation { .. }, Some(values)) => {
                    super::kernels::ordered_type(values.schema().field(1).data_type())
                }
                (call, _) => {
                    let ty = call.output_type(o.field).unwrap_or(spec.ty);
                    super::functions::output_type(ty, &id_type)
                }
            };
            // A node no known label reaches has none.
            let unreached = matches!(o.call, Call::LabelPropagation { .. }) && values.is_some();
            let field = Field::new(&o.name, ty, spec.nullable || unreached);
            // An edge's ends are node keys, labelled with the vertex table
            // as `induced_edges`' are.
            let (role, label) = match (spec.ty, spec.name) {
                (ColumnType::Node, "src") => (Some(provenance::ROLE_SRC), vertex_label.as_deref()),
                (ColumnType::Node, _) => (Some(provenance::ROLE_DST), vertex_label.as_deref()),
                (ColumnType::Edge, _) => (Some(provenance::ROLE_EDGE), None),
                _ => (output_role(o.call.spec(), field.data_type()), None),
            };
            fields.push(match role {
                Some(role) => provenance::field(field, role, &graph, label),
                None => field,
            });
        }
        let schema = Arc::new(DFSchema::try_from(Schema::new(fields))?);
        Ok(Self {
            graph,
            input,
            weighted,
            vertices,
            values,
            exclude: None,
            exclude_edges: None,
            excluded: Excluded::default(),
            source,
            destination,
            weights,
            outputs,
            per_node,
            id_type,
            vertex_label,
            id_output: IdOutput::Utf8,
            schema,
        })
    }

    /// This node, leaving out of the graph the nodes `exclude` gives (one
    /// column of node ids) and the edges `exclude_edges` gives (two columns,
    /// source and destination ids), written as `excluded` says.
    pub fn with_exclusions(
        mut self,
        exclude: Option<Arc<LogicalPlan>>,
        exclude_edges: Option<Arc<LogicalPlan>>,
        excluded: Excluded,
    ) -> Result<Self> {
        check_exclusions(&self.graph, exclude.as_deref(), exclude_edges.as_deref())?;
        self.exclude = exclude;
        self.exclude_edges = exclude_edges;
        self.excluded = excluded;
        Ok(self)
    }

    /// This node with its `id` column given as `id_output` says (URSA-78):
    /// only a per-node result of string ids changes.
    pub fn with_id_output(mut self, id_output: IdOutput) -> Result<Self> {
        let to = super::id_output::id_type(id_output, &self.id_type, false);
        if self.per_node && to != self.id_type {
            self.schema = super::id_output::retyped(&self.schema, &to, |i, _| i == 0)?;
        }
        self.id_output = id_output;
        Ok(self)
    }

    /// The positions of the source and destination columns in the input.
    pub fn endpoint_indices(&self) -> Result<(usize, usize)> {
        endpoint_positions(&self.graph, &self.input, &self.source, &self.destination)
    }

    /// The outputs as SQL would spell them, for `EXPLAIN`: `name: call`, or
    /// just the call when the column is named after its function.
    pub(crate) fn display_outputs(&self) -> String {
        let outputs: Vec<String> = self
            .outputs
            .iter()
            .map(|o| {
                let weight = o.weight.map(|i| self.weights[i].as_str());
                let call = display_call(&o.call, weight);
                let spec = o.call.spec();
                if spec.outputs.len() == 1 && o.name == spec.outputs[0].name {
                    call
                } else {
                    format!("{}: {call}", o.name)
                }
            })
            .collect();
        outputs.join(", ")
    }
}

/// The nodes to exclude from `graph` are one column, and the edges two.
fn check_exclusions(
    graph: &str,
    exclude: Option<&LogicalPlan>,
    exclude_edges: Option<&LogicalPlan>,
) -> Result<()> {
    if let Some(nodes) = exclude {
        let columns = nodes.schema().fields().len();
        if columns != 1 {
            return Err(plan(format!(
                "the nodes to exclude from graph '{graph}' must be one column of node ids; the \
                 query returns {columns}"
            )));
        }
    }
    if let Some(edges) = exclude_edges {
        let columns = edges.schema().fields().len();
        if columns != 2 {
            return Err(plan(format!(
                "the edges to exclude from graph '{graph}' must be two columns, source and \
                 destination ids; the query returns {columns}"
            )));
        }
    }
    Ok(())
}

/// What a call leaves out of the graph, as written (URSA-131).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Excluded {
    /// The function called, for messages.
    pub function: String,
    /// `exclude =>`'s argument.
    pub nodes: Option<String>,
    /// Whether it is a query, whose ids that are not nodes are skipped (a
    /// literal id that is not a node is an error).
    pub nodes_from_query: bool,
    /// `exclude_edges =>`'s argument.
    pub edges: Option<String>,
}

impl fmt::Display for Excluded {
    /// `, exclude=[…], exclude_edges=(…)`, or nothing.
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if let Some(nodes) = &self.nodes {
            write!(f, ", exclude={nodes}")?;
        }
        if let Some(edges) = &self.edges {
            write!(f, ", exclude_edges={edges}")?;
        }
        Ok(())
    }
}

/// What a per-node output column of `spec` is, as its field's `ursa.role`
/// says: the catalog's kind, a metric or a category. A neighbour aggregation
/// is a metric when it is a number (`min` of names is not).
fn output_role(spec: &FunctionSpec, ty: &DataType) -> Option<&'static str> {
    match spec.output_kind()? {
        OutputKind::Category => Some(provenance::ROLE_CATEGORY),
        OutputKind::Metric if ty.is_numeric() => Some(provenance::ROLE_METRIC),
        OutputKind::Metric | OutputKind::Vector => None,
    }
}

/// The node id type of a graph whose edges `input` holds, with endpoint
/// columns `source` and `destination`: both integer or both string.
pub(crate) fn endpoint_id_type(
    graph: &str,
    input: &LogicalPlan,
    source: &Expr,
    destination: &Expr,
) -> Result<DataType> {
    let source_type = source.get_type(input.schema())?;
    let destination_type = destination.get_type(input.schema())?;
    match (id_type(&source_type), id_type(&destination_type)) {
        (Some(s), Some(d)) if s == d => Ok(s),
        (Some(_), Some(_)) => Err(plan(format!(
            "graph '{graph}': the source and destination columns must have one id type \
             (both integer or both string); got {source_type} and {destination_type}"
        ))),
        (None, _) | (_, None) => {
            let bad = if id_type(&source_type).is_none() {
                source_type
            } else {
                destination_type
            };
            Err(plan(format!(
                "graph '{graph}': node ids must be an integer or string column; got {bad}"
            )))
        }
    }
}

/// A vertex input is one column: the keys of the graph's vertex table.
pub(crate) fn check_vertices(graph: &str, vertices: Option<&LogicalPlan>) -> Result<()> {
    match vertices.map(|v| v.schema().fields().len()) {
        None | Some(1) => Ok(()),
        Some(n) => Err(plan(format!(
            "graph '{graph}': the vertex keys must be one column; got {n}"
        ))),
    }
}

/// The positions of the endpoint columns `source` and `destination` in
/// `input`.
fn endpoint_positions(
    graph: &str,
    input: &LogicalPlan,
    source: &Expr,
    destination: &Expr,
) -> Result<(usize, usize)> {
    let index = |e: &Expr| -> Result<usize> {
        match e {
            Expr::Column(c) => input.schema().index_of_column(c),
            other => Err(plan(format!(
                "graph '{graph}': an edge endpoint must be a column; got {other}"
            ))),
        }
    };
    Ok((index(source)?, index(destination)?))
}

/// The node id type a column of `t` gives: integers as `Int64`, strings as
/// `Utf8`, or `None` if `t` cannot hold node ids. The rule every source shares
/// (`ursa_io::ids`).
pub(crate) fn id_type(t: &DataType) -> Option<DataType> {
    ursa_io::ids::canonical_id_type(t)
}

/// What identifies a node besides its plans and expressions.
type Key<'a> = (
    &'a String,
    &'a Vec<Output>,
    &'a Vec<String>,
    bool,
    &'a Option<String>,
    &'a Excluded,
);

impl GraphAlgorithmNode {
    fn key(&self) -> Key<'_> {
        (
            &self.graph,
            &self.outputs,
            &self.weights,
            self.per_node,
            &self.vertex_label,
            &self.excluded,
        )
    }
}

// The schema is derived from the other fields, so equality, hashing and order
// leave it out.
impl PartialEq for GraphAlgorithmNode {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
            && self.source == other.source
            && self.destination == other.destination
            && self.input == other.input
            && self.weighted == other.weighted
            && self.vertices == other.vertices
            && self.values == other.values
            && self.exclude == other.exclude
            && self.exclude_edges == other.exclude_edges
            && self.id_output == other.id_output
    }
}

impl Eq for GraphAlgorithmNode {}

impl Hash for GraphAlgorithmNode {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key().hash(state);
        self.source.hash(state);
        self.destination.hash(state);
        self.input.hash(state);
        self.weighted.hash(state);
        self.vertices.hash(state);
        self.values.hash(state);
        self.exclude.hash(state);
        self.exclude_edges.hash(state);
        self.id_output.hash(state);
    }
}

impl PartialOrd for GraphAlgorithmNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        match self.key().cmp(&other.key()) {
            Ordering::Equal => {}
            unequal => return Some(unequal),
        }
        match self.source.partial_cmp(&other.source)? {
            Ordering::Equal => {}
            unequal => return Some(unequal),
        }
        match self.destination.partial_cmp(&other.destination)? {
            Ordering::Equal => {}
            unequal => return Some(unequal),
        }
        match self.input.partial_cmp(&other.input)? {
            Ordering::Equal => {}
            unequal => return Some(unequal),
        }
        match self.weighted.partial_cmp(&other.weighted)? {
            Ordering::Equal => {}
            unequal => return Some(unequal),
        }
        match self.vertices.partial_cmp(&other.vertices)? {
            Ordering::Equal => {}
            unequal => return Some(unequal),
        }
        match self.values.partial_cmp(&other.values)? {
            Ordering::Equal => {}
            unequal => return Some(unequal),
        }
        match self.exclude.partial_cmp(&other.exclude)? {
            Ordering::Equal => {}
            unequal => return Some(unequal),
        }
        self.exclude_edges.partial_cmp(&other.exclude_edges)
    }
}

impl UserDefinedLogicalNodeCore for GraphAlgorithmNode {
    fn name(&self) -> &str {
        "GraphAlgorithm"
    }

    fn inputs(&self) -> Vec<&LogicalPlan> {
        let mut inputs = vec![self.input.as_ref()];
        inputs.extend(self.weighted.as_deref());
        inputs.extend(self.vertices.as_deref());
        inputs.extend(self.values.as_deref());
        inputs.extend(self.exclude.as_deref());
        inputs.extend(self.exclude_edges.as_deref());
        inputs
    }

    fn schema(&self) -> &DFSchemaRef {
        &self.schema
    }

    /// The endpoint columns, so DataFusion keeps them in the input.
    fn expressions(&self) -> Vec<Expr> {
        vec![self.source.clone(), self.destination.clone()]
    }

    fn fmt_for_explain(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "GraphAlgorithm: graph={}, edges=({}, {}), outputs=[{}]{}",
            self.graph,
            self.source,
            self.destination,
            self.display_outputs(),
            self.excluded
        )
    }

    fn with_exprs_and_inputs(&self, exprs: Vec<Expr>, inputs: Vec<LogicalPlan>) -> Result<Self> {
        let [source, destination]: [Expr; 2] = exprs
            .try_into()
            .map_err(|_| plan("GraphAlgorithm takes two expressions".into()))?;
        let expected = 1
            + usize::from(self.weighted.is_some())
            + usize::from(self.vertices.is_some())
            + usize::from(self.values.is_some())
            + usize::from(self.exclude.is_some())
            + usize::from(self.exclude_edges.is_some());
        if inputs.len() != expected {
            return Err(plan(format!(
                "GraphAlgorithm takes {expected} inputs; got {}",
                inputs.len()
            )));
        }
        let mut inputs = inputs.into_iter().map(Arc::new);
        let input = inputs.next().expect("checked above");
        let weighted = self.weighted.as_ref().and_then(|_| inputs.next());
        let vertices = self.vertices.as_ref().and_then(|_| inputs.next());
        let values = self.values.as_ref().and_then(|_| inputs.next());
        let exclude = self.exclude.as_ref().and_then(|_| inputs.next());
        let exclude_edges = self.exclude_edges.as_ref().and_then(|_| inputs.next());
        Self::try_new(
            self.graph.clone(),
            input,
            weighted,
            vertices,
            values,
            source,
            destination,
            self.weights.clone(),
            self.outputs.clone(),
            self.per_node,
            self.vertex_label.clone(),
        )?
        .with_exclusions(exclude, exclude_edges, self.excluded.clone())?
        .with_id_output(self.id_output)
    }

    /// Every output needs both endpoints and nothing else of the first input,
    /// every column of the weighted input, the vertex key, and both columns of
    /// the values.
    fn necessary_children_exprs(&self, _output_columns: &[usize]) -> Option<Vec<Vec<usize>>> {
        let (source, destination) = self.endpoint_indices().ok()?;
        let mut needed = vec![source, destination];
        needed.sort_unstable();
        needed.dedup();
        let mut children = vec![needed];
        if let Some(weighted) = &self.weighted {
            children.push((0..weighted.schema().fields().len()).collect());
        }
        if self.vertices.is_some() {
            children.push(vec![0]);
        }
        if self.values.is_some() {
            children.push(vec![0, 1]);
        }
        if self.exclude.is_some() {
            children.push(vec![0]);
        }
        if self.exclude_edges.is_some() {
            children.push(vec![0, 1]);
        }
        Some(children)
    }

    /// Filters on the output are about nodes, not edges: none moves below.
    fn prevent_predicate_push_down_columns(&self) -> std::collections::HashSet<String> {
        self.schema
            .fields()
            .iter()
            .map(|f| f.name().clone())
            .collect()
    }
}

/// Run a traversal (`hop`, `shortest_path`, `random_walk`, `induced_edges`)
/// over the edges its
/// first input produces.
///
/// Its inputs, in order:
///
/// 1. the edge rows projected to the endpoints, exactly as a
///    [`GraphAlgorithmNode`]'s first input, so the two share one index;
/// 2. for a weighted `shortest_path`, the weighted edge plan, as a
///    [`GraphAlgorithmNode`]'s second input (with one weight column); for a
///    call that takes times, the same with one or two time columns;
/// 3. for a graph with a vertex table, its keys, as a
///    [`GraphAlgorithmNode`]'s; for an edge table between two, the keys of
///    both, with a second column that says which ([`super::sides`]);
/// 4. one plan per node-id parameter (`seeds`; `source` and `target`;
///    `start`), each of one column (two for `pairs`, `communities` and `values`): a `VALUES` list for a
///    literal, or the planned subquery. They run when the node runs, never while the query is
///    planned, and their values are cast to the graph's id type then;
/// 5. one plan of one value per constant of a call that takes times (`start`,
///    `end`, `min_transfer`) that is given by a query or by an outer column
///    (URSA-232). They run when the node runs, so a view over the call reads
///    the data as it is then;
/// 6. the nodes and the edges the call leaves out (`exclude =>`,
///    `exclude_edges =>`, URSA-131), as a [`GraphAlgorithmNode`]'s last
///    inputs.
///
/// The output is the traversal's own rows (see [`super::traversal`]).
#[derive(Debug, Clone)]
pub struct GraphTraversalNode {
    /// The graph's name, for plans and messages.
    pub graph: String,
    pub traversal: Traversal,
    /// The edge rows, projected to the endpoints.
    pub input: Arc<LogicalPlan>,
    /// The edge rows projected to the endpoints and the weight, for a
    /// weighted shortest path, or the times.
    pub weighted: Option<Arc<LogicalPlan>>,
    /// The graph's vertex keys (see [`GraphAlgorithmNode::vertices`]).
    pub vertices: Option<Arc<LogicalPlan>>,
    /// The weight expression, or the times and the constants they are
    /// compared with: each argument's name, and its value as written, for
    /// `EXPLAIN`.
    pub expressions: Vec<(&'static str, String)>,
    /// One plan per node-id parameter, in the spec's order.
    pub nodes: Vec<Arc<LogicalPlan>>,
    /// Each node-id argument as written, for `EXPLAIN`.
    pub written: Vec<String>,
    /// Whether each node-id argument is a subquery, whose ids that are not
    /// nodes are skipped; a literal one is an error (#416).
    pub from_query: Vec<bool>,
    /// The constants read when the node runs: each one's parameter, and its
    /// plan. Every other is in `traversal`.
    pub constants: Vec<(&'static str, Arc<LogicalPlan>)>,
    /// The nodes the call leaves out (see [`GraphAlgorithmNode::exclude`]).
    pub exclude: Option<Arc<LogicalPlan>>,
    /// The edges the call leaves out (see
    /// [`GraphAlgorithmNode::exclude_edges`]).
    pub exclude_edges: Option<Arc<LogicalPlan>>,
    /// The two as written, for `EXPLAIN`.
    pub excluded: Excluded,
    /// The source and destination of each edge: column references into
    /// `input`.
    pub source: Expr,
    pub destination: Expr,
    /// The node id type (see [`GraphAlgorithmNode::id_type`]).
    pub id_type: DataType,
    /// The graph's vertex table (see [`GraphAlgorithmNode::vertex_label`]).
    pub vertex_label: Option<String>,
    /// The graph's edge table (its element name): the label of an edge row
    /// in the output's field metadata.
    pub edge_label: String,
    /// The two vertex tables the edges run between, when they are two: then
    /// `vertices` has the keys of both, the source's first, and which table
    /// each is of (see [`super::sides`]).
    pub sides: Option<Sides>,
    schema: DFSchemaRef,
}

impl GraphTraversalNode {
    #[allow(clippy::too_many_arguments)]
    pub fn try_new(
        graph: String,
        traversal: Traversal,
        input: Arc<LogicalPlan>,
        weighted: Option<Arc<LogicalPlan>>,
        vertices: Option<Arc<LogicalPlan>>,
        expressions: Vec<(&'static str, String)>,
        nodes: Vec<Arc<LogicalPlan>>,
        written: Vec<String>,
        from_query: Vec<bool>,
        source: Expr,
        destination: Expr,
        vertex_label: Option<String>,
        edge_label: String,
        sides: Option<Sides>,
    ) -> Result<Self> {
        let id_type = endpoint_id_type(&graph, &input, &source, &destination)?;
        if sides.is_none() {
            check_vertices(&graph, vertices.as_deref())?;
        }
        let spec = traversal.spec();
        let expected = spec.node_params().count();
        if nodes.len() != expected || written.len() != expected || from_query.len() != expected {
            return Err(plan(format!(
                "{}() takes {expected} node-id inputs; got {}",
                spec.name,
                nodes.len()
            )));
        }
        if weighted.is_some() == expressions.is_empty() {
            return Err(plan(format!(
                "{}(): a weighted plan needs its weight expression",
                spec.name
            )));
        }
        for (p, n) in spec.node_params().zip(&nodes) {
            let columns = n.schema().fields().len();
            if columns != p.columns_given(columns) {
                let expected = match p.columns() {
                    1 => "one column",
                    _ => "two columns",
                };
                let of = match p.ty {
                    TraversalParamType::Labels => format!("node ids then {}s", p.label_word()),
                    _ => "node ids".to_string(),
                };
                return Err(plan(format!(
                    "{}({} =>) must be {expected} of {of}; the query returns {columns} \
                     columns",
                    spec.name, p.name
                )));
            }
        }
        let time_type = match (spec.takes_times(), &weighted) {
            (true, Some(w)) => Some(w.schema().field(2).data_type().clone()),
            _ => None,
        };
        let given_type = spec
            .node_params()
            .zip(&nodes)
            .find(|(p, _)| p.ty == TraversalParamType::Labels)
            .map(|(_, n)| n.schema().field(1).data_type().clone())
            .or(time_type);
        let schema = traversal.schema(
            &graph,
            vertex_label.as_deref(),
            &edge_label,
            &id_type,
            given_type.as_ref(),
        );
        let schema = match &sides {
            Some(sides) => sides::labelled(schema, &graph, &traversal, sides),
            None => schema,
        };
        let schema = Arc::new(DFSchema::try_from(schema)?);
        Ok(Self {
            graph,
            traversal,
            input,
            weighted,
            vertices,
            expressions,
            nodes,
            written,
            from_query,
            constants: Vec::new(),
            exclude: None,
            exclude_edges: None,
            excluded: Excluded::default(),
            source,
            destination,
            id_type,
            vertex_label,
            edge_label,
            sides,
            schema,
        })
    }

    /// This node, reading `constants` when it runs.
    pub fn with_constants(mut self, constants: Vec<(&'static str, Arc<LogicalPlan>)>) -> Self {
        self.constants = constants;
        self
    }

    /// This node, leaving out of the graph the nodes `exclude` gives and the
    /// edges `exclude_edges` gives (see
    /// [`GraphAlgorithmNode::with_exclusions`]).
    pub fn with_exclusions(
        mut self,
        exclude: Option<Arc<LogicalPlan>>,
        exclude_edges: Option<Arc<LogicalPlan>>,
        excluded: Excluded,
    ) -> Result<Self> {
        check_exclusions(&self.graph, exclude.as_deref(), exclude_edges.as_deref())?;
        self.exclude = exclude;
        self.exclude_edges = exclude_edges;
        self.excluded = excluded;
        Ok(self)
    }

    /// The positions of the source and destination columns in the input.
    pub fn endpoint_indices(&self) -> Result<(usize, usize)> {
        endpoint_positions(&self.graph, &self.input, &self.source, &self.destination)
    }

    /// The call as SQL would spell it, for `EXPLAIN`.
    pub(crate) fn display_call(&self) -> String {
        self.traversal.display(&self.written, &self.expressions)
    }
}

/// What identifies a traversal node besides its plans and expressions.
type TraversalKey<'a> = (
    &'a String,
    &'a Traversal,
    &'a Vec<(&'static str, String)>,
    &'a Vec<String>,
    &'a Vec<bool>,
    &'a Option<String>,
    &'a String,
    &'a Option<Sides>,
    &'a Excluded,
);

impl GraphTraversalNode {
    fn key(&self) -> TraversalKey<'_> {
        (
            &self.graph,
            &self.traversal,
            &self.expressions,
            &self.written,
            &self.from_query,
            &self.vertex_label,
            &self.edge_label,
            &self.sides,
            &self.excluded,
        )
    }
}

// The schema and id type are derived from the other fields, so equality,
// hashing and order leave them out.
impl PartialEq for GraphTraversalNode {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
            && self.source == other.source
            && self.destination == other.destination
            && self.input == other.input
            && self.weighted == other.weighted
            && self.vertices == other.vertices
            && self.nodes == other.nodes
            && self.constants == other.constants
            && self.exclude == other.exclude
            && self.exclude_edges == other.exclude_edges
    }
}

impl Eq for GraphTraversalNode {}

impl Hash for GraphTraversalNode {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key().hash(state);
        self.source.hash(state);
        self.destination.hash(state);
        self.input.hash(state);
        self.weighted.hash(state);
        self.vertices.hash(state);
        self.nodes.hash(state);
        self.constants.hash(state);
        self.exclude.hash(state);
        self.exclude_edges.hash(state);
    }
}

impl PartialOrd for GraphTraversalNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        match self.key().cmp(&other.key()) {
            Ordering::Equal => {}
            unequal => return Some(unequal),
        }
        match self.source.partial_cmp(&other.source)? {
            Ordering::Equal => {}
            unequal => return Some(unequal),
        }
        match self.destination.partial_cmp(&other.destination)? {
            Ordering::Equal => {}
            unequal => return Some(unequal),
        }
        match self.input.partial_cmp(&other.input)? {
            Ordering::Equal => {}
            unequal => return Some(unequal),
        }
        match self.weighted.partial_cmp(&other.weighted)? {
            Ordering::Equal => {}
            unequal => return Some(unequal),
        }
        match self.vertices.partial_cmp(&other.vertices)? {
            Ordering::Equal => {}
            unequal => return Some(unequal),
        }
        match self.nodes.partial_cmp(&other.nodes)? {
            Ordering::Equal => {}
            unequal => return Some(unequal),
        }
        match self.constants.partial_cmp(&other.constants)? {
            Ordering::Equal => {}
            unequal => return Some(unequal),
        }
        match self.exclude.partial_cmp(&other.exclude)? {
            Ordering::Equal => {}
            unequal => return Some(unequal),
        }
        self.exclude_edges.partial_cmp(&other.exclude_edges)
    }
}

impl UserDefinedLogicalNodeCore for GraphTraversalNode {
    fn name(&self) -> &str {
        "GraphTraversal"
    }

    fn inputs(&self) -> Vec<&LogicalPlan> {
        let mut inputs = vec![self.input.as_ref()];
        inputs.extend(self.weighted.as_deref());
        inputs.extend(self.vertices.as_deref());
        inputs.extend(self.nodes.iter().map(Arc::as_ref));
        inputs.extend(self.constants.iter().map(|(_, plan)| plan.as_ref()));
        inputs.extend(self.exclude.as_deref());
        inputs.extend(self.exclude_edges.as_deref());
        inputs
    }

    fn schema(&self) -> &DFSchemaRef {
        &self.schema
    }

    /// The endpoint columns, so DataFusion keeps them in the input.
    fn expressions(&self) -> Vec<Expr> {
        vec![self.source.clone(), self.destination.clone()]
    }

    fn fmt_for_explain(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "GraphTraversal: graph={}, edges=({}, {}), call={}{}",
            self.graph,
            self.source,
            self.destination,
            self.display_call(),
            self.excluded
        )
    }

    fn with_exprs_and_inputs(&self, exprs: Vec<Expr>, inputs: Vec<LogicalPlan>) -> Result<Self> {
        let [source, destination]: [Expr; 2] = exprs
            .try_into()
            .map_err(|_| plan("GraphTraversal takes two expressions".into()))?;
        let weighted = usize::from(self.weighted.is_some());
        let vertices = usize::from(self.vertices.is_some());
        let excluding =
            usize::from(self.exclude.is_some()) + usize::from(self.exclude_edges.is_some());
        let expected =
            1 + weighted + vertices + self.nodes.len() + self.constants.len() + excluding;
        if inputs.len() != expected {
            return Err(plan(format!(
                "GraphTraversal takes {expected} inputs; got {}",
                inputs.len()
            )));
        }
        let mut inputs = inputs.into_iter().map(Arc::new);
        let input = inputs.next().expect("checked above");
        let weighted = (weighted == 1).then(|| inputs.next().expect("checked above"));
        let vertices = (vertices == 1).then(|| inputs.next().expect("checked above"));
        let nodes: Vec<_> = inputs.by_ref().take(self.nodes.len()).collect();
        let constants = self.constants.iter().map(|(name, _)| *name);
        let constants: Vec<_> = constants.zip(inputs.by_ref()).collect();
        let exclude = self.exclude.as_ref().and_then(|_| inputs.next());
        let exclude_edges = self.exclude_edges.as_ref().and_then(|_| inputs.next());
        Self::try_new(
            self.graph.clone(),
            self.traversal,
            input,
            weighted,
            vertices,
            self.expressions.clone(),
            nodes,
            self.written.clone(),
            self.from_query.clone(),
            source,
            destination,
            self.vertex_label.clone(),
            self.edge_label.clone(),
            self.sides.clone(),
        )?
        .with_constants(constants)
        .with_exclusions(exclude, exclude_edges, self.excluded.clone())
    }

    /// Both endpoints of the first input, every column of the weighted input,
    /// the vertex key, and the columns of each node-id input.
    fn necessary_children_exprs(&self, _output_columns: &[usize]) -> Option<Vec<Vec<usize>>> {
        let (source, destination) = self.endpoint_indices().ok()?;
        let mut needed = vec![source, destination];
        needed.sort_unstable();
        needed.dedup();
        let mut children = vec![needed];
        if let Some(weighted) = &self.weighted {
            children.push((0..weighted.schema().fields().len()).collect());
        }
        if self.vertices.is_some() {
            children.push(match self.sides {
                Some(_) => vec![0, 1],
                None => vec![0],
            });
        }
        let params = self.traversal.spec().node_params().zip(&self.nodes);
        children.extend(params.map(|(p, n)| {
            let columns = n.schema().fields().len();
            (0..p.columns_given(columns)).collect()
        }));
        children.extend(self.constants.iter().map(|_| vec![0]));
        if self.exclude.is_some() {
            children.push(vec![0]);
        }
        if self.exclude_edges.is_some() {
            children.push(vec![0, 1]);
        }
        Some(children)
    }

    /// Filters on the output are about the traversal's rows, not the edges or
    /// the node ids: none moves below.
    fn prevent_predicate_push_down_columns(&self) -> std::collections::HashSet<String> {
        self.schema
            .fields()
            .iter()
            .map(|f| f.name().clone())
            .collect()
    }
}
