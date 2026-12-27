//! One evaluation of a shared CTE, replayed to each of its readers.
//!
//! An [`Evaluation`] runs the CTE's plan. Each of its partitions has a log of
//! the batches it has given so far; a [`SharedCteExec`] reads the logs from
//! the start, at its own pace, whichever other readers there are.
//!
//! **Nobody waits for another reader.** There is no task that produces the
//! rows. A reader that has come to the end of a partition's log runs the
//! CTE's plan itself, for one more batch, and adds it to the log. While the
//! plan has nothing ready, whatever wakes it wakes every reader that has
//! asked for that partition, and any of them goes on. So a reader that is
//! never read, stops early (a `LIMIT`) or is dropped holds up no other, and
//! no more of the CTE is run than its furthest reader has asked for.
//!
//! **Partitions nobody reads** are never run. An operator in the CTE's plan
//! in which each partition waits for the others would wait for ever, so the
//! CTE is planned without the one there is (see
//! `planner_fixes::partly_read_rules`).
//!
//! **Memory.** The log is kept until the query ends, as a reader may yet
//! start. Its bytes are reserved in the session's memory pool, a buffer that
//! several batches are slices of once. When the pool refuses, or is more than
//! half full and the log holds a sixteenth of it, the
//! partition's log moves to a file on disk (all of it that is in memory, each
//! time), and readers read it from there. Without a disk to spill to, the
//! query fails with the pool's error.

use std::fmt;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::task::{Context, Poll, Wake, Waker};

use datafusion::arrow::array::UInt32Array;
use datafusion::arrow::datatypes::{FieldRef, Schema, SchemaRef};
use datafusion::arrow::record_batch::RecordBatch;
use datafusion::common::config::ConfigOptions;
use datafusion::common::tree_node::{Transformed, TransformedResult, TreeNode, TreeNodeRecursion};
use datafusion::common::utils::memory::RecordBatchMemoryCounter;
use datafusion::common::{ColumnStatistics, Statistics};
use datafusion::error::{DataFusionError, Result};
use datafusion::execution::memory_pool::{
    MemoryConsumer, MemoryLimit, MemoryPool, MemoryReservation,
};
use datafusion::execution::{SpillFile, TaskContext};
use datafusion::physical_expr::{EquivalenceProperties, PhysicalExpr};
use datafusion::physical_optimizer::PhysicalOptimizerRule;
use datafusion::physical_plan::coop::cooperative;
use datafusion::physical_plan::execution_plan::SchedulingType;
use datafusion::physical_plan::metrics::{
    BaselineMetrics, ExecutionPlanMetricsSet, MetricsSet, SpillMetrics,
};
use datafusion::physical_plan::{
    DisplayAs, DisplayFormatType, ExecutionPlan, ExecutionPlanProperties, PlanProperties,
    RecordBatchStream, SendableRecordBatchStream, SpillManager, StatisticsArgs, StatisticsContext,
};
use futures::{Stream, StreamExt};

use crate::graph::row_field;

/// A shared CTE's plan, and the rows it has given.
#[derive(Debug)]
pub(super) struct Evaluation {
    name: String,
    input: Arc<dyn ExecutionPlan>,
    partitions: Vec<Partition>,
    /// Whether the rows are an algorithm's, in its order, in one partition
    /// ([`crate::graph::in_own_order`]).
    in_function_order: bool,
    /// What was spilled.
    metrics: ExecutionPlanMetricsSet,
}

impl Evaluation {
    pub(super) fn new(
        name: String,
        input: Arc<dyn ExecutionPlan>,
        in_function_order: bool,
    ) -> Self {
        let partitions = input.output_partitioning().partition_count();
        Self {
            name,
            input,
            partitions: (0..partitions).map(|_| Partition::default()).collect(),
            in_function_order,
            metrics: ExecutionPlanMetricsSet::new(),
        }
    }
}

/// One partition of an [`Evaluation`].
#[derive(Default)]
struct Partition {
    log: Mutex<Log>,
    /// Held by the reader that is running the plan. Never waited for: see
    /// [`Turn`].
    source: Mutex<Source>,
    /// A reader found `source` taken, and is to be woken when it is free.
    refused: AtomicBool,
    readers: Arc<Readers>,
}

