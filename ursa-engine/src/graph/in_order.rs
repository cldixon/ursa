//! Reading a plan's partitions in parallel, and its batches in partition
//! order (#351).
//!
//! An index build interns its edges in the order the plan's partitions give
//! them, partition 0 first: that order numbers the nodes (see
//! [`super::exec`]). Reading the partitions one after another kept that
//! order, but left one core decoding: a filtered view over a large Parquet
//! file spent its build in zstd decompression on one thread while the other
//! scan workers waited.
//!
//! [`InOrder`] runs every partition as its own task, so they decode at once,
//! and hands their batches on in exactly the order a serial read gives:
//! every batch of partition 0, then every batch of partition 1, and so on.
//! Which batches a partition produces does not depend on when it runs (the
//! session turns off file-scan work stealing), so the index built from them
//! is the one a serial read builds, node numbering and all.
//!
//! A partition ahead of the one being read keeps its batches until their
//! turn comes, within a read-ahead budget for all of them; past that it
//! waits. The partition being read can always hand on a batch or two, so
//! the read never waits on batches that are themselves waiting for it.
//!
//! The budget is memory the build holds on top of the index it builds, so it
//! is bounded on purpose (#385, N45). Unless `ursa.build_read_ahead` is `SET`,
//! it is [`READ_AHEAD_PER_PARTITION`] (256 MiB) per partition of the plan, at
//! most [`MAX_READ_AHEAD`] (4 GiB) and at most an eighth of the memory
//! available to the process (see [`default_read_ahead`]): 1 GiB from 4
//! partitions (one per core, as a rule), 4 GiB from 16, unless memory is
//! short. The cap was 1 GiB until round 9 of the Bluesky benchmark: on 16
//! cores (EC2 r7g.4xlarge, 2.4B edges) the reader then waited 17.7 s of a
//! 23.4 s read for rows to decode, and with 4 GiB it waited 0.2 s of 7.7 s
//! (8 GiB was no faster), for 4.7 GB more peak memory. Each partition but the one being read
//! needs room to decode ahead, or it waits and the one being read decodes
//! alone; less than 1 GiB slowed a 96M-edge build on 4 cores by about 10%
//! (512 MiB) to 13% (256 MiB), and more did not speed it up, since then
//! interning, not decoding, is what the build waits on. So a plan of fewer
//! partitions gets less, and a machine short of memory gets less, at that
//! cost in time. `SET ursa.build_read_ahead = 0` reads the partitions one
//! after another, holding nothing ahead.
//!
//! In the browser (wasm32) there is no runtime to spawn on, and a plan with
//! one partition gains nothing from a task: both are read serially, on the
//! task that polls the reader.
//!
//! A build reads its scan in small units (URSA-70, [`in_units`]): the file
//! scan under the build's plan is split into byte ranges of about
//! [`UNIT_BYTES`] of file, a row group or two of Parquet, rather than one
//! range per partition of the session. A row group belongs to the range its
//! middle falls in, and the ranges follow one another through the files in
//! the order the partitions did, so the rows come in the order they always
//! did. Only a window of [`window`] units (twice the cores) decodes at once,
//! the one being read first: a unit's task starts when the one `window`
//! before it has been read. With a few large partitions, the partitions
//! ahead filled the read-ahead within their first rows and waited, so the
//! scan decoded about one partition at a time; small units ahead of the one
//! being read finish within the read-ahead and are read soon after. What
//! the read holds is still at most the read-ahead, plus a batch in hand and
//! the row group being decoded for each of the `window` units.

use std::sync::Arc;

use datafusion::arrow::record_batch::RecordBatch;
use datafusion::common::config::ConfigOptions;
use datafusion::datasource::physical_plan::FileScanConfig;
use datafusion::datasource::source::DataSourceExec;
use datafusion::error::Result;
use datafusion::execution::TaskContext;
use datafusion::physical_plan::filter::FilterExec;
use datafusion::physical_plan::projection::ProjectionExec;
use datafusion::physical_plan::replace_children_if_necessary;
use datafusion::physical_plan::{
    ExecutionPlan, ExecutionPlanProperties, SendableRecordBatchStream,
};
use datafusion::prelude::SessionConfig;
use futures::StreamExt;

