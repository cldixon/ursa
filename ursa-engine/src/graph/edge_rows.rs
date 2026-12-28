//! An edge table's rows, each with its row number: `element_id(e)` of an
//! edge that a `GRAPH_TABLE` reads by a join (URSA-144).
//!
//! An edge's element id is its row in the edge table, from 0: the number
//! `edges(p)` lists for a searched path. A path search has it from the
//! graph index, which numbers the rows as it reads them. A joined edge is
//! read from the table itself, so its scan is wrapped in an [`EdgeRowsNode`],
//! which reads the table the way the index build does and appends the
//! number as the column [`EDGE_ROW`]:
//!
//! - the scan's partitions are read in order, one after another
//!   ([`super::in_order::InOrder`]), into one partition;
//! - [`super::exec::KeepEdgeOrder`] treats the scan as it treats a graph
//!   node's edges: no round-robin repartition below it, and a sort by
//!   (source, destination) where the plan has no fixed order of its own.
//!
//! So the numbers are those of the index. Nothing moves below the node: a
//! filter there would renumber the rows.

use std::cmp::Ordering;
use std::fmt;
use std::sync::Arc;

use datafusion::arrow::array::{ArrayRef, Int64Array, RecordBatch};
use datafusion::arrow::datatypes::{DataType, Field, Schema, SchemaRef};
use datafusion::common::tree_node::TreeNodeRecursion;
use datafusion::common::{DFSchema, DFSchemaRef};
use datafusion::error::{DataFusionError, Result};
use datafusion::execution::{SendableRecordBatchStream, TaskContext};
use datafusion::logical_expr::{Expr, LogicalPlan, UserDefinedLogicalNodeCore};
use datafusion::physical_expr::{EquivalenceProperties, PhysicalExpr};
use datafusion::physical_plan::stream::RecordBatchStreamAdapter;
use datafusion::physical_plan::{
    DisplayAs, DisplayFormatType, ExecutionPlan, ExecutionPlanProperties, Partitioning,
    PlanProperties,
};

use super::in_order::InOrder;

/// The column an [`EdgeRowsNode`] adds: the row's number in the edge table.
pub(crate) const EDGE_ROW: &str = "__ursa_edge_row";

/// Its input, an edge table's rows, with [`EDGE_ROW`] as a last column.
#[derive(Debug, Clone)]
pub struct EdgeRowsNode {
    pub input: Arc<LogicalPlan>,
    /// The input's source and destination columns, by position.
    pub endpoints: (usize, usize),
    schema: DFSchemaRef,
}

impl EdgeRowsNode {
    pub fn try_new(input: Arc<LogicalPlan>, endpoints: (usize, usize)) -> Result<Self> {
        let from = input.schema();
        let mut fields: Vec<_> = from
            .iter()
            .map(|(qualifier, field)| (qualifier.cloned(), Arc::clone(field)))
            .collect();
        fields.push((None, Arc::new(Field::new(EDGE_ROW, DataType::Int64, false))));
        let schema = DFSchema::new_with_metadata(fields, from.metadata().clone())?;
        Ok(Self {
            input,
            endpoints,
            schema: Arc::new(schema),
        })
    }
}

// The schema is derived from the other fields.
impl PartialEq for EdgeRowsNode {
    fn eq(&self, other: &Self) -> bool {
        self.endpoints == other.endpoints && self.input == other.input
    }
}

impl Eq for EdgeRowsNode {}

impl std::hash::Hash for EdgeRowsNode {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.endpoints.hash(state);
        self.input.hash(state);
    }
}

impl PartialOrd for EdgeRowsNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        match self.endpoints.cmp(&other.endpoints) {
            Ordering::Equal => self.input.partial_cmp(&other.input),
            unequal => Some(unequal),
        }
    }
}

impl UserDefinedLogicalNodeCore for EdgeRowsNode {
    fn name(&self) -> &str {
        "EdgeRows"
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
        write!(f, "EdgeRows")
    }

