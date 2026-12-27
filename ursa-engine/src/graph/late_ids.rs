//! Reading an algorithm result's ids only for the rows a limit keeps
//! (URSA-98).
//!
//! `SELECT * FROM pagerank(g) ORDER BY pagerank DESC LIMIT 10` reads ten
//! rows of a result of one row per node, but its `id` column is built for
//! every node: on a graph relabelled for locality (#172), a gather of every
//! id (tens of millions of strings on a large graph) that the sort then
//! throws away but for ten. [`LateIds`] defers it. Where a limit (a top-k
//! sort, a `LIMIT`) is above a [`GraphAlgorithmExec`] with only operators
//! between that carry the `id` column along without reading it, the
//! algorithm gives each row's node number in its place (`UInt32`, the row's
//! number in the whole result: its node's original, first-seen number), and
//! a [`GraphIdsExec`] above the operators reads the ids of the rows that
//! reach it.
//!
//! The rows and their order are what they were. The operators between see
//! the same batches, of the same rows in the same order, with the same values
//! in every column they read: only a column they carry without reading has
//! another type. A top-k sort keeps the rows of its sort keys, ties settled by
//! the order the rows came in, so it keeps the same rows in the same order;
//! a limit keeps the rows of the same positions. Operators that might act on
//! the bytes of a row, such as a full sort that spills, are not passed
//! through, and neither is an operator that reads the `id` column (a sort or
//! a filter on it, a projection that computes from it): the plan is then
//! left as it was. A repartition is passed through only below a top-k sort
//! whose ties are settled by the algorithm's row numbers
//! ([`super::tie_order`], URSA-108): the rows it spreads over partitions
//! reach the sort in no fixed order, and only such a sort keeps the same rows,
//! in the same order, whatever order they come in. (DataFusion puts one
//! under a filter or a computed column that the sort reads; a top-k sort of
//! a result's own columns reads the algorithm's one partition.)

use std::fmt;
use std::sync::{Arc, Mutex};

use datafusion::arrow::array::{new_empty_array, AsArray};
use datafusion::arrow::datatypes::{DataType, SchemaRef, UInt32Type};
use datafusion::arrow::record_batch::RecordBatch;
use datafusion::common::config::ConfigOptions;
use datafusion::common::tree_node::{Transformed, TreeNode, TreeNodeRecursion};
use datafusion::error::{DataFusionError, Result};
use datafusion::execution::TaskContext;
use datafusion::physical_expr::expressions::Column;
use datafusion::physical_expr::utils::collect_columns;
use datafusion::physical_expr::PhysicalExpr;
use datafusion::physical_optimizer::PhysicalOptimizerRule;
use datafusion::physical_plan::coalesce_partitions::CoalescePartitionsExec;
use datafusion::physical_plan::filter::FilterExec;
use datafusion::physical_plan::limit::{GlobalLimitExec, LocalLimitExec};
use datafusion::physical_plan::projection::ProjectionExec;
use datafusion::physical_plan::repartition::RepartitionExec;
use datafusion::physical_plan::replace_children_if_necessary;
use datafusion::physical_plan::sorts::sort::SortExec;
use datafusion::physical_plan::sorts::sort_preserving_merge::SortPreservingMergeExec;
use datafusion::physical_plan::stream::RecordBatchStreamAdapter;
use datafusion::physical_plan::{
    DisplayAs, DisplayFormatType, ExecutionPlan, Partitioning, PlanProperties,
    SendableRecordBatchStream,
};
use futures::{StreamExt, TryStreamExt};

use super::exec::GraphAlgorithmExec;
use super::id_batches::{Column as Rows, GraphRows, Ids};
use super::index::GraphIndex;
use super::tie_order::settled;

/// Where a [`GraphAlgorithmExec`] that gives node numbers leaves the index it
/// ran on, for the [`GraphIdsExec`] above it. It holds the index only while
/// the plan lives, as the plan's own operators do while they run.
#[derive(Debug, Default)]
pub(crate) struct IndexSlot(Mutex<Option<Arc<GraphIndex>>>);

impl IndexSlot {
    /// Leave `index` here.
    pub(crate) fn put(&self, index: Arc<GraphIndex>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(index);
    }

    fn get(&self) -> Option<Arc<GraphIndex>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

/// The physical optimizer rule (see the module docs).
#[derive(Debug)]
pub struct LateIds;

impl PhysicalOptimizerRule for LateIds {
    fn optimize(
        &self,
        plan: Arc<dyn ExecutionPlan>,
        _config: &ConfigOptions,
    ) -> Result<Arc<dyn ExecutionPlan>> {
        // From the top, so the ids are read as high as they can be.
        plan.transform_down(|node| match rewrite(&node)? {
            Some(rewritten) => Ok(Transformed::new(rewritten, true, TreeNodeRecursion::Jump)),
            None => Ok(Transformed::no(node)),
        })
        .map(|t| t.data)
    }

    fn name(&self) -> &str {
        "late_ids"
    }