/// About how many bytes of file one unit of a build's scan reads (see
/// [`in_units`]): a row group or two of a Parquet file as most writers cut
/// them.
pub(crate) const UNIT_BYTES: u64 = 32 << 20;

/// How many units of a scan decode at once: twice the cores, so each core
/// has a unit to decode while the one being read is handed on.
pub(crate) fn window() -> usize {
    2 * std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// `plan` with the file scan under it split into units of about `unit`
/// bytes of file ([`UNIT_BYTES`] in a build), for [`InOrder`] to read a
/// window of at a time (see the module docs); `plan` itself where that is
/// not sure to give the same rows in the same order. That is when `plan` is not a file scan under
/// only projections and filters, when anything in it stops early (a limit),
/// when the scan's files are grouped by partition values, or when the split
/// is not the old ranges cut finer, in order (a scan that keeps a declared
/// sort order splits otherwise).
pub(crate) fn in_units(
    plan: &Arc<dyn ExecutionPlan>,
    config: &ConfigOptions,
    unit: u64,
) -> Arc<dyn ExecutionPlan> {
    split_scan(plan, config, unit).unwrap_or_else(|| Arc::clone(plan))
}

/// [`in_units`]: `None` to keep `plan`.
fn split_scan(
    plan: &Arc<dyn ExecutionPlan>,
    config: &ConfigOptions,
    unit: u64,
) -> Option<Arc<dyn ExecutionPlan>> {
    if plan.fetch().is_some() {
        return None;
    }
    if plan.downcast_ref::<ProjectionExec>().is_some()
        || plan.downcast_ref::<FilterExec>().is_some()
    {
        let [child] = plan.children()[..] else {
            return None;
        };
        let split = split_scan(child, config, unit)?;
        return replace_children_if_necessary(Arc::clone(plan), vec![split]).ok();
    }
    let scan = plan.downcast_ref::<DataSourceExec>()?;
    let files = scan.data_source().downcast_ref::<FileScanConfig>()?;
    if files.limit.is_some() || files.output_partitioning.is_some() {
        return None;
    }
    let bytes: u64 = files
        .file_groups
        .iter()
        .flat_map(|g| g.iter())
        .map(|f| f.effective_size())
        .sum();
    let units = usize::try_from(bytes.div_ceil(unit.max(1))).ok()?;
    if units <= files.file_groups.len() {
        return None;
    }
    let mut options = config.clone();
    options.optimizer.repartition_file_min_size = 0;
    let split = plan.repartitioned(units, &options).ok()??;
    let split_files = split
        .downcast_ref::<DataSourceExec>()?
        .data_source()
        .downcast_ref::<FileScanConfig>()?;
    finer(files, split_files).then_some(split)
}

/// Whether `split`'s byte ranges, partition by partition, are `whole`'s cut
/// finer: the same files in the same order, each old range covered by new
/// ones that follow one another from its start to its end.
fn finer(whole: &FileScanConfig, split: &FileScanConfig) -> bool {
    let ranges = |config: &FileScanConfig| -> Vec<(String, u64, u64)> {
        config
            .file_groups
            .iter()
            .flat_map(|g| g.iter())
            .map(|f| {
                let (start, end) = f.range();
                (f.path().to_string(), start, end)
            })
            .filter(|(_, start, end)| start < end)
            .collect()
    };
    let mut pieces = ranges(split).into_iter().peekable();
    for (path, start, end) in ranges(whole) {
        let mut at = start;
        while at < end {
            match pieces.next() {
                Some((p, s, e)) if p == path && s == at && e <= end => at = e,
                _ => return false,
            }
        }
    }
    pieces.peek().is_none()
}

/// The most bytes of decoded batches the partitions read ahead of the one
/// being read may hold between them by default: about 256M `Int64` endpoint
/// pairs. 1 GiB where `usize` is 32 bits (the browser), which 4 GiB
/// overflows.
pub(crate) const MAX_READ_AHEAD: usize = if usize::BITS >= 64 { 4 << 30 } else { 1 << 30 };

/// The default read-ahead per partition of the plan read.
pub(crate) const READ_AHEAD_PER_PARTITION: usize = 256 << 20;

/// The default read-ahead is at most this share (one in N) of the memory
/// available to the process.
const READ_AHEAD_MEMORY_SHARE: u64 = 8;

/// The default read-ahead of a plan of `partitions` partitions, when
/// `available` bytes of memory are available to the process (`None` if that
/// cannot be read): [`READ_AHEAD_PER_PARTITION`] per partition, at most
/// [`MAX_READ_AHEAD`] and at most an eighth of `available` (see the module
/// docs).
pub(crate) fn default_read_ahead(partitions: usize, available: Option<u64>) -> usize {
    let scaled = READ_AHEAD_PER_PARTITION
        .saturating_mul(partitions.max(1))
        .min(MAX_READ_AHEAD);
    match available {
        Some(bytes) => {
            scaled.min(usize::try_from(bytes / READ_AHEAD_MEMORY_SHARE).unwrap_or(usize::MAX))
        }
        None => scaled,
    }
}

/// The read-ahead a read of `partitions` partitions may hold in `config`'s
/// session: `ursa.build_read_ahead` if it is `SET` (`None`, read serially,
/// when it is 0), otherwise [`default_read_ahead`].
pub(crate) fn read_ahead(config: &SessionConfig, partitions: usize) -> Option<usize> {
    match crate::options::build_read_ahead_set(config) {
        Some(0) => None,
        Some(bytes) => Some(usize::try_from(bytes).unwrap_or(usize::MAX)),
        None => Some(default_read_ahead(partitions, available_memory())),
    }
}

/// The bytes of memory available to this process, as far as the system
/// says: Linux's `MemAvailable`, less if the process's cgroup (v2) allows
/// less. `None` elsewhere, or if neither can be read.
pub(crate) fn available_memory() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let meminfo = std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|text| {
                let line = text.lines().find(|l| l.starts_with("MemAvailable:"))?;
                let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
                Some(kib.saturating_mul(1024))
            });
        let read = |name: &str| -> Option<u64> {
            std::fs::read_to_string(format!("/sys/fs/cgroup/{name}"))
                .ok()?
                .trim()
                .parse()
                .ok()
        };
        // `memory.max` is `max` when the cgroup sets no limit.
        let cgroup =
            read("memory.max").map(|max| max.saturating_sub(read("memory.current").unwrap_or(0)));
        match (meminfo, cgroup) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// The batches the partition being read may hand on past the read-ahead
