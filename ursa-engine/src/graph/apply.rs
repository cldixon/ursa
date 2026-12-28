//! A graph function in a `LATERAL` join: one call per row of the tables
//! before it (URSA-131).
//!
//! ```sql
//! SELECT h.code, max(c.size) AS largest
//! FROM hubs h, LATERAL component_sizes(flights, exclude => h.id) c
//! GROUP BY h.code;
//! ```
//!
//! "Close each hub in turn" is a call per row whose arguments read that row.
//! A `LATERAL GRAPH_TABLE (…)` whose pattern reads the tables before it is
//! the same: a match per row (URSA-34).
//! DataFusion plans the lateral side as a subquery whose outer references
//! (`h.id`) it cannot pull out of a graph node, so it cannot turn the join
//! into a plain one. [`GraphApplyRule`], an analyzer rule, finds such a join
//! (inner or left, the lateral side holding a graph node) and replaces it with
//! a [`GraphApplyNode`]: the left side as its input, and the lateral side kept
//! whole as a template.
//!
//! [`GraphApplyExec`] reads the left side, and for each distinct tuple of the
//! columns the template refers to, puts the tuple's values in place of the
//! references and runs the template as a query of its own, in the same
//! session (so every call shares the graph's cached index: only the call's
//! own work is repeated). Each left row is then joined to its tuple's rows,
//! in the left side's order, the join's `ON` condition kept as a filter; a
//! `LEFT JOIN LATERAL` keeps a left row with no rows, with NULLs.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use datafusion::arrow::array::{new_null_array, Array, ArrayRef, BooleanArray, UInt32Array};
use datafusion::arrow::compute::{
    concat_batches, filter_record_batch, lexsort_to_indices, take, take_record_batch, SortColumn,
    SortOptions,
};
use datafusion::arrow::datatypes::SchemaRef;
use datafusion::arrow::record_batch::RecordBatch;
use datafusion::common::config::ConfigOptions;
use datafusion::common::tree_node::{Transformed, TreeNode, TreeNodeRecursion};
use datafusion::common::{Column, DFSchemaRef, ScalarValue};
use datafusion::error::{DataFusionError, Result};
use datafusion::execution::context::SessionState;
use datafusion::execution::TaskContext;
use datafusion::logical_expr::{
    Expr, Extension, JoinType, LogicalPlan, UserDefinedLogicalNode, UserDefinedLogicalNodeCore,
};
use datafusion::optimizer::AnalyzerRule;
use datafusion::physical_expr::{EquivalenceProperties, PhysicalExpr};
use datafusion::physical_plan::execution_plan::{Boundedness, EmissionType};
use datafusion::physical_plan::stream::RecordBatchStreamAdapter;
use datafusion::physical_plan::{
    collect, DisplayAs, DisplayFormatType, ExecutionPlan, Partitioning, PlanProperties,
    SendableRecordBatchStream,
};
use futures::TryStreamExt;

use super::id_batches::{batches_as, concat_fitting, rows_fitting};
use super::node::{GraphAlgorithmNode, GraphTraversalNode};
use super::partition_split::EdgeSplit;
use crate::notices::without_repeats;

/// The lateral side of a join: one call per distinct tuple of the left
/// side's columns it refers to. See the module docs.
#[derive(Debug, Clone)]
pub struct GraphApplyNode {
    /// The left side of the join.
    pub input: Arc<LogicalPlan>,
    /// The lateral side, with its outer references (`h.id`) left in place.
    pub template: Arc<LogicalPlan>,
    /// The left side's columns the template refers to, each once.
    pub outer: Vec<Column>,
    /// Inner or left.
    pub join_type: JoinType,
    /// The join's `ON` condition, over the join's columns.
    pub filter: Option<Expr>,
    /// The join's columns: the left side's, then the lateral side's.
    pub schema: DFSchemaRef,
    /// For a call's `partition =>` (URSA-169, see [`super::partition`]), the
    /// partition as written: the left side is its distinct values, run in
    /// their order. `None` for a `LATERAL` join, whose left rows keep theirs.
    pub partition: Option<String>,
}