    fn with_exprs_and_inputs(&self, exprs: Vec<Expr>, inputs: Vec<LogicalPlan>) -> Result<Self> {
        let ([], [input]): ([Expr; 0], [LogicalPlan; 1]) = (
            exprs
                .try_into()
                .map_err(|_| internal("EdgeRows takes no expressions"))?,
            inputs
                .try_into()
                .map_err(|_| internal("EdgeRows takes one input"))?,
        );
        Self::try_new(Arc::new(input), self.endpoints)
    }

    // The defaults keep every column of the input and every filter above
    // the node: a row's number is its place among all the table's rows.
}

fn internal(message: &str) -> DataFusionError {
    DataFusionError::Internal(message.to_string())
}

/// Its input's rows in the order the graph index numbers them, as one
/// partition, each with its number (see the module docs).
#[derive(Debug)]
pub struct EdgeRowsExec {
    input: Arc<dyn ExecutionPlan>,
    /// The input's source and destination columns: what
    /// [`super::exec::KeepEdgeOrder`] sorts by where the input has no order.
    pub(super) endpoints: (usize, usize),
    schema: SchemaRef,
    properties: Arc<PlanProperties>,
}

impl EdgeRowsExec {
    pub fn new(input: Arc<dyn ExecutionPlan>, endpoints: (usize, usize)) -> Self {
        let from = input.schema();
        let mut fields: Vec<Arc<Field>> = from.fields().iter().cloned().collect();
        fields.push(Arc::new(Field::new(EDGE_ROW, DataType::Int64, false)));
        let schema = Arc::new(Schema::new_with_metadata(fields, from.metadata().clone()));
        let properties = Arc::new(PlanProperties::new(
            EquivalenceProperties::new(Arc::clone(&schema)),
            Partitioning::UnknownPartitioning(1),
            input.pipeline_behavior(),
            input.boundedness(),
        ));
        Self {
            input,
            endpoints,
            schema,
            properties,
        }
    }
}

impl DisplayAs for EdgeRowsExec {
    fn fmt_as(&self, _t: DisplayFormatType, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "EdgeRowsExec")
    }
}

impl ExecutionPlan for EdgeRowsExec {
    fn name(&self) -> &str {
        "EdgeRowsExec"
    }

    fn properties(&self) -> &Arc<PlanProperties> {
        &self.properties
    }

    fn children(&self) -> Vec<&Arc<dyn ExecutionPlan>> {
        vec![&self.input]
    }

    /// The partitions are read in order as they are: more of them, dealt
    /// round-robin, would change the order.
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
        children: Vec<Arc<dyn ExecutionPlan>>,
    ) -> Result<Arc<dyn ExecutionPlan>> {
        let [input]: [Arc<dyn ExecutionPlan>; 1] = children
            .try_into()
            .map_err(|_| internal("EdgeRowsExec has one child"))?;
        Ok(Arc::new(Self::new(input, self.endpoints)))
    }

    fn execute(
        &self,
        partition: usize,
        context: Arc<TaskContext>,
    ) -> Result<SendableRecordBatchStream> {
        if partition != 0 {
            return Err(internal("EdgeRowsExec has one partition"));
        }
        let schema = Arc::clone(&self.schema);
        let batches = InOrder::new(&self.input, &context);
        let numbered = futures::stream::unfold(
            (batches, 0_i64, Arc::clone(&schema)),
            |(mut batches, next, schema)| async move {
                let batch = match batches.next().await? {
                    Ok(batch) => batch,
                    Err(e) => return Some((Err(e), (batches, next, schema))),
                };
                let rows = batch.num_rows() as i64;
                let numbers: ArrayRef = Arc::new(Int64Array::from_iter_values(next..next + rows));
                let mut columns = batch.columns().to_vec();
                columns.push(numbers);
                let out = RecordBatch::try_new(Arc::clone(&schema), columns)
                    .map_err(|e| DataFusionError::ArrowError(Box::new(e), None));
                Some((out, (batches, next + rows, schema)))
            },
        );
        Ok(Box::pin(RecordBatchStreamAdapter::new(schema, numbered)))
    }
}