impl fmt::Debug for Partition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Partition({} batches)", self.log().batches)
    }
}

#[derive(Default)]
enum Source {
    #[default]
    NotStarted,
    Running(SendableRecordBatchStream),
    Ended,
}

/// The readers waiting for a partition's next batch.
#[derive(Default)]
struct Readers(Mutex<Vec<Waker>>);

impl Readers {
    fn add(&self, waker: &Waker) {
        let mut waiting = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if !waiting.iter().any(|w| w.will_wake(waker)) {
            waiting.push(waker.clone());
        }
    }

    fn wake_all(&self) {
        let waiting = std::mem::take(&mut *self.0.lock().unwrap_or_else(|e| e.into_inner()));
        waiting.into_iter().for_each(Waker::wake);
    }
}

impl Wake for Readers {
    fn wake(self: Arc<Self>) {
        self.wake_all();
    }

    fn wake_by_ref(self: &Arc<Self>) {
        self.wake_all();
    }
}

/// The batches of a partition so far, in order.
#[derive(Default)]
struct Log {
    chunks: Vec<Chunk>,
    /// How many batches the chunks hold.
    batches: usize,
    end: Option<End>,
    memory: Option<Memory>,
}

enum Chunk {
    /// Batch number `at`.
    Batch { at: usize, batch: RecordBatch },
    /// The batches from number `from` up to `to`.
    Spilled {
        from: usize,
        to: usize,
        file: Arc<dyn SpillFile>,
    },
}

impl Chunk {
    fn end(&self) -> usize {
        match self {
            Chunk::Batch { at, .. } => at + 1,
            Chunk::Spilled { to, .. } => *to,
        }
    }
}

#[derive(Clone)]
enum End {
    Complete,
    Failed(Arc<DataFusionError>),
}

/// What accounts for the batches held in memory, and writes them to disk.
struct Memory {
    /// The pool the reservation is of.
    pool: Arc<dyn MemoryPool>,
    reservation: MemoryReservation,
    counter: RecordBatchMemoryCounter,
    spill: SpillManager,
}

/// What a log has for a reader.
enum Next {
    Batch(RecordBatch),
    Spilled {
        file: Arc<dyn SpillFile>,
        from: usize,
        to: usize,
    },
    End(End),
    /// Nothing yet.
    More,
}

impl Log {
    /// What comes at batch number `at`.
    fn next(&self, at: usize) -> Next {
        let chunk = self.chunks.partition_point(|chunk| chunk.end() <= at);
        match (self.chunks.get(chunk), &self.end) {
            (Some(Chunk::Batch { batch, .. }), _) => Next::Batch(batch.clone()),
            (Some(Chunk::Spilled { from, to, file }), _) => Next::Spilled {
                file: Arc::clone(file),
                from: *from,
                to: *to,
            },
            (None, Some(end)) => Next::End(end.clone()),
            (None, None) => Next::More,
        }
    }

    /// Add `batch`, moving the log to disk if there is no memory for it.
    fn push(&mut self, batch: RecordBatch) -> Result<()> {
        let memory = self.memory.as_mut().ok_or_else(|| {
            DataFusionError::Internal("a shared CTE's log was not started".to_string())
        })?;
        let at = self.batches;
        let bytes = memory.counter.count_batch(&batch);
        let refused = memory.reservation.try_grow(bytes).err();
        self.chunks.push(Chunk::Batch { at, batch });
        self.batches += 1;
        // A log moves to disk before the pool is full, too: an operator that
        // cannot spill (an aggregate over the CTE's readers) asks for its
        // memory after the logs have theirs, and would be refused the little
        // it needs.
        let crowded = match memory.pool.memory_limit() {
            MemoryLimit::Finite(limit) => {
                // Not a log that holds little of it: a file for each batch
                // would free nothing.
                memory.pool.reserved() > limit / 2 && memory.reservation.size() >= limit / 16
            }
            _ => false,
        };
        if refused.is_none() && !crowded {
            return Ok(());
        }
        let from = self
            .chunks
            .iter()
            .rposition(|chunk| matches!(chunk, Chunk::Spilled { .. }))
            .map_or(0, |last| last + 1);
        let held: Vec<RecordBatch> = self.chunks[from..]
            .iter()
            .filter_map(|chunk| match chunk {
                Chunk::Batch { batch, .. } => Some(batch.clone()),
                Chunk::Spilled { .. } => None,
            })
            .collect();
        let file = match memory
            .spill
            .spill_record_batch_and_finish(&held, "shared CTE")
        {
            Ok(Some(file)) => file,
            // What to do about it is in the pool's error. A log that was not
            // refused stays in memory.
            Ok(None) => return refused.map_or(Ok(()), Err),
            Err(e) => {
                return refused.map_or(Ok(()), |refused| {
                    Err(refused.context(format!(
                    "a common table expression read more than once cannot be spilled to disk ({e})"
                )))
                })
            }
        };
        let to = self.batches;
        self.chunks.truncate(from);
        self.chunks.push(Chunk::Spilled {
            from: to - held.len(),
            to,
            file,
        });
        memory.reservation.free();
        memory.counter = RecordBatchMemoryCounter::new();
        Ok(())
    }