impl GraphApplyNode {
    /// The node `plan` is, if it is one.
    pub(crate) fn of(plan: &LogicalPlan) -> Option<&Self> {
        match plan {
            LogicalPlan::Extension(Extension { node }) => node.as_any().downcast_ref(),
            _ => None,
        }
    }

    /// The graph call the template makes, as `EXPLAIN` shows it.
    fn call(&self) -> String {
        let mut call = String::new();
        let _ = self.template.apply(|node| {
            if let LogicalPlan::Extension(Extension { node }) = node {
                let any = node.as_any();
                if any.is::<GraphAlgorithmNode>()
                    || any.is::<GraphTraversalNode>()
                    || any.is::<super::schema_metadata::SchemaMetadataNode>()
                {
                    call = format!("{}", Displayed(node.as_ref()));
                    return Ok(TreeNodeRecursion::Stop);
                }
            }
            Ok(TreeNodeRecursion::Continue)
        });
        call
    }

    fn outer_text(&self) -> String {
        let names: Vec<String> = self.outer.iter().map(|c| c.flat_name()).collect();
        names.join(", ")
    }

    /// How `EXPLAIN` names the node and its runs.
    fn heading(&self) -> String {
        match &self.partition {
            Some(p) => format!("once per value of partition => {p}, in order"),
            None => format!("{} join, for each ({})", self.join_type, self.outer_text()),
        }
    }
}

/// A user-defined node as `EXPLAIN` writes it.
struct Displayed<'a>(&'a dyn UserDefinedLogicalNode);

impl fmt::Display for Displayed<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.0.fmt_for_explain(f)
    }
}

impl PartialEq for GraphApplyNode {
    fn eq(&self, other: &Self) -> bool {
        self.input == other.input
            && self.template == other.template
            && self.outer == other.outer
            && self.join_type == other.join_type
            && self.filter == other.filter
            && self.partition == other.partition
    }
}

impl Eq for GraphApplyNode {}

impl Hash for GraphApplyNode {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.input.hash(state);
        self.template.hash(state);
        self.outer.hash(state);
        self.join_type.hash(state);
        self.filter.hash(state);
        self.partition.hash(state);
    }
}

impl PartialOrd for GraphApplyNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        match self.input.partial_cmp(&other.input)? {
            Ordering::Equal => {}
            unequal => return Some(unequal),
        }
        match self.template.partial_cmp(&other.template)? {
            Ordering::Equal => {}
            unequal => return Some(unequal),
        }
        match self.outer.partial_cmp(&other.outer)? {
            Ordering::Equal => {}
            unequal => return Some(unequal),
        }
        match self.join_type.partial_cmp(&other.join_type)? {
            Ordering::Equal => {}
            unequal => return Some(unequal),
        }
        match self.filter.partial_cmp(&other.filter)? {
            Ordering::Equal => {}
            unequal => return Some(unequal),
        }
        self.partition.partial_cmp(&other.partition)
    }
}

impl UserDefinedLogicalNodeCore for GraphApplyNode {
    fn name(&self) -> &str {
        "GraphApply"
    }

    fn inputs(&self) -> Vec<&LogicalPlan> {
        vec![self.input.as_ref()]
    }

    fn schema(&self) -> &DFSchemaRef {
        &self.schema
    }

    fn expressions(&self) -> Vec<Expr> {
        Vec::new()
    }

    fn fmt_for_explain(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "GraphApply: {}: {}", self.heading(), self.call())?;
        if let Some(filter) = &self.filter {
            write!(f, ", on {filter}")?;
        }
        Ok(())
    }

    fn with_exprs_and_inputs(&self, exprs: Vec<Expr>, inputs: Vec<LogicalPlan>) -> Result<Self> {
        if !exprs.is_empty() {
            return Err(DataFusionError::Internal(
                "GraphApply takes no expressions".into(),
            ));
        }
        let [input]: [LogicalPlan; 1] = inputs
            .try_into()
            .map_err(|_| DataFusionError::Internal("GraphApply takes one input".into()))?;
        Ok(Self {
            input: Arc::new(input),
            ..self.clone()
        })
    }

    /// Every column of the left side: each is an output column, and the
    /// template and the filter read some.
    fn necessary_children_exprs(&self, _output_columns: &[usize]) -> Option<Vec<Vec<usize>>> {
        Some(vec![(0..self.input.schema().fields().len()).collect()])
    }

    /// A filter above is about the joined rows: none moves below.
    fn prevent_predicate_push_down_columns(&self) -> std::collections::HashSet<String> {
        self.schema
            .fields()
            .iter()
            .map(|f| f.name().clone())
            .collect()
    }
}