/// budget.
#[cfg(not(target_arch = "wasm32"))]
const HEAD_DEPTH: usize = 2;

/// The batches of a plan's partitions, partition by partition in order,
/// decoded in parallel where they can be (see the module docs).
pub(crate) struct InOrder {
    inner: Inner,
}

enum Inner {
    Serial(Serial),
    #[cfg(not(target_arch = "wasm32"))]
    Parallel(parallel::Parallel),
}

impl InOrder {
    /// The batches of `plan`, decoding its partitions in parallel within the
    /// session's read-ahead ([`read_ahead`]).
    pub(crate) fn new(plan: &Arc<dyn ExecutionPlan>, context: &Arc<TaskContext>) -> Self {
        let partitions = plan.output_partitioning().partition_count();
        let budget = read_ahead(context.session_config(), partitions);
        Self::with_budget(plan, context, budget)
    }

    /// The batches of `plan`, read one partition after another.
    #[cfg(test)]
    pub(crate) fn serial(plan: &Arc<dyn ExecutionPlan>, context: &Arc<TaskContext>) -> Self {
        Self::with_budget(plan, context, None)
    }

    /// In parallel within `budget` read-ahead bytes; serially with none.
    pub(crate) fn with_budget(
        plan: &Arc<dyn ExecutionPlan>,
        context: &Arc<TaskContext>,
        budget: Option<usize>,
    ) -> Self {
        Self::with_window(plan, context, budget, window())
    }