    fn fail(&mut self, error: DataFusionError) {
        self.end.get_or_insert(End::Failed(Arc::new(error)));
    }
}

/// The right to run a partition's plan. Given up, it wakes the readers that
/// may go on: all of them if there is something new in the log, or if one was
/// refused the turn meanwhile. That one said so before it looked again and
/// was refused again, so either it is seen here or it got the turn.
struct Turn<'a> {
    partition: &'a Partition,
    source: Option<MutexGuard<'a, Source>>,
    news: bool,
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        drop(self.source.take());
        let refused = self.partition.refused.swap(false, Ordering::SeqCst);
        if self.news || refused || std::thread::panicking() {
            self.partition.readers.wake_all();
        }
    }
}

impl Partition {
    fn log(&self) -> MutexGuard<'_, Log> {
        self.log.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The turn to run the plan, if no reader has it. The caller is among the
    /// waiting already.
    fn turn(&self) -> Option<Turn<'_>> {
        let source = match self.source.try_lock() {
            Err(TryLockError::WouldBlock) => {
                self.refused.store(true, Ordering::SeqCst);
                self.source.try_lock()
            }
            source => source,
        };
        let source = match source {
            Ok(source) => source,
            Err(TryLockError::WouldBlock) => return None,
            Err(TryLockError::Poisoned(e)) => {
                self.log().fail(DataFusionError::Execution(
                    "a common table expression panicked while it was evaluated".to_string(),
                ));
                e.into_inner()
            }
        };
        Some(Turn {
            partition: self,
            source: Some(source),
            news: false,
        })
    }

    /// Run the plan until there is something at batch number `at`, or nothing
    /// more is ready.
    fn advance(
        &self,
        evaluation: &Evaluation,
        number: usize,
        at: usize,
        context: &Arc<TaskContext>,
        cx: &mut Context<'_>,
    ) -> Poll<()> {
        self.readers.add(cx.waker());
        let Some(mut turn) = self.turn() else {
            return Poll::Pending;
        };
        // Another reader may have been here since the log was read.
        if !matches!(self.log().next(at), Next::More) {
            return Poll::Ready(());
        }
        let source = turn.source.as_mut().expect("held until dropped");
        if matches!(**source, Source::NotStarted) {
            let mut log = self.log();
            log.memory = Some(Memory {
                pool: Arc::clone(context.memory_pool()),
                reservation: MemoryConsumer::new(format!("SharedCte[{}]", evaluation.name))
                    .with_can_spill(true)
                    .register(context.memory_pool()),
                counter: RecordBatchMemoryCounter::new(),
                spill: SpillManager::new(
                    context.runtime_env(),
                    SpillMetrics::new(&evaluation.metrics, number),
                    evaluation.input.schema(),
                )
                .with_compression_type(context.session_config().spill_compression()),
            });
            drop(log);
            match evaluation.input.execute(number, Arc::clone(context)) {
                Ok(stream) => **source = Source::Running(stream),
                Err(e) => {
                    self.log().fail(e);
                    **source = Source::Ended;
                }
            }
        }
        let waker = Waker::from(Arc::clone(&self.readers));
        let mut wakes_all = Context::from_waker(&waker);
        let polled = match &mut **source {
            Source::Running(stream) => stream.poll_next_unpin(&mut wakes_all),
            Source::NotStarted | Source::Ended => Poll::Ready(None),
        };
        let Poll::Ready(item) = polled else {
            return Poll::Pending;
        };
        let mut log = self.log();
        match item {
            Some(Ok(batch)) if batch.num_rows() == 0 => {}
            Some(Ok(batch)) => {
                if let Err(e) = log.push(batch) {
                    log.fail(e);
                }
            }
            Some(Err(e)) => log.fail(e),
            None => {
                log.end.get_or_insert(End::Complete);
            }
        }
        if log.end.is_some() {
            **source = Source::Ended;
        }
        drop(log);
        turn.news = true;
        Poll::Ready(())
    }
}