/// Turns a lateral join whose lateral side holds a graph node into a
/// [`GraphApplyNode`] (see the module docs).
#[derive(Debug, Default)]
pub struct GraphApplyRule;

impl AnalyzerRule for GraphApplyRule {
    fn analyze(&self, plan: LogicalPlan, _config: &ConfigOptions) -> Result<LogicalPlan> {
        plan.transform_up_with_subqueries(|node| {
            let LogicalPlan::Join(join) = &node else {
                return Ok(Transformed::no(node));
            };
            if !matches!(join.join_type, JoinType::Inner | JoinType::Left)
                || !join.on.is_empty()
                || !holds_graph_node(&join.right)
            {
                return Ok(Transformed::no(node));
            }
            // The lateral side's outer references, and the subqueries that
            // hold them unwrapped: the template runs as a query of its own.
            let mut outer: Vec<Column> = Vec::new();
            let template = Arc::unwrap_or_clone(Arc::clone(&join.right))
                .transform_up(|plan| match plan {
                    LogicalPlan::Subquery(subquery) => {
                        for e in &subquery.outer_ref_columns {
                            if let Expr::OuterReferenceColumn(_, c) = e {
                                if !outer.contains(c) {
                                    outer.push(c.clone());
                                }
                            }
                        }
                        Ok(Transformed::yes(Arc::unwrap_or_clone(subquery.subquery)))
                    }
                    other => Ok(Transformed::no(other)),
                })?
                .data;
            // Not lateral, or it reads something other than the left side.
            if outer.is_empty()
                || outer
                    .iter()
                    .any(|c| join.left.schema().index_of_column(c).is_err())
            {
                return Ok(Transformed::no(node));
            }
            let apply = GraphApplyNode {
                input: Arc::clone(&join.left),
                template: Arc::new(template),
                outer,
                join_type: join.join_type,
                filter: join.filter.clone(),
                schema: Arc::clone(&join.schema),
                partition: None,
            };
            Ok(Transformed::yes(LogicalPlan::Extension(Extension {
                node: Arc::new(apply),
            })))
        })
        .map(|t| t.data)
    }

    fn name(&self) -> &str {
        "graph_apply"
    }
}

/// Whether `plan` holds a graph function's node under a subquery with outer
/// references: a lateral call.
pub(crate) fn holds_graph_node(plan: &LogicalPlan) -> bool {
    let mut found = false;
    let _ = plan.apply(|node| {
        if let LogicalPlan::Subquery(s) = node {
            if !s.outer_ref_columns.is_empty() {
                let _ = s.subquery.apply(|inner| {
                    if let LogicalPlan::Extension(Extension { node }) = inner {
                        let any = node.as_any();
                        if any.is::<GraphAlgorithmNode>()
                            || any.is::<GraphTraversalNode>()
                            || any.is::<super::schema_metadata::SchemaMetadataNode>()
                        {
                            found = true;
                            return Ok(TreeNodeRecursion::Stop);
                        }
                    }
                    Ok(TreeNodeRecursion::Continue)
                });
            }
        }
        Ok(if found {
            TreeNodeRecursion::Stop
        } else {
            TreeNodeRecursion::Continue
        })
    });
    found
}

/// Runs a [`GraphApplyNode`]: the template once per distinct tuple of the
/// left side's outer columns.
pub struct GraphApplyExec {
    input: Arc<dyn ExecutionPlan>,
    template: Arc<LogicalPlan>,
    /// Each outer column and its position in the left side's rows.
    outer: Vec<(Column, usize)>,
    join_type: JoinType,
    filter: Option<Expr>,
    /// The join's columns, as planned.
    join_schema: DFSchemaRef,
    schema: SchemaRef,
    /// The session the calls are planned in.
    state: Arc<SessionState>,
    /// Whether the left rows run in the order of their outer columns (a
    /// `partition =>`), not as they come.
    ordered: bool,
    display: String,
    properties: Arc<PlanProperties>,
}