    /// [`Self::with_budget`], at most `window` partitions decoding at once.
    fn with_window(
        plan: &Arc<dyn ExecutionPlan>,
        context: &Arc<TaskContext>,
        budget: Option<usize>,
        window: usize,
    ) -> Self {
        let partitions = plan.output_partitioning().partition_count();
        #[cfg(not(target_arch = "wasm32"))]
        if let (Some(budget), true) = (budget, partitions > 1) {
            return Self {
                inner: Inner::Parallel(parallel::Parallel::start(plan, context, budget, window)),
            };
        }
        let _ = (budget, window);
        Self {
            inner: Inner::Serial(Serial {
                plan: Arc::clone(plan),
                context: Arc::clone(context),
                partitions,
                next: 0,
                stream: None,
            }),
        }
    }

    /// The partition the batch given last is of.
    pub(crate) fn partition(&self) -> usize {
        match &self.inner {
            Inner::Serial(serial) => serial.next.saturating_sub(1),
            #[cfg(not(target_arch = "wasm32"))]
            Inner::Parallel(parallel) => parallel.head(),
        }
    }

    /// The next batch, in partition order; `None` after the last.
    pub(crate) async fn next(&mut self) -> Option<Result<RecordBatch>> {
        match &mut self.inner {
            Inner::Serial(serial) => serial.next().await,
            #[cfg(not(target_arch = "wasm32"))]
            Inner::Parallel(parallel) => parallel.next().await,
        }
    }
}

/// Partitions read one after another, on the task that polls.
struct Serial {
    plan: Arc<dyn ExecutionPlan>,
    context: Arc<TaskContext>,
    partitions: usize,
    /// The partition to open next.
    next: usize,
    stream: Option<SendableRecordBatchStream>,
}

