//! `UNION ALL` of relations whose schemas have different metadata (URSA-214).
//!
//! A `GRAPH_TABLE`'s schema says which pattern it matched, and its columns
//! what they are (see [`crate::graph::provenance`]). A union of two keeps, in
//! the logical plan, the entries its inputs agree on. DataFusion's physical
//! union keeps every input's, the last one winning, and an aggregate over it
//! fails: "Physical input schema should be the same as the one converted from
//! logical input schema".
//!
//! So before physical planning, such a union is put under a node with the
//! union's own schema, whose operator relabels each batch.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;

use datafusion::arrow::array::{RecordBatch, RecordBatchOptions};
use datafusion::arrow::datatypes::SchemaRef;
use datafusion::common::tree_node::{Transformed, TreeNodeRecursion};
use datafusion::common::DFSchemaRef;
use datafusion::error::{DataFusionError, Result};
use datafusion::execution::{SendableRecordBatchStream, TaskContext};
use datafusion::logical_expr::logical_plan::{Extension, Union};
use datafusion::logical_expr::{
    Expr, LogicalPlan, UserDefinedLogicalNode, UserDefinedLogicalNodeCore,
};
use datafusion::physical_expr::PhysicalExpr;
use datafusion::physical_plan::stream::RecordBatchStreamAdapter;
use datafusion::physical_plan::{
    DisplayAs, DisplayFormatType, ExecutionPlan, ExecutionPlanProperties, PlanProperties,
};
use futures::StreamExt;

/// `plan` with each union whose inputs' metadata differs under a
/// [`UnionSchemaNode`].
pub(crate) fn with_union_schemas(plan: LogicalPlan) -> Result<LogicalPlan> {
    plan.transform_up_with_subqueries(|node| match &node {
        LogicalPlan::Union(union) if metadata_differs(union) => {
            let schema = Arc::clone(&union.schema);
            Ok(Transformed::yes(LogicalPlan::Extension(Extension {
                node: Arc::new(UnionSchemaNode {
                    input: Arc::new(node),
                    schema,
                }),
            })))
        }
        _ => Ok(Transformed::no(node)),
    })
    .map(|plan| plan.data)
}

fn metadata_differs(union: &Union) -> bool {
    union.inputs.iter().any(|input| {
        let schema = input.schema();
        schema.metadata() != union.schema.metadata()
            || schema
                .fields()
                .iter()
                .zip(union.schema.fields())
                .any(|(a, b)| a.metadata() != b.metadata())
    })
}

/// The operator of `node`, if it is a [`UnionSchemaNode`].
pub(crate) fn plan_union_schema(
    node: &dyn UserDefinedLogicalNode,
    inputs: &[Arc<dyn ExecutionPlan>],
) -> Option<Result<Arc<dyn ExecutionPlan>>> {
    let node = node.as_any().downcast_ref::<UnionSchemaNode>()?;
    let schema = Arc::clone(node.schema.inner());
    Some(
        UnionSchemaExec::try_new(Arc::clone(&inputs[0]), schema)
            .map(|exec| Arc::new(exec) as Arc<dyn ExecutionPlan>),
    )
}

/// A union, under the schema the logical plan gives it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct UnionSchemaNode {
    input: Arc<LogicalPlan>,
    schema: DFSchemaRef,
}

impl PartialOrd for UnionSchemaNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        self.input
            .partial_cmp(&other.input)
            .filter(|order| *order != Ordering::Equal || self == other)
    }
}

impl UserDefinedLogicalNodeCore for UnionSchemaNode {
    fn name(&self) -> &str {
        "UnionSchema"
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

    fn prevent_predicate_push_down_columns(&self) -> HashSet<String> {
        HashSet::new()
    }

    fn fmt_for_explain(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "UnionSchema")
    }

    fn with_exprs_and_inputs(&self, _exprs: Vec<Expr>, inputs: Vec<LogicalPlan>) -> Result<Self> {
        let [input] = one(inputs)?;
        Ok(Self {
            input: Arc::new(input),
            schema: Arc::clone(&self.schema),
        })
    }
}

fn one<T>(inputs: Vec<T>) -> Result<[T; 1]> {
    inputs
        .try_into()
        .map_err(|_| DataFusionError::Internal("UnionSchema takes one input".to_string()))
}

/// Its input's batches, under `schema`: the input's, but for metadata.
#[derive(Debug)]
struct UnionSchemaExec {
    input: Arc<dyn ExecutionPlan>,
    schema: SchemaRef,
    properties: Arc<PlanProperties>,
}

impl UnionSchemaExec {
    fn try_new(input: Arc<dyn ExecutionPlan>, schema: SchemaRef) -> Result<Self> {
        let equivalences = input
            .equivalence_properties()
            .clone()
            .with_new_schema(Arc::clone(&schema))?;
        let properties = Arc::new(PlanProperties::new(
            equivalences,
            input.output_partitioning().clone(),
            input.pipeline_behavior(),
            input.boundedness(),
        ));
        Ok(Self {
            input,
            schema,
            properties,
        })
    }
}

impl DisplayAs for UnionSchemaExec {
    fn fmt_as(&self, _t: DisplayFormatType, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "UnionSchemaExec")
    }
}

impl ExecutionPlan for UnionSchemaExec {
    fn name(&self) -> &str {
        "UnionSchemaExec"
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

    /// One batch out per batch in: nothing to gain from more partitions.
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
        let [input] = one(children)?;
        Ok(Arc::new(Self::try_new(input, Arc::clone(&self.schema))?))
    }

    fn execute(
        &self,
        partition: usize,
        context: Arc<TaskContext>,
    ) -> Result<SendableRecordBatchStream> {
        let schema = Arc::clone(&self.schema);
        let relabel = Arc::clone(&schema);
        let batches = self.input.execute(partition, context)?.map(move |batch| {
            let batch = batch?;
            let options = RecordBatchOptions::new().with_row_count(Some(batch.num_rows()));
            RecordBatch::try_new_with_options(
                Arc::clone(&relabel),
                batch.columns().to_vec(),
                &options,
            )
            .map_err(|e| DataFusionError::ArrowError(Box::new(e), None))
        });
        Ok(Box::pin(RecordBatchStreamAdapter::new(schema, batches)))
    }
}
