//! The calls of a `LATERAL` join, several at a time (URSA-231).
//!
//! [`GraphApplyExec`] makes one call per row of the tables before it, one
//! after another. A call over a small graph, or one that reaches little of a
//! large one, runs mostly on one thread, so 986 `temporal_reach` searches kept
//! one core busy and left the others idle. [`ApplyAtOnceExec`] wraps it and
//! gives it the rows a tuple at a time, on as many tasks as the session has
//! `target_partitions`.
//!
//! **Which calls.** Only quick ones ([`QUICK`]). A long call is either on
//! every thread already, or holds memory in proportion to the graph, or both:
//! several at once would take several times the memory for no time saved. So
//! the first two calls run alone (the first may build the index), and the
//! next ones run together while calls stay quick. One that is not sends the
//! rest back to one at a time.
//!
//! **The rows are the same**, in the same order: a task's rows are taken in
//! the left side's order, whatever order the tasks end in, and so is the
//! error, if calls fail. Only the order of the notices that different calls
//! say can differ.
//!
//! A tuple that comes back after another is one the wrapped exec would run
//! once, and rows of one tuple go to one task, so then it is given every row
//! at once, as before. So it is at `ursa.notices = 'all'`, which says where
//! each call spends its time.

use std::collections::{HashSet, VecDeque};
use std::fmt;
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use datafusion::arrow::array::ArrayRef;
use datafusion::arrow::compute::concat_batches;
use datafusion::arrow::datatypes::SchemaRef;
use datafusion::arrow::record_batch::RecordBatch;
use datafusion::arrow::row::{RowConverter, SortField};
use datafusion::common::runtime::SpawnedTask;
use datafusion::common::tree_node::TreeNodeRecursion;
use datafusion::datasource::memory::MemorySourceConfig;
use datafusion::error::{DataFusionError, Result};
use datafusion::execution::context::SessionState;
use datafusion::execution::TaskContext;
use datafusion::physical_expr::PhysicalExpr;
use datafusion::physical_plan::execution_plan::replace_children_if_necessary;
use datafusion::physical_plan::stream::RecordBatchStreamAdapter;
use datafusion::physical_plan::{
    collect, DisplayAs, DisplayFormatType, ExecutionPlan, PlanProperties, SendableRecordBatchStream,
};
use futures::TryStreamExt;

use super::apply::{GraphApplyExec, GraphApplyNode};
use super::id_batches::concat_fitting;
use super::planned::with_planned_inputs;
use crate::notices::{without_repeats, NoticeLevel};

/// The longest a call may take for others to run beside it.
const QUICK: Duration = Duration::from_millis(100);

/// The exec of `node`, a call per row of `input`: at once where that helps.
pub(super) fn plan(
    node: &GraphApplyNode,
    input: Arc<dyn ExecutionPlan>,
    state: &SessionState,
) -> Result<Arc<dyn ExecutionPlan>> {
    let calls = Arc::new(GraphApplyExec::try_new(node, input, state)?);
    // The runs of a `partition =>` share their edges' read, not made here.
    if node.partition.is_some() || cfg!(target_arch = "wasm32") {
        return Ok(calls);
    }
    let left = node.input.schema();
    let outer = node
        .outer
        .iter()
        .map(|c| left.index_of_column(c))
        .collect::<Result<_>>()?;
    Ok(Arc::new(ApplyAtOnceExec {
        calls,
        outer,
        node: Arc::new(node.clone()),
        state: Arc::new(state.clone()),
    }))
}

/// A [`GraphApplyExec`] whose calls run several at a time (see the module
/// docs).
#[derive(Clone)]
struct ApplyAtOnceExec {
    calls: Arc<dyn ExecutionPlan>,
    /// The left side's columns the calls read.
    outer: Vec<usize>,
    /// What `calls` was planned from, and the session it was planned in.
    node: Arc<GraphApplyNode>,
    state: Arc<SessionState>,
}

impl fmt::Debug for ApplyAtOnceExec {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.calls.fmt(f)
    }
}

impl DisplayAs for ApplyAtOnceExec {
    fn fmt_as(&self, t: DisplayFormatType, f: &mut fmt::Formatter) -> fmt::Result {
        self.calls.fmt_as(t, f)
    }
}

impl ExecutionPlan for ApplyAtOnceExec {
    fn name(&self) -> &str {
        self.calls.name()
    }

    fn apply_expressions(
        &self,
        f: &mut dyn FnMut(&Arc<dyn PhysicalExpr>) -> Result<TreeNodeRecursion>,
    ) -> Result<TreeNodeRecursion> {
        self.calls.apply_expressions(f)
    }

    fn benefits_from_input_partitioning(&self) -> Vec<bool> {
        self.calls.benefits_from_input_partitioning()
    }

    fn properties(&self) -> &Arc<PlanProperties> {
        self.calls.properties()
    }

    fn children(&self) -> Vec<&Arc<dyn ExecutionPlan>> {
        self.calls.children()
    }

    fn with_new_children(
        self: Arc<Self>,
        children: Vec<Arc<dyn ExecutionPlan>>,
    ) -> Result<Arc<dyn ExecutionPlan>> {
        Ok(Arc::new(Self {
            calls: replace_children_if_necessary(Arc::clone(&self.calls), children)?,
            ..self.as_ref().clone()
        }))
    }