impl Serial {
    async fn next(&mut self) -> Option<Result<RecordBatch>> {
        loop {
            if let Some(stream) = &mut self.stream {
                match stream.next().await {
                    Some(batch) => return Some(batch),
                    None => self.stream = None,
                }
            }
            if self.next >= self.partitions {
                return None;
            }
            match self.plan.execute(self.next, Arc::clone(&self.context)) {
                Ok(stream) => self.stream = Some(stream),
                Err(e) => {
                    // Nothing after an error.
                    self.next = self.partitions;
                    return Some(Err(e));
                }
            }
            self.next += 1;
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod parallel {
    use std::sync::{Arc, Mutex};

    use datafusion::arrow::record_batch::RecordBatch;
    use datafusion::common::runtime::SpawnedTask;
    use datafusion::error::{DataFusionError, Result};
    use datafusion::execution::TaskContext;
    use datafusion::physical_plan::{ExecutionPlan, ExecutionPlanProperties};
    use futures::StreamExt;
    use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
    use tokio::sync::Notify;

    use super::HEAD_DEPTH;

    /// What a partition's task hands the reader.
    enum Item {
        /// A batch, and the bytes it holds against the read-ahead budget.
        Batch(RecordBatch, usize),
        Error(DataFusionError),
        /// The partition has no more batches.
        End,
    }

    /// The read-ahead budget the partitions' tasks share.
    struct Budget {
        limit: usize,
        state: Mutex<State>,
        /// Signalled when bytes are freed or the partition being read
        /// changes.
        changed: Notify,
    }

    struct State {
        /// The partition being read.
        head: usize,
        /// Bytes of batches handed on and not yet read, over all partitions.
        held: usize,
        /// Batches handed on and not yet read, per partition.
        pending: Vec<usize>,
    }

    impl Budget {
        fn state(&self) -> std::sync::MutexGuard<'_, State> {
            self.state.lock().unwrap_or_else(|e| e.into_inner())
        }

        /// Wait until `partition` may hand on a batch of `bytes`, and count
        /// it: when the batch fits the budget, or `partition` is the one
        /// being read and has fewer than [`HEAD_DEPTH`] batches waiting.
        async fn admit(&self, partition: usize, bytes: usize) {
            loop {
                // Registered before the check, so a change made after it
                // still wakes this wait.
                let changed = self.changed.notified();
                {
                    let mut state = self.state();
                    let fits = state.held + bytes <= self.limit;
                    let head = state.head == partition && state.pending[partition] < HEAD_DEPTH;
                    if fits || head {
                        state.held += bytes;
                        state.pending[partition] += 1;
                        return;
                    }
                }
                changed.await;
            }
        }

        /// A batch of `bytes` from `partition` has been read.
        fn release(&self, partition: usize, bytes: usize) {
            {
                let mut state = self.state();
                state.held -= bytes;
                state.pending[partition] -= 1;
            }
            self.changed.notify_waiters();
        }

        /// `head` is now the partition being read.
        fn advance(&self, head: usize) {
            self.state().head = head;
            self.changed.notify_waiters();
        }
    }

    pub(super) struct Parallel {
        budget: Arc<Budget>,
        receivers: Vec<UnboundedReceiver<Item>>,
        /// The partition being read.
        head: usize,
        /// What starts a partition's task.
        plan: Arc<dyn ExecutionPlan>,
        context: Arc<TaskContext>,
        /// The partitions' senders, each taken when its task starts.
        senders: Vec<Option<UnboundedSender<Item>>>,
        /// How many partitions' tasks run at once, from the one being read.
        window: usize,
        /// The tasks of the partitions from the one being read on, aborted
        /// when the reader is dropped; a task is let go once its partition
        /// has been read.
        tasks: Vec<Option<SpawnedTask<()>>>,
    }

    impl Parallel {
        pub(super) fn start(
            plan: &Arc<dyn ExecutionPlan>,
            context: &Arc<TaskContext>,
            limit: usize,
            window: usize,
        ) -> Self {
            let partitions = plan.output_partitioning().partition_count();
            let budget = Arc::new(Budget {
                limit,
                state: Mutex::new(State {
                    head: 0,
                    held: 0,
                    pending: vec![0; partitions],
                }),
                changed: Notify::new(),
            });
            let (senders, receivers) = (0..partitions)
                .map(|_| {
                    let (tx, rx) = unbounded_channel();
                    (Some(tx), rx)
                })
                .unzip();
            let mut parallel = Self {
                budget,
                receivers,
                head: 0,
                plan: Arc::clone(plan),
                context: Arc::clone(context),
                senders,
                window: window.max(1),
                tasks: (0..partitions).map(|_| None).collect(),
            };
            for partition in 0..parallel.window.min(partitions) {
                parallel.spawn(partition);
            }
            parallel
        }

        /// Start `partition`'s task, if it has not started.
        fn spawn(&mut self, partition: usize) {
            if let Some(tx) = self.senders.get_mut(partition).and_then(Option::take) {
                let (plan, context) = (Arc::clone(&self.plan), Arc::clone(&self.context));
                let budget = Arc::clone(&self.budget);
                self.tasks[partition] = Some(SpawnedTask::spawn(read_partition(
                    plan, partition, context, budget, tx,
                )));
            }
        }

        pub(super) fn head(&self) -> usize {
            self.head
        }

        pub(super) async fn next(&mut self) -> Option<Result<RecordBatch>> {
            while self.head < self.receivers.len() {
                match self.receivers[self.head].recv().await {
                    Some(Item::Batch(batch, bytes)) => {
                        self.budget.release(self.head, bytes);
                        return Some(Ok(batch));
                    }
                    Some(Item::Error(e)) => {
                        self.head = self.receivers.len();
                        return Some(Err(e));
                    }
                    Some(Item::End) => {
                        self.tasks[self.head] = None;
                        self.head += 1;
                        self.spawn(self.head + self.window - 1);
                        self.budget.advance(self.head);
                    }
                    None => {
                        // The task stopped without saying it was done (it
                        // panicked): its partition's rows are not all here.
                        let partition = self.head;
                        self.head = self.receivers.len();
                        return Some(Err(DataFusionError::Execution(format!(
                            "reading partition {partition} of a graph's edges stopped early"
                        ))));
                    }
                }
            }
            None
        }
    }

    /// Read `partition` of `plan`, handing its batches on within the budget.
    async fn read_partition(
        plan: Arc<dyn ExecutionPlan>,
        partition: usize,
        context: Arc<TaskContext>,
        budget: Arc<Budget>,
        tx: UnboundedSender<Item>,
    ) {
        let mut stream = match plan.execute(partition, context) {
            Ok(stream) => stream,
            Err(e) => {
                let _ = tx.send(Item::Error(e));
                return;
            }
        };
        while let Some(batch) = stream.next().await {
            let batch = match batch {
                Ok(batch) => batch,
                Err(e) => {
                    let _ = tx.send(Item::Error(e));
                    return;
                }
            };
            let bytes = batch.get_array_memory_size();
            budget.admit(partition, bytes).await;
            if tx.send(Item::Batch(batch, bytes)).is_err() {
                // The reader is gone.
                return;
            }
        }
        let _ = tx.send(Item::End);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use datafusion::arrow::array::{Array, Int64Array};
    use datafusion::prelude::{SessionConfig, SessionContext};

    /// Every value of the first column `reader` gives, in order.
    async fn values(mut reader: InOrder) -> Vec<i64> {
        let mut out = Vec::new();
        while let Some(batch) = reader.next().await {
            let batch = batch.unwrap();
            let column = batch.column(0);
            let column = column.as_any().downcast_ref::<Int64Array>().unwrap();
            out.extend(column.values().iter().copied());
        }
        out
    }

    #[test]
    fn the_default_read_ahead_scales_with_partitions_within_the_memory() {
        const MIB: usize = 1 << 20;
        assert_eq!(default_read_ahead(1, None), 256 * MIB);
        assert_eq!(default_read_ahead(3, None), 768 * MIB);
        assert_eq!(default_read_ahead(4, None), 1024 * MIB);
        assert_eq!(default_read_ahead(16, None), MAX_READ_AHEAD);
        assert_eq!(default_read_ahead(64, None), MAX_READ_AHEAD);
        // An eighth of the memory available, at most.
        assert_eq!(default_read_ahead(16, Some(16 << 30)), 2048 * MIB);
        assert_eq!(default_read_ahead(16, Some(128 << 30)), MAX_READ_AHEAD);
        assert_eq!(default_read_ahead(16, Some(2 << 30)), 256 * MIB);
        assert_eq!(default_read_ahead(2, Some(8 << 30)), 512 * MIB);
        assert_eq!(default_read_ahead(4, Some(0)), 0);
    }

    #[test]
    fn the_read_ahead_setting_overrides_the_default() {
        let set = |value: &str| {
            let mut config = crate::options::with_options(SessionConfig::new());
            config
                .options_mut()
                .set("ursa.build_read_ahead", value)
                .unwrap();
            read_ahead(&config, 4)
        };
        assert_eq!(set("0"), None);
        assert_eq!(set("16MiB"), Some(16 << 20));
        let auto = set("auto").unwrap();
        assert!(auto > 0 && auto <= MAX_READ_AHEAD, "{auto}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn partitions_read_in_parallel_come_in_partition_order() {
        let ctx = SessionContext::new_with_config(SessionConfig::new().with_target_partitions(8));
        // A union has one partition per input; each is a run of values, so
        // partition order is value order.
        let sql = (0..8)
            .map(|i| {
                format!(
                    "SELECT value AS v FROM generate_series({}, {})",
                    i * 100_000,
                    i * 100_000 + 99_999
                )
            })
            .collect::<Vec<_>>()
            .join(" UNION ALL ");
        let plan = ctx
            .sql(&sql)
            .await
            .unwrap()
            .create_physical_plan()
            .await
            .unwrap();
        assert!(plan.output_partitioning().partition_count() > 1);
        let context = ctx.task_ctx();
        let serial = values(InOrder::serial(&plan, &context)).await;
        assert_eq!(serial, (0..800_000).collect::<Vec<i64>>());
        assert_eq!(values(InOrder::new(&plan, &context)).await, serial);
        // A budget too small for any batch: each partition waits its turn,
        // but nothing deadlocks and the order holds.
        assert_eq!(
            values(InOrder::with_budget(&plan, &context, Some(1))).await,
            serial
        );
        // A window of fewer partitions than the plan has, with room to read
        // ahead and with none: each starts as the one before it is read.
        for (budget, window) in [(MAX_READ_AHEAD, 1), (MAX_READ_AHEAD, 3), (1, 2)] {
            let reader = InOrder::with_window(&plan, &context, Some(budget), window);
            assert_eq!(values(reader).await, serial, "{budget} {window}");
        }
    }

    /// A Parquet file of many row groups, and the plan of a scan of it in
    /// `partitions` partitions, `filtered` or not.
    async fn parquet_scan(
        dir: &std::path::Path,
        partitions: usize,
        sql: &str,
    ) -> (Arc<dyn ExecutionPlan>, Arc<TaskContext>) {
        let file = dir.join("v.parquet");
        if !file.exists() {
            let ctx = SessionContext::new();
            for sql in [
                "SET datafusion.execution.parquet.max_row_group_size = 1000".to_string(),
                format!(
                    "COPY (SELECT value AS v FROM generate_series(0, 199999)) TO '{}'",
                    file.display()
                ),
            ] {
                ctx.sql(&sql).await.unwrap().collect().await.unwrap();
            }
        }
        // No round-robin split above the scan, as a graph's edges have none
        // (`KeepEdgeOrder`).
        let config = SessionConfig::new()
            .with_target_partitions(partitions)
            .with_round_robin_repartition(false);
        let ctx = crate::new_session_with_config(config);
        let plan = ctx
            .sql(&sql.replace("FILE", &file.display().to_string()))
            .await
            .unwrap()
            .create_physical_plan()
            .await
            .unwrap();
        (plan, ctx.task_ctx())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_scan_cut_into_units_gives_its_rows_in_the_same_order() {
        let dir = tempfile::tempdir().unwrap();
        for sql in [
            "SELECT v FROM 'FILE'",
            "SELECT v + 1 AS v FROM 'FILE' WHERE v % 3 <> 1",
        ] {
            let (plan, context) = parquet_scan(dir.path(), 2, sql).await;
            let serial = values(InOrder::serial(&plan, &context)).await;
            assert!(serial.len() > 100_000);
            let config = context.session_config().options();
            let units = in_units(&plan, config, 16 << 10);
            let cut = units.output_partitioning().partition_count();
            assert!(cut > 10, "{sql}: {cut} units");
            assert_eq!(values(InOrder::serial(&units, &context)).await, serial);
            let reader = InOrder::with_window(&units, &context, Some(MAX_READ_AHEAD), 3);
            assert_eq!(values(reader).await, serial, "{sql}");
            // Units as large as the partitions already are: kept as it is.
            let whole = in_units(&plan, config, u64::MAX);
            assert!(Arc::ptr_eq(&whole, &plan));
        }
        // A limit is not cut: each unit would stop at it.
        let (plan, context) =
            parquet_scan(dir.path(), 1, "SELECT v FROM 'FILE' LIMIT 150000").await;
        let units = in_units(&plan, context.session_config().options(), 16 << 10);
        assert!(Arc::ptr_eq(&units, &plan));
    }
}