/// One reference to a shared CTE: every row of it, from an [`Evaluation`]
/// that all the references read.
///
/// The CTE's plan is a finished one, and the optimizer's rules see a leaf: a
/// rule that sorts, filters or repartitions an operator's input may change
/// the operator for it. When they are done, [`Reveal`] makes the plan a child
/// of one of the references, for `EXPLAIN` to draw it and its metrics once.
#[derive(Debug, Clone)]
pub struct SharedCteExec {
    evaluation: Arc<Evaluation>,
    readers: usize,
    /// Whether the CTE's plan is to be drawn here.
    first: bool,
    /// Whether it is a child already.
    shown: bool,
    /// Whether each row's number is given as a last column.
    numbered: bool,
    statistics: Arc<Statistics>,
    properties: Arc<PlanProperties>,
    metrics: ExecutionPlanMetricsSet,
}

impl SharedCteExec {
    pub(super) fn new(evaluation: Arc<Evaluation>, readers: usize, first: bool) -> Self {
        let input = &evaluation.input;
        let statistics = StatisticsContext::new()
            .compute(input.as_ref(), &StatisticsArgs::new())
            .unwrap_or_else(|_| Arc::new(Statistics::new_unknown(&input.schema())));
        let properties = PlanProperties::clone(input.properties())
            .with_scheduling_type(SchedulingType::Cooperative);
        Self {
            readers,
            first,
            shown: false,
            numbered: false,
            statistics,
            properties: Arc::new(properties),
            metrics: ExecutionPlanMetricsSet::new(),
            evaluation,
        }
    }

    /// Whether the rows are an algorithm's, in its order.
    pub(crate) fn in_function_order(&self) -> bool {
        self.evaluation.in_function_order
    }

    /// This reader with each row's number in that order as a last column,
    /// for ties to be settled by (`graph::tie_order`).
    pub(crate) fn with_row_numbers(&self) -> Option<Self> {
        if !self.in_function_order() || self.numbered {
            return None;
        }
        let of = self.schema();
        let fields = of.fields().iter().cloned();
        let fields: Vec<FieldRef> = fields.chain([Arc::new(row_field())]).collect();
        let schema = Arc::new(Schema::new_with_metadata(fields, of.metadata().clone()));
        let mut statistics = Statistics::clone(&self.statistics);
        statistics
            .column_statistics
            .push(ColumnStatistics::new_unknown());
        let properties = PlanProperties::clone(&self.properties)
            .with_eq_properties(EquivalenceProperties::new(schema));
        Some(Self {
            numbered: true,
            statistics: Arc::new(statistics),
            properties: Arc::new(properties),
            metrics: ExecutionPlanMetricsSet::new(),
            ..self.clone()
        })
    }
}

impl DisplayAs for SharedCteExec {
    fn fmt_as(&self, t: DisplayFormatType, f: &mut fmt::Formatter) -> fmt::Result {
        match t {
            DisplayFormatType::TreeRender => {
                writeln!(f, "cte={}", self.evaluation.name)?;
                writeln!(f, "readers={}", self.readers)
            }
            _ => {
                write!(
                    f,
                    "SharedCteExec: cte={}, readers={}",
                    self.evaluation.name, self.readers
                )?;
                if !self.first {
                    write!(f, " (its plan is drawn at another reader)")?;
                }
                Ok(())
            }
        }
    }
}

impl ExecutionPlan for SharedCteExec {
    fn name(&self) -> &str {
        "SharedCteExec"
    }