impl fmt::Debug for GraphApplyExec {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_struct("GraphApplyExec")
            .field("display", &self.display)
            .finish()
    }
}

impl GraphApplyExec {
    /// The exec of `node`, over the planned left side `input`, its calls
    /// planned in `state`.
    pub fn try_new(
        node: &GraphApplyNode,
        input: Arc<dyn ExecutionPlan>,
        state: &SessionState,
    ) -> Result<Self> {
        let left = node.input.schema();
        let outer = node
            .outer
            .iter()
            .map(|c| Ok((c.clone(), left.index_of_column(c)?)))
            .collect::<Result<Vec<_>>>()?;
        let schema: SchemaRef = Arc::new(node.schema.as_arrow().clone());
        let properties = Arc::new(PlanProperties::new(
            EquivalenceProperties::new(Arc::clone(&schema)),
            Partitioning::UnknownPartitioning(1),
            EmissionType::Final,
            Boundedness::Bounded,
        ));
        let mut display = format!("GraphApplyExec: {}: {}", node.heading(), node.call());
        if let Some(filter) = &node.filter {
            display.push_str(&format!(", on {filter}"));
        }
        Ok(Self {
            input,
            template: Arc::clone(&node.template),
            outer,
            join_type: node.join_type,
            filter: node.filter.clone(),
            join_schema: Arc::clone(&node.schema),
            schema,
            state: Arc::new(state.clone()),
            ordered: node.partition.is_some(),
            display,
            properties,
        })
    }
}

impl DisplayAs for GraphApplyExec {
    fn fmt_as(&self, _t: DisplayFormatType, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}", self.display)
    }
}

impl ExecutionPlan for GraphApplyExec {
    fn name(&self) -> &str {
        "GraphApplyExec"
    }

    fn apply_expressions(
        &self,
        _f: &mut dyn FnMut(&Arc<dyn PhysicalExpr>) -> Result<TreeNodeRecursion>,
    ) -> Result<TreeNodeRecursion> {
        Ok(TreeNodeRecursion::Continue)
    }

    /// The left side is read whole, in order.
    fn benefits_from_input_partitioning(&self) -> Vec<bool> {
        vec![false]
    }

    fn properties(&self) -> &Arc<PlanProperties> {
        &self.properties
    }

    fn children(&self) -> Vec<&Arc<dyn ExecutionPlan>> {
        vec![&self.input]
    }

    fn with_new_children(
        self: Arc<Self>,
        children: Vec<Arc<dyn ExecutionPlan>>,
    ) -> Result<Arc<dyn ExecutionPlan>> {
        let [input]: [Arc<dyn ExecutionPlan>; 1] = children
            .try_into()
            .map_err(|_| DataFusionError::Internal("GraphApplyExec has one child".into()))?;
        Ok(Arc::new(Self {
            input,
            template: Arc::clone(&self.template),
            outer: self.outer.clone(),
            join_type: self.join_type,
            filter: self.filter.clone(),
            join_schema: Arc::clone(&self.join_schema),
            schema: Arc::clone(&self.schema),
            state: Arc::clone(&self.state),
            ordered: self.ordered,
            display: self.display.clone(),
            properties: Arc::clone(&self.properties),
        }))
    }

    fn execute(
        &self,
        partition: usize,
        context: Arc<TaskContext>,
    ) -> Result<SendableRecordBatchStream> {
        if partition != 0 {
            return Err(DataFusionError::Internal(format!(
                "GraphApplyExec has one partition; asked for {partition}"
            )));
        }
        let run = Run {
            input: Arc::clone(&self.input),
            template: Arc::clone(&self.template),
            outer: self.outer.clone(),
            join_type: self.join_type,
            filter: self.filter.clone(),
            join_schema: Arc::clone(&self.join_schema),
            schema: Arc::clone(&self.schema),
            state: Arc::clone(&self.state),
            ordered: self.ordered,
        };
        let schema = Arc::clone(&self.schema);
        let stream = futures::stream::once(async move { run.run(context).await })
            .map_ok(|batches| futures::stream::iter(batches.into_iter().map(Ok)))
            .try_flatten();
        Ok(Box::pin(RecordBatchStreamAdapter::new(schema, stream)))
    }
}

