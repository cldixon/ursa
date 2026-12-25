//! `COPY … TO 'x.json'` writes a NULL as `"key":null` (URSA-216).
//!
//! DataFusion's JSON writer leaves out the keys whose value is NULL, so the
//! rows of one file had different keys, and a column that was NULL in every
//! row was gone. Every row now has every column, as `--format ndjson` prints
//! them and as DuckDB writes them.
//!
//! DataFusion has no option for it, and its sink builds its own serializer.
//! So [`WriteNulls`], a physical optimizer rule, puts [`NullsSink`] in the
//! place of each [`JsonSink`] in a plan: the same sink with [`JsonLines`]
//! for its serializer. Reading JSON is untouched.

use std::fmt;
use std::sync::Arc;

use async_trait::async_trait;
use bytes::Bytes;
use datafusion::arrow::array::RecordBatch;
use datafusion::arrow::datatypes::SchemaRef;
use datafusion::arrow::json::writer::LineDelimited;
use datafusion::arrow::json::WriterBuilder;
use datafusion::common::config::ConfigOptions;
use datafusion::common::runtime::SpawnedTask;
use datafusion::common::tree_node::{Transformed, TransformedResult, TreeNode};
use datafusion::datasource::file_format::json::JsonSink;
use datafusion::datasource::file_format::write::demux::DemuxedStreamReceiver;
use datafusion::datasource::file_format::write::orchestration::spawn_writer_tasks_and_join;
use datafusion::datasource::file_format::write::BatchSerializer;
use datafusion::datasource::physical_plan::{FileSink, FileSinkConfig};
use datafusion::datasource::sink::{DataSink, DataSinkExec};
use datafusion::error::Result;
use datafusion::execution::{SendableRecordBatchStream, TaskContext};
use datafusion::physical_optimizer::PhysicalOptimizerRule;
use datafusion::physical_plan::{DisplayAs, DisplayFormatType, ExecutionPlan};
use object_store::ObjectStore;

/// One JSON object a line, with every column in each.
pub(crate) struct JsonLines;

impl BatchSerializer for JsonLines {
    fn serialize(&self, batch: RecordBatch, _initial: bool) -> Result<Bytes> {
        let mut buffer = Vec::with_capacity(4096);
        let mut writer = WriterBuilder::new()
            .with_explicit_nulls(true)
            .build::<_, LineDelimited>(&mut buffer);
        writer.write(&batch)?;
        Ok(Bytes::from(buffer))
    }
}

/// Puts a [`NullsSink`] in the place of each [`JsonSink`].
#[derive(Debug)]
pub(crate) struct WriteNulls;

impl PhysicalOptimizerRule for WriteNulls {
    fn optimize(
        &self,
        plan: Arc<dyn ExecutionPlan>,
        _config: &ConfigOptions,
    ) -> Result<Arc<dyn ExecutionPlan>> {
        plan.transform_down(|node| {
            let Some(write) = node.downcast_ref::<DataSinkExec>() else {
                return Ok(Transformed::no(node));
            };
            let Some(json) = write.sink().downcast_ref::<JsonSink>() else {
                return Ok(Transformed::no(node));
            };
            let sink = NullsSink(JsonSink::new(
                json.config().clone(),
                json.writer_options().clone(),
            ));
            Ok(Transformed::yes(Arc::new(DataSinkExec::new(
                Arc::clone(write.input()),
                Arc::new(sink),
                write.sort_order().clone(),
            )) as Arc<dyn ExecutionPlan>))
        })
        .data()
    }

    fn name(&self) -> &str {
        "json_nulls"
    }

    fn schema_check(&self) -> bool {
        true
    }
}

/// DataFusion's [`JsonSink`], writing with [`JsonLines`].
#[derive(Debug)]
struct NullsSink(JsonSink);

impl DisplayAs for NullsSink {
    fn fmt_as(&self, t: DisplayFormatType, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt_as(t, f)
    }
}

#[async_trait]
impl FileSink for NullsSink {
    fn config(&self) -> &FileSinkConfig {
        self.0.config()
    }

    async fn spawn_writer_tasks_and_join(
        &self,
        context: &Arc<TaskContext>,
        demux_task: SpawnedTask<Result<()>>,
        file_stream_rx: DemuxedStreamReceiver,
        object_store: Arc<dyn ObjectStore>,
    ) -> Result<u64> {
        let options = self.0.writer_options();
        spawn_writer_tasks_and_join(
            context,
            Arc::new(JsonLines),
            options.compression.into(),
            options.compression_level,
            object_store,
            demux_task,
            file_stream_rx,
        )
        .await
    }
}

#[async_trait]
impl DataSink for NullsSink {
    fn schema(&self) -> &SchemaRef {
        self.0.schema()
    }

    async fn write_all(
        &self,
        data: SendableRecordBatchStream,
        context: &Arc<TaskContext>,
    ) -> Result<u64> {
        FileSink::write_all(self, data, context).await
    }
}