    fn properties(&self) -> &Arc<PlanProperties> {
        &self.properties
    }

    fn children(&self) -> Vec<&Arc<dyn ExecutionPlan>> {
        if self.shown {
            vec![&self.evaluation.input]
        } else {
            Vec::new()
        }
    }

    fn apply_expressions(
        &self,
        _f: &mut dyn FnMut(&Arc<dyn PhysicalExpr>) -> Result<TreeNodeRecursion>,
    ) -> Result<TreeNodeRecursion> {
        Ok(TreeNodeRecursion::Continue)
    }

    /// The plan is one for every reader: no other is taken.
    fn with_new_children(
        self: Arc<Self>,
        _children: Vec<Arc<dyn ExecutionPlan>>,
    ) -> Result<Arc<dyn ExecutionPlan>> {
        Ok(self)
    }

    /// The same rows at each step of a recursive query.
    fn reset_state(self: Arc<Self>) -> Result<Arc<dyn ExecutionPlan>> {
        Ok(self)
    }

    fn execute(
        &self,
        partition: usize,
        context: Arc<TaskContext>,
    ) -> Result<SendableRecordBatchStream> {
        if partition >= self.evaluation.partitions.len() {
            return Err(DataFusionError::Internal(format!(
                "SharedCteExec has no partition {partition}"
            )));
        }
        Ok(Box::pin(cooperative(Reader {
            evaluation: Arc::clone(&self.evaluation),
            schema: self.schema(),
            metrics: BaselineMetrics::new(&self.metrics, partition),
            partition,
            context,
            at: 0,
            numbers: self.numbered.then_some(0),
            file: None,
            done: false,
        })))
    }

    fn metrics(&self) -> Option<MetricsSet> {
        let mut metrics = self.metrics.clone_inner();
        if self.shown {
            for metric in self.evaluation.metrics.clone_inner().iter() {
                metrics.push(Arc::clone(metric));
            }
        }
        Some(metrics)
    }

    fn statistics_from_inputs(
        &self,
        _input_stats: &[Arc<Statistics>],
        args: &StatisticsArgs,
    ) -> Result<Arc<Statistics>> {
        Ok(match args.partition() {
            None => Arc::clone(&self.statistics),
            Some(_) => Arc::new(Statistics::new_unknown(&self.schema())),
        })
    }
}

/// The physical optimizer rule, run last, that makes each shared CTE's plan a
/// child of its first reader.
#[derive(Debug)]
pub(crate) struct Reveal;

impl PhysicalOptimizerRule for Reveal {
    fn optimize(
        &self,
        plan: Arc<dyn ExecutionPlan>,
        _config: &ConfigOptions,
    ) -> Result<Arc<dyn ExecutionPlan>> {
        plan.transform_down(|node| {
            Ok(match node.downcast_ref::<SharedCteExec>() {
                Some(reader) if reader.first => {
                    let shown = SharedCteExec {
                        shown: true,
                        ..reader.clone()
                    };
                    Transformed::new(Arc::new(shown) as _, true, TreeNodeRecursion::Jump)
                }
                _ => Transformed::no(node),
            })
        })
        .data()
    }

    fn name(&self) -> &str {
        "ursa_reveal_shared_ctes"
    }

    fn schema_check(&self) -> bool {
        true
    }
}

/// One reader's way through one partition's log.
struct Reader {
    evaluation: Arc<Evaluation>,
    schema: SchemaRef,
    metrics: BaselineMetrics,
    partition: usize,
    context: Arc<TaskContext>,
    /// The number of the batch it wants next.
    at: usize,
    /// The number of the next row, if they are asked for.
    numbers: Option<u32>,
    file: Option<SpilledChunk>,
    done: bool,
}

/// A chunk being read from disk.
struct SpilledChunk {
    stream: SendableRecordBatchStream,
    /// The number of the batch the stream gives next.
    next: usize,
    to: usize,
}