/// What one execution needs.
struct Run {
    input: Arc<dyn ExecutionPlan>,
    template: Arc<LogicalPlan>,
    outer: Vec<(Column, usize)>,
    join_type: JoinType,
    filter: Option<Expr>,
    join_schema: DFSchemaRef,
    schema: SchemaRef,
    state: Arc<SessionState>,
    ordered: bool,
}

impl Run {
    async fn run(self, context: Arc<TaskContext>) -> Result<Vec<RecordBatch>> {
        let left = collect(Arc::clone(&self.input), Arc::clone(&context)).await?;
        let left_schema = self.input.schema();
        let left = concat_batches(&left_schema, &left)?;
        // A partition's values run in order, NULLs (none, as planned) last.
        let left = match self.ordered {
            true => {
                let keys: Vec<SortColumn> = self
                    .outer
                    .iter()
                    .map(|(_, i)| SortColumn {
                        values: Arc::clone(left.column(*i)),
                        options: Some(SortOptions {
                            descending: false,
                            nulls_first: false,
                        }),
                    })
                    .collect();
                let order = lexsort_to_indices(&keys, None)?;
                take_record_batch(&left, &order)?
            }
            false => left,
        };
        let n_left = left.num_columns();
        let right_fields = &self.schema.fields()[n_left..];
        // What every call says, such as that it was given no source
        // (URSA-244), is said once.
        let (config, _repeating) = without_repeats(context.session_config().clone());
        let context = Arc::new(TaskContext::new(
            context.task_id(),
            context.session_id(),
            config,
            context.scalar_functions().clone(),
            context.higher_order_functions().clone(),
            context.aggregate_functions().clone(),
            context.window_functions().clone(),
            context.runtime_env(),
        ));
        // A partition's edges are read once for its runs (URSA-231).
        let mut split = match self.ordered && left.num_rows() > 1 {
            true => EdgeSplit::plan(&self.template, &self.state, &context)
                .await
                .unwrap_or(None),
            false => None,
        };
        // The template's rows per distinct tuple, run once each, in the
        // order the tuples first come.
        let mut results: HashMap<Vec<ScalarValue>, Vec<RecordBatch>> = HashMap::new();
        let mut tuple_of: Vec<Vec<ScalarValue>> = Vec::with_capacity(left.num_rows());
        for row in 0..left.num_rows() {
            let tuple = self
                .outer
                .iter()
                .map(|(_, i)| ScalarValue::try_from_array(left.column(*i), row))
                .collect::<Result<Vec<_>>>()?;
            if !results.contains_key(&tuple) {
                let run = match (&split, tuple.as_slice()) {
                    (Some(split), [value]) => split.call(value, &context).await.ok(),
                    _ => None,
                };
                let batch = match run {
                    Some(batches) => typed(&batches, right_fields)?,
                    // Too many edges to keep, or an error, which the call
                    // over its own edges gives: these runs each read theirs.
                    None => {
                        split = None;
                        self.call(&tuple, right_fields, &context).await?
                    }
                };
                results.insert(tuple.clone(), batch);
            }
            tuple_of.push(tuple);
        }
        let filter = match &self.filter {
            Some(f) => Some(
                self.state
                    .create_physical_expr(f.clone(), self.join_schema.as_ref())?,
            ),
            None => None,
        };
        let mut out = Vec::new();
        for (row, tuple) in tuple_of.iter().enumerate() {
            let mut joins = false;
            // The left row is repeated beside each of the call's: as many at
            // a time as its strings fit.
            let most = rows_fitting(&left.slice(row, 1));
            let parts = results[tuple].iter().flat_map(|right| {
                let n = right.num_rows();
                (0..n)
                    .step_by(most)
                    .map(move |at| right.slice(at, most.min(n - at)))
            });
            for right in parts {
                let n = right.num_rows();
                let picks = UInt32Array::from(vec![row as u32; n]);
                let mut columns: Vec<ArrayRef> = left
                    .columns()
                    .iter()
                    .map(|c| take(c.as_ref(), &picks, None))
                    .collect::<std::result::Result<_, _>>()?;
                columns.extend(right.columns().iter().cloned());
                let joined = RecordBatch::try_new(Arc::clone(&self.schema), columns)?;
                let joined = match &filter {
                    Some(f) => {
                        let keep = f.evaluate(&joined)?.into_array(joined.num_rows())?;
                        let keep = keep
                            .as_any()
                            .downcast_ref::<BooleanArray>()
                            .ok_or_else(|| {
                                DataFusionError::Plan(
                                    "a LATERAL join's ON condition must be a boolean".into(),
                                )
                            })?
                            .clone();
                        filter_record_batch(&joined, &keep)?
                    }
                    None => joined,
                };
                if joined.num_rows() > 0 {
                    joins = true;
                    out.push(joined);
                }
            }
            // A left join keeps the row, with NULLs for the call.
            if !joins && self.join_type == JoinType::Left {
                let picks = UInt32Array::from(vec![row as u32]);
                let mut columns: Vec<ArrayRef> = left
                    .columns()
                    .iter()
                    .map(|c| take(c.as_ref(), &picks, None))
                    .collect::<std::result::Result<_, _>>()?;
                columns.extend(
                    right_fields
                        .iter()
                        .map(|f| new_null_array(f.data_type(), 1)),
                );
                out.push(RecordBatch::try_new(Arc::clone(&self.schema), columns)?);
            }
        }
        // Batches of the session's size, not one per left row.
        if out.is_empty() {
            return Ok(Vec::new());
        }
        // Joined first into as few as their strings fit (URSA-45).
        let size = context.session_config().batch_size().max(1);
        Ok(concat_fitting(&self.schema, out)?
            .iter()
            .flat_map(|all| {
                (0..all.num_rows())
                    .step_by(size)
                    .map(|at| all.slice(at, size.min(all.num_rows() - at)))
            })
            .collect())
    }