    fn schema_check(&self) -> bool {
        true
    }
}

/// What an operator between the limit and the algorithm does to the `id`
/// column, at `ids` in its input (one position, or more where a projection
/// repeats it): where it is in its output, or `None` if the operator reads it
/// or is not one the rows can pass through unchanged; and whether it is a
/// limit.
fn carried(node: &Arc<dyn ExecutionPlan>, ids: &[usize]) -> Option<(Vec<usize>, bool)> {
    let reads = |expr: &Arc<dyn PhysicalExpr>| {
        collect_columns(expr)
            .iter()
            .any(|c| ids.contains(&c.index()))
    };
    let same = || Some((ids.to_vec(), node.fetch().is_some()));
    if let Some(sort) = node.downcast_ref::<SortExec>() {
        // A top-k sort only: a full sort may spill, and merge its runs by
        // their sizes in bytes.
        let reads_ids = sort.expr().iter().any(|e| reads(&e.expr));
        return (sort.fetch().is_some() && !reads_ids).then(|| (ids.to_vec(), true));
    }
    if let Some(merge) = node.downcast_ref::<SortPreservingMergeExec>() {
        return (!merge.expr().iter().any(|e| reads(&e.expr)))
            .then(same)
            .flatten();
    }
    if node.downcast_ref::<CoalescePartitionsExec>().is_some()
        || node.downcast_ref::<GlobalLimitExec>().is_some()
    {
        return same();
    }
    if node.downcast_ref::<LocalLimitExec>().is_some() {
        return Some((ids.to_vec(), true));
    }
    // Only below a top-k sort whose ties are settled ([`rewrite`]).
    if let Some(repartition) = node.downcast_ref::<RepartitionExec>() {
        return matches!(repartition.partitioning(), Partitioning::RoundRobinBatch(_))
            .then(same)
            .flatten();
    }
    if let Some(filter) = node.downcast_ref::<FilterExec>() {
        return (filter.projection().is_none() && !reads(filter.predicate()))
            .then(same)
            .flatten();
    }
    if let Some(projection) = node.downcast_ref::<ProjectionExec>() {
        let mut out = Vec::new();
        for (i, e) in projection.expr().iter().enumerate() {
            match e.expr.downcast_ref::<Column>() {
                Some(c) if ids.contains(&c.index()) => out.push(i),
                _ if reads(&e.expr) => return None,
                _ => {}
            }
        }
        // A projection that drops the column: nothing to defer above it.
        return (!out.is_empty()).then_some((out, false));
    }
    None
}

/// `node` with the ids of the algorithm below it read above it, if a limit
/// is between and every operator between carries the `id` column unread.
fn rewrite(node: &Arc<dyn ExecutionPlan>) -> Result<Option<Arc<dyn ExecutionPlan>>> {
    // The operators from `node` down, and the algorithm under them.
    let mut chain = Vec::new();
    let mut at = Arc::clone(node);
    let algorithm = loop {
        if let Some(algorithm) = at.downcast_ref::<GraphAlgorithmExec>() {
            break algorithm;
        }
        let children = at.children();
        if children.len() != 1 {
            return Ok(None);
        }
        let child = Arc::clone(children[0]);
        chain.push(at);
        at = child;
    };
    if chain.is_empty() {
        return Ok(None);
    }
    let Some((numbered, slot)) = algorithm.with_node_numbers()? else {
        return Ok(None);
    };
    // Where the `id` column is above each operator, from the bottom.
    let mut ids = vec![0];
    let mut limited = false;
    // Whether the rows are spread over partitions in no fixed order, until
    // a top-k sort with its ties settled by row numbers (URSA-108) keeps the
    // same rows whatever order they come in.
    let mut spread = false;
    for op in chain.iter().rev() {
        let Some((out, limits)) = carried(op, &ids) else {
            return Ok(None);
        };
        if op.downcast_ref::<RepartitionExec>().is_some() {
            spread = true;
        } else if spread && limits {
            match op.downcast_ref::<SortExec>() {
                Some(sort) if settled(sort) => spread = false,
                _ => return Ok(None),
            }
        }
        ids = out;
        limited |= limits;
    }
    if !limited || spread {
        return Ok(None);
    }
    let graph = algorithm.graph().to_string();
    let mut plan: Arc<dyn ExecutionPlan> = numbered;
    for op in chain.iter().rev() {
        plan = match op.downcast_ref::<ProjectionExec>() {
            // Built afresh: a projection given a new input keeps the schema
            // it computed for the old one.
            Some(projection) => {
                Arc::new(ProjectionExec::try_new(projection.expr().to_vec(), plan)?)
            }
            None => replace_children_if_necessary(Arc::clone(op), vec![plan])?,
        };
    }
    // The columns but the node numbers are what they were.
    let (before, after) = (node.schema(), plan.schema());
    let same = before.fields().len() == after.fields().len()
        && before
            .fields()
            .iter()
            .zip(after.fields())
            .enumerate()
            .all(|(i, (b, a))| match ids.contains(&i) {
                true => a.data_type() == &DataType::UInt32,
                false => a == b,
            });
    if !same {
        return Ok(None);
    }
    Ok(Some(Arc::new(GraphIdsExec {
        input: plan,
        ids,
        slot,
        graph,
        schema: node.schema(),
        properties: Arc::clone(node.properties()),
    })))
}

/// Reads the ids of the node numbers in columns `ids` of its input's rows,
/// which a [`GraphAlgorithmExec`] below gave in place of its `id` column (see
/// the module docs).
#[derive(Debug)]
pub struct GraphIdsExec {
    input: Arc<dyn ExecutionPlan>,
    /// The columns of node numbers.
    ids: Vec<usize>,
    slot: Arc<IndexSlot>,
    graph: String,
    /// The schema of the plan it replaces, with ids.
    schema: SchemaRef,
    /// Those of the plan it replaces: the same rows, in the same order and
    /// partitions.
    properties: Arc<PlanProperties>,
}

impl DisplayAs for GraphIdsExec {
    fn fmt_as(&self, _t: DisplayFormatType, f: &mut fmt::Formatter) -> fmt::Result {
        let names: Vec<&str> = self
            .ids
            .iter()
            .map(|&i| self.schema.field(i).name().as_str())
            .collect();
        write!(
            f,
            "GraphIdsExec: graph={}, ids=[{}]",
            self.graph,
            names.join(", ")
        )
    }
}

impl ExecutionPlan for GraphIdsExec {
    fn name(&self) -> &str {
        "GraphIdsExec"
    }