impl Reader {
    fn poll_batch(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<RecordBatch>>> {
        let evaluation = Arc::clone(&self.evaluation);
        let partition = &evaluation.partitions[self.partition];
        loop {
            if let Some(file) = &mut self.file {
                match file.stream.poll_next_unpin(cx) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(Some(batch)) => {
                        let batch = batch?;
                        let number = file.next;
                        file.next += 1;
                        // Batches it had from memory before they were spilled.
                        if number < self.at {
                            continue;
                        }
                        self.at += 1;
                        return Poll::Ready(Ok(Some(batch)));
                    }
                    Poll::Ready(None) if file.next == file.to => self.file = None,
                    Poll::Ready(None) => {
                        return Poll::Ready(Err(DataFusionError::Internal(format!(
                            "a spilled common table expression ended at batch {} of {}",
                            file.next, file.to
                        ))))
                    }
                }
            }
            let next = partition.log().next(self.at);
            match next {
                Next::Batch(batch) => {
                    self.at += 1;
                    return Poll::Ready(Ok(Some(batch)));
                }
                Next::Spilled { file, from, to } => {
                    let spill = SpillManager::new(
                        self.context.runtime_env(),
                        // Reading counts nothing.
                        SpillMetrics::new(&ExecutionPlanMetricsSet::new(), self.partition),
                        evaluation.input.schema(),
                    );
                    self.file = Some(SpilledChunk {
                        stream: spill.read_spill_as_stream(file, None)?,
                        next: from,
                        to,
                    });
                }
                Next::End(End::Complete) => return Poll::Ready(Ok(None)),
                Next::End(End::Failed(e)) => {
                    return Poll::Ready(Err(DataFusionError::Shared(e)));
                }
                Next::More => {
                    let advanced =
                        partition.advance(&evaluation, self.partition, self.at, &self.context, cx);
                    if advanced.is_pending() {
                        return Poll::Pending;
                    }
                }
            }
        }
    }
}

/// `batch` with the numbers of its rows, from `next` on, under `schema`.
fn number(batch: &RecordBatch, next: &mut u32, schema: &SchemaRef) -> Result<RecordBatch> {
    let rows = u32::try_from(batch.num_rows()).ok();
    let end = rows
        .and_then(|rows| next.checked_add(rows))
        .ok_or_else(|| {
            DataFusionError::Internal("a function gave more rows than there are nodes".to_string())
        })?;
    let mut columns = batch.columns().to_vec();
    columns.push(Arc::new(UInt32Array::from_iter_values(*next..end)));
    *next = end;
    Ok(RecordBatch::try_new(Arc::clone(schema), columns)?)
}

impl Stream for Reader {
    type Item = Result<RecordBatch>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.done {
            return Poll::Ready(None);
        }
        let polled = self.poll_batch(cx).map(Result::transpose);
        let reader = &mut *self;
        let polled = match (polled, &mut reader.numbers) {
            (Poll::Ready(Some(Ok(batch))), Some(next)) => {
                Poll::Ready(Some(number(&batch, next, &reader.schema)))
            }
            (polled, _) => polled,
        };
        if matches!(polled, Poll::Ready(None | Some(Err(_)))) {
            self.done = true;
        }
        self.metrics.record_poll(polled)
    }
}

impl RecordBatchStream for Reader {
    fn schema(&self) -> SchemaRef {
        Arc::clone(&self.schema)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;

    use datafusion::arrow::array::{AsArray, Int64Array};
    use datafusion::arrow::datatypes::{DataType, Field, Int64Type};
    use datafusion::execution::runtime_env::RuntimeEnvBuilder;
    use datafusion::physical_expr::Partitioning;
    use datafusion::physical_plan::execution_plan::{Boundedness, EmissionType};
    use datafusion::physical_plan::stream::RecordBatchStreamAdapter;
    use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

    use super::*;

    /// A plan of one partition whose batches a test sends.
    struct Sent {
        batches: Mutex<Option<UnboundedReceiver<Result<RecordBatch>>>>,
        runs: AtomicUsize,
        properties: Arc<PlanProperties>,
    }

    impl fmt::Debug for Sent {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("Sent")
        }
    }

    impl DisplayAs for Sent {
        fn fmt_as(&self, _: DisplayFormatType, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("Sent")
        }
    }