    /// The template's rows with `tuple` in place of its outer references,
    /// as columns of the types `fields` gives.
    async fn call(
        &self,
        tuple: &[ScalarValue],
        fields: &[datafusion::arrow::datatypes::FieldRef],
        context: &Arc<TaskContext>,
    ) -> Result<Vec<RecordBatch>> {
        let value = |c: &Column| {
            self.outer
                .iter()
                .position(|(o, _)| o == c)
                .map(|i| tuple[i].clone())
        };
        let plan = Arc::unwrap_or_clone(Arc::clone(&self.template))
            .transform_up_with_subqueries(|node| {
                node.map_expressions(|e| {
                    e.transform_up(|e| match e {
                        Expr::OuterReferenceColumn(field, c) => match value(&c) {
                            Some(v) => {
                                let v = match v.data_type() == *field.data_type() {
                                    true => v,
                                    false => v.cast_to(field.data_type())?,
                                };
                                Ok(Transformed::yes(Expr::Literal(v, None)))
                            }
                            None => Ok(Transformed::no(Expr::OuterReferenceColumn(field, c))),
                        },
                        other => Ok(Transformed::no(other)),
                    })
                })
            })?
            .data;
        let physical = self.state.create_physical_plan(&plan).await?;
        let batches = collect(physical, Arc::clone(context)).await?;
        typed(&batches, fields)
    }
}

/// A call's rows as columns of the types `fields`, as the join planned them;
/// joined into as few batches as their strings fit (URSA-45).
fn typed(
    batches: &[RecordBatch],
    fields: &[datafusion::arrow::datatypes::FieldRef],
) -> Result<Vec<RecordBatch>> {
    let schema = Arc::new(datafusion::arrow::datatypes::Schema::new(fields.to_vec()));
    let mut typed = Vec::with_capacity(batches.len());
    for batch in batches {
        typed.extend(batches_as(&schema, batch)?);
    }
    concat_fitting(&schema, typed)
}