    fn execute(
        &self,
        partition: usize,
        context: Arc<TaskContext>,
    ) -> Result<SendableRecordBatchStream> {
        let config = context.session_config();
        let most = config.target_partitions().max(1);
        if partition != 0 || crate::options::notice_level(config) == NoticeLevel::All {
            return self.calls.execute(partition, context);
        }
        let stream = futures::stream::once(self.clone().run(most, context))
            .map_ok(|batches| futures::stream::iter(batches.into_iter().map(Ok)))
            .try_flatten();
        let schema = self.calls.schema();
        Ok(Box::pin(RecordBatchStreamAdapter::new(schema, stream)))
    }
}

impl ApplyAtOnceExec {
    /// The rows, from up to `most` calls at once.
    async fn run(self, most: usize, context: Arc<TaskContext>) -> Result<Vec<RecordBatch>> {
        let input = Arc::clone(self.calls.children()[0]);
        let left = collect(Arc::clone(&input), Arc::clone(&context)).await?;
        let left = concat_batches(&input.schema(), &left)?;
        let keys: Vec<ArrayRef> = self
            .outer
            .iter()
            .map(|&i| Arc::clone(left.column(i)))
            .collect();
        let groups = match groups(&keys)? {
            Some(groups) if groups.len() > 2 => groups,
            _ => return collect(over(&self.calls, left)?, context).await,
        };
        // What the calls of different tasks say is said once, as what those
        // of one are.
        // The guard says, after the last call, what was held for them all.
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
        let calls = self.planned_once(input).await;
        let mut rows = Vec::with_capacity(groups.len());
        let mut running: VecDeque<SpawnedTask<Result<Rows>>> = VecDeque::new();
        let mut at_once = 1;
        let mut groups = groups.into_iter();
        loop {
            while running.len() < at_once {
                let Some(group) = groups.next() else {
                    break;
                };
                let call = over(&calls, left.slice(group.start, group.len()))?;
                let context = Arc::clone(&context);
                running.push_back(SpawnedTask::spawn(async move {
                    let start = std::time::Instant::now();
                    let batches = collect(call, context).await?;
                    Ok((batches, start.elapsed()))
                }));
            }
            let Some(first) = running.pop_front() else {
                break;
            };
            let (batches, took) = first
                .join()
                .await
                .map_err(|e| DataFusionError::ExecutionJoin(Box::new(e)))??;
            rows.push(batches);
            at_once = match rows.len() {
                // The next is the first over an index that is there.
                1 => 1,
                _ if took <= QUICK => most,
                _ => 1,
            };
        }
        let schema: SchemaRef = self.calls.schema();
        let size = context.session_config().batch_size().max(1);
        // Batches of the session's size, as the wrapped exec gives them.
        Ok(concat_fitting(&schema, rows.concat())?
            .iter()
            .flat_map(|all| {
                (0..all.num_rows())
                    .step_by(size)
                    .map(|at| all.slice(at, size.min(all.num_rows() - at)))
            })
            .collect())
    }

    /// The calls, with the inputs they have in common planned
    /// ([`super::planned`]). As they are if that fails: then a call fails too,
    /// and says why.
    async fn planned_once(&self, input: Arc<dyn ExecutionPlan>) -> Arc<dyn ExecutionPlan> {
        let node = match with_planned_inputs(&self.node.template, &self.state).await {
            Ok(Some(template)) => GraphApplyNode {
                template: Arc::new(template),
                ..self.node.as_ref().clone()
            },
            _ => return Arc::clone(&self.calls),
        };
        match GraphApplyExec::try_new(&node, input, &self.state) {
            Ok(calls) => Arc::new(calls),
            Err(_) => Arc::clone(&self.calls),
        }
    }
}

/// The rows of one task, and how long it took.
type Rows = (Vec<RecordBatch>, Duration);

/// `calls` over the left rows `left`.
fn over(calls: &Arc<dyn ExecutionPlan>, left: RecordBatch) -> Result<Arc<dyn ExecutionPlan>> {
    let schema = left.schema();
    let rows = MemorySourceConfig::try_new_exec(&[vec![left]], schema, None)?;
    replace_children_if_necessary(Arc::clone(calls), vec![rows])
}

/// The rows of each tuple of `keys`, if those of every tuple are together.
fn groups(keys: &[ArrayRef]) -> Result<Option<Vec<Range<usize>>>> {
    let fields = keys
        .iter()
        .map(|k| SortField::new(k.data_type().clone()))
        .collect();
    let tuples = RowConverter::new(fields)?.convert_columns(keys)?;
    let mut groups: Vec<Range<usize>> = Vec::new();
    let mut seen = HashSet::new();
    for row in 0..tuples.num_rows() {
        match groups.last_mut() {
            Some(last) if tuples.row(last.start) == tuples.row(row) => last.end = row + 1,
            _ => {
                if !seen.insert(tuples.row(row).owned()) {
                    return Ok(None);
                }
                groups.push(row..row + 1);
            }
        }
    }
    Ok(Some(groups))
}

#[cfg(test)]
mod tests {
    use super::*;
    use datafusion::arrow::array::{Int64Array, StringArray};

    #[test]
    fn rows_of_a_tuple_are_a_group_unless_apart() {
        let ints = |v: &[i64]| Arc::new(Int64Array::from(v.to_vec())) as ArrayRef;
        let of = |keys: &[ArrayRef]| groups(keys).unwrap();
        assert_eq!(of(&[ints(&[])]), Some(vec![]));
        assert_eq!(of(&[ints(&[7, 7, 3])]), Some(vec![0..2, 2..3]));
        assert_eq!(of(&[ints(&[7, 3, 7])]), None);
        let names: ArrayRef = Arc::new(StringArray::from(vec![Some("a"), None, None]));
        assert_eq!(of(&[ints(&[1, 1, 1]), names]), Some(vec![0..1, 1..3]));
    }
}