    impl ExecutionPlan for Sent {
        fn name(&self) -> &str {
            "Sent"
        }
        fn properties(&self) -> &Arc<PlanProperties> {
            &self.properties
        }
        fn children(&self) -> Vec<&Arc<dyn ExecutionPlan>> {
            Vec::new()
        }
        fn apply_expressions(
            &self,
            _: &mut dyn FnMut(&Arc<dyn PhysicalExpr>) -> Result<TreeNodeRecursion>,
        ) -> Result<TreeNodeRecursion> {
            Ok(TreeNodeRecursion::Continue)
        }
        fn with_new_children(
            self: Arc<Self>,
            _: Vec<Arc<dyn ExecutionPlan>>,
        ) -> Result<Arc<dyn ExecutionPlan>> {
            Ok(self)
        }
        fn execute(&self, _: usize, _: Arc<TaskContext>) -> Result<SendableRecordBatchStream> {
            self.runs.fetch_add(1, Ordering::SeqCst);
            let mut batches = self.batches.lock().unwrap().take().expect("run once");
            let batches = futures::stream::poll_fn(move |cx| batches.poll_recv(cx));
            let batches = batches.inspect(|b| {
                if matches!(b, Ok(b) if b.num_rows() == 13) {
                    panic!("an unlucky batch");
                }
            });
            Ok(Box::pin(RecordBatchStreamAdapter::new(
                self.schema(),
                batches,
            )))
        }
    }

    fn batch(rows: std::ops::Range<i64>) -> RecordBatch {
        let column = Arc::new(Int64Array::from_iter_values(rows));
        RecordBatch::try_new(schema(), vec![column]).unwrap()
    }

    fn schema() -> SchemaRef {
        Arc::new(Schema::new(vec![Field::new("a", DataType::Int64, false)]))
    }

    fn shared() -> (
        UnboundedSender<Result<RecordBatch>>,
        Arc<Sent>,
        SharedCteExec,
    ) {
        let (sender, batches) = unbounded_channel();
        let input = Arc::new(Sent {
            batches: Mutex::new(Some(batches)),
            runs: AtomicUsize::new(0),
            properties: Arc::new(PlanProperties::new(
                EquivalenceProperties::new(schema()),
                Partitioning::UnknownPartitioning(1),
                EmissionType::Incremental,
                Boundedness::Bounded,
            )),
        });
        let evaluation = Evaluation::new("l".into(), Arc::clone(&input) as _, false);
        let mut exec = SharedCteExec::new(Arc::new(evaluation), 2, true);
        exec.shown = true;
        (sender, input, exec)
    }

    fn values(batch: &RecordBatch) -> Vec<i64> {
        batch
            .column(0)
            .as_primitive::<Int64Type>()
            .values()
            .to_vec()
    }

    async fn all(stream: SendableRecordBatchStream) -> Result<Vec<i64>> {
        let batches: Vec<_> = stream.collect().await;
        let mut rows = Vec::new();
        for batch in batches {
            rows.extend(values(&batch?));
        }
        Ok(rows)
    }