    fn properties(&self) -> &Arc<PlanProperties> {
        &self.properties
    }

    fn children(&self) -> Vec<&Arc<dyn ExecutionPlan>> {
        vec![&self.input]
    }

    fn maintains_input_order(&self) -> Vec<bool> {
        vec![true]
    }

    fn benefits_from_input_partitioning(&self) -> Vec<bool> {
        vec![false]
    }

    fn apply_expressions(
        &self,
        _f: &mut dyn FnMut(&Arc<dyn PhysicalExpr>) -> Result<TreeNodeRecursion>,
    ) -> Result<TreeNodeRecursion> {
        Ok(TreeNodeRecursion::Continue)
    }

    fn with_new_children(
        self: Arc<Self>,
        mut children: Vec<Arc<dyn ExecutionPlan>>,
    ) -> Result<Arc<dyn ExecutionPlan>> {
        if children.len() != 1 {
            return Err(DataFusionError::Internal(format!(
                "GraphIdsExec has one child; got {}",
                children.len()
            )));
        }
        Ok(Arc::new(Self {
            input: children.remove(0),
            ids: self.ids.clone(),
            slot: Arc::clone(&self.slot),
            graph: self.graph.clone(),
            schema: Arc::clone(&self.schema),
            properties: Arc::clone(&self.properties),
        }))
    }

    fn execute(
        &self,
        partition: usize,
        context: Arc<TaskContext>,
    ) -> Result<SendableRecordBatchStream> {
        let input = self.input.execute(partition, context)?;
        let (ids, slot, schema) = (
            self.ids.clone(),
            Arc::clone(&self.slot),
            Arc::clone(&self.schema),
        );
        let out = Arc::clone(&schema);
        let stream = input
            .map(move |batch| with_ids(batch?, &ids, &slot, &out))
            .map_ok(|batches| futures::stream::iter(batches.into_iter().map(Ok)))
            .try_flatten();
        Ok(Box::pin(RecordBatchStreamAdapter::new(schema, stream)))
    }
}

/// `batch` with the node numbers in columns `ids` read as ids, as `schema`: in
/// several batches if they do not fit one (URSA-45).
fn with_ids(
    batch: RecordBatch,
    ids: &[usize],
    slot: &IndexSlot,
    schema: &SchemaRef,
) -> Result<Vec<RecordBatch>> {
    let index = slot.get();
    let columns = batch.columns().iter();
    let mut columns: Vec<_> = columns.map(|c| Rows::Array(Arc::clone(c))).collect();
    for &i in ids {
        let numbers = batch.column(i).as_primitive::<UInt32Type>();
        columns[i] = match &index {
            _ if numbers.is_empty() => Rows::Array(new_empty_array(schema.field(i).data_type())),
            None => {
                return Err(DataFusionError::Internal(
                    "the ids of a graph result were read before it ran".into(),
                ))
            }
            Some(index) => {
                let topology = &index.topology;
                let nodes: Vec<u32> = numbers
                    .values()
                    .iter()
                    .map(|&n| topology.node_of_original(n))
                    .collect();
                Rows::nodes(nodes)
            }
        };
    }
    let Some(index) = &index else {
        // No rows, or an error above.
        return Ok(vec![RecordBatch::new_empty(Arc::clone(schema))]);
    };
    GraphRows::new(Arc::clone(schema), batch.num_rows(), columns).batches(Ids::of(index))
}
