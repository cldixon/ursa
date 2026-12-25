//! A query's rows with the schema they have.
//!
//! `DataFrame::schema` is the schema of the statement as it was read, before
//! the analyzer coerces types: there `CASE WHEN c THEN 'x' ELSE name END` is
//! `Utf8`, its first branch, and `CASE WHEN c THEN 7 ELSE 1.5 END` is `Int64`.
//! The plan that runs makes them `Utf8View` and `Float64`. A writer given the
//! first schema and the second's rows labels one type as another, and the
//! reader sees garbled text or other numbers (URSA-228). So whatever keeps or
//! writes a result's rows takes their schema from here.

use std::sync::Arc;

use datafusion::arrow::datatypes::{Field, Schema, SchemaRef};
use datafusion::arrow::record_batch::RecordBatch;
use datafusion::error::Result;
use datafusion::physical_plan;
use datafusion::prelude::DataFrame;

/// Run `frame`: every row, and their schema. The names and the metadata
/// (`ursa.role`, `ursa.pattern`) are the statement's, the types the rows'.
pub async fn collect(frame: DataFrame) -> Result<(SchemaRef, Vec<RecordBatch>)> {
    let read = Arc::clone(frame.schema().inner());
    let context = Arc::new(frame.task_ctx());
    let plan = frame.create_physical_plan().await?;
    let schema = as_run(&read, &plan.schema());
    Ok((schema, physical_plan::collect(plan, context).await?))
}

/// `read`, a statement's schema, with the types of `run`, its plan's.
fn as_run(read: &Schema, run: &Schema) -> SchemaRef {
    debug_assert_eq!(read.fields().len(), run.fields().len());
    let fields: Vec<Field> = read
        .fields()
        .iter()
        .zip(run.fields())
        .map(|(read, run)| {
            Field::new(
                read.name(),
                run.data_type().clone(),
                read.is_nullable() || run.is_nullable(),
            )
            .with_metadata(read.metadata().clone())
        })
        .collect();
    Arc::new(Schema::new_with_metadata(fields, read.metadata().clone()))
}