    async fn soon<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::time::timeout(Duration::from_secs(60), future)
            .await
            .expect("a reader waits for ever")
    }

    #[tokio::test]
    async fn a_reader_goes_on_when_the_one_that_ran_the_plan_is_dropped() {
        let (sender, input, exec) = shared();
        let context = Arc::new(TaskContext::default());
        let mut first = exec.execute(0, Arc::clone(&context)).unwrap();
        let second = exec.execute(0, Arc::clone(&context)).unwrap();
        let never_read = exec.execute(0, Arc::clone(&context)).unwrap();
        // Both wait, the second for what the first asked for.
        let waker = futures::task::noop_waker();
        let mut idle = Context::from_waker(&waker);
        assert!(first.poll_next_unpin(&mut idle).is_pending());
        let second = tokio::spawn(all(second));
        tokio::task::yield_now().await;
        drop(first);
        for i in 0..5 {
            sender.send(Ok(batch(i * 10..i * 10 + 10))).unwrap();
            tokio::task::yield_now().await;
        }
        drop(sender);
        let expected: Vec<i64> = (0..50).collect();
        assert_eq!(soon(second).await.unwrap().unwrap(), expected);
        // One that starts when all is over has every row too.
        assert_eq!(soon(all(never_read)).await.unwrap(), expected);
        let late = exec.execute(0, context).unwrap();
        assert_eq!(soon(all(late)).await.unwrap(), expected);
        assert_eq!(input.runs.load(Ordering::SeqCst), 1);
    }

    /// Many readers at once, some dropped on the way: a lost wake-up hangs.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn readers_on_many_threads_all_have_every_row() {
        for round in 0..300 {
            let (sender, _, exec) = shared();
            let context = Arc::new(TaskContext::default());
            let readers: Vec<_> = (0..8)
                .map(|i| {
                    let mut stream = exec.execute(0, Arc::clone(&context)).unwrap();
                    tokio::spawn(async move {
                        if i % 3 == 2 {
                            for _ in 0..round % 5 {
                                stream.next().await;
                            }
                            return None;
                        }
                        Some(all(stream).await.unwrap())
                    })
                })
                .collect();
            let producer = tokio::spawn(async move {
                for i in 0..20 {
                    sender.send(Ok(batch(i..i + 1))).unwrap();
                    if i % 4 == round % 4 {
                        tokio::task::yield_now().await;
                    }
                }
            });
            for reader in readers {
                if let Some(rows) = soon(reader).await.unwrap() {
                    assert_eq!(rows, (0..20).collect::<Vec<i64>>());
                }
            }
            producer.await.unwrap();
        }
    }

    #[tokio::test]
    async fn an_error_reaches_every_reader() {
        let (sender, _, exec) = shared();
        let context = Arc::new(TaskContext::default());
        sender.send(Ok(batch(0..3))).unwrap();
        let error = DataFusionError::Execution("no such luck".into());
        sender.send(Err(error)).unwrap();
        for _ in 0..2 {
            let mut stream = exec.execute(0, Arc::clone(&context)).unwrap();
            assert_eq!(
                values(&soon(stream.next()).await.unwrap().unwrap()),
                [0, 1, 2]
            );
            let error = soon(stream.next()).await.unwrap().unwrap_err();
            assert!(error.to_string().contains("no such luck"), "{error}");
            assert!(soon(stream.next()).await.is_none());
        }
    }

    #[tokio::test]
    async fn a_panic_is_an_error_to_the_other_readers() {
        let (sender, _, exec) = shared();
        let context = Arc::new(TaskContext::default());
        let other = tokio::spawn(all(exec.execute(0, Arc::clone(&context)).unwrap()));
        tokio::task::yield_now().await;
        sender.send(Ok(batch(0..13))).unwrap();
        let first = tokio::spawn(all(exec.execute(0, Arc::clone(&context)).unwrap()));
        let ended = [soon(first).await, soon(other).await];
        assert_eq!(ended.iter().filter(|e| e.is_err()).count(), 1);
        let told = ended.into_iter().find_map(|e| e.ok()).unwrap().unwrap_err();
        assert!(told.to_string().contains("panicked"), "{told}");
    }

    /// Readers at every distance from the end of the log while it is moved to
    /// disk again and again.
    #[tokio::test]
    async fn readers_have_every_row_of_a_log_moved_to_disk() {
        let (sender, _, exec) = shared();
        let runtime = RuntimeEnvBuilder::new().with_memory_limit(20_000, 1.0);
        let runtime = Arc::new(runtime.build().unwrap());
        let context = Arc::new(TaskContext::default().with_runtime(Arc::clone(&runtime)));
        let mut readers: Vec<_> = (0..4)
            .map(|_| (exec.execute(0, Arc::clone(&context)).unwrap(), Vec::new()))
            .collect();
        for i in 0..60i64 {
            sender.send(Ok(batch(i * 100..i * 100 + 100))).unwrap();
            for (behind, (stream, rows)) in readers.iter_mut().enumerate() {
                if i % (behind as i64 + 1) == 0 {
                    rows.extend(values(&soon(stream.next()).await.unwrap().unwrap()));
                }
            }
        }
        drop(sender);
        for (stream, mut rows) in readers {
            rows.extend(soon(all(stream)).await.unwrap());
            assert_eq!(rows, (0..6000).collect::<Vec<i64>>());
        }
        assert!(exec.metrics().unwrap().spill_count().unwrap() > 1);
        assert!(runtime.memory_pool.reserved() <= 20_000);
        drop(exec);
        assert_eq!(runtime.memory_pool.reserved(), 0);
    }
}
