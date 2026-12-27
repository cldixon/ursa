//! A cross join or a join on any condition stops when its query is stopped
//! (URSA-247).
//!
//! A query is stopped by dropping its stream, which ends its tasks the next
//! time each hands control back to the runtime. DataFusion's scans hand it
//! back every so many batches; its `CrossJoinExec` and `NestedLoopJoinExec`
//! do not, in two ways:
//!
//! - They give many batches for each one they read, and nothing between them
//!   and the task's end counts those: an aggregate above reads them one after
//!   another without a pause.
//! - `NestedLoopJoinExec` compares a batch it reads with every row it holds
//!   before it does anything else. With three million rows held, that is 24
//!   thousand million comparisons, and where few of them match it gives no
//!   batch meanwhile either.
//!
//! So `SELECT count(*) FROM a, b WHERE a.x * b.y % 7 = 3` over two large
//! inputs, once stopped, kept every core until the process ended. A server
//! on the same runtime did not even hear the request to stop.
//!
//! [`StoppableJoins`] runs after DataFusion's physical rules and puts each of
//! the two joins in a [`Stoppable`], which reads as the join in a plan and
//! runs it in [`Turns`]:
//!
//! - each batch the join gives is counted against its task's turn, as a
//!   scan's are;
//! - a nested loop join's condition is counted too ([`Counted`]): after
//!   [`PAIRS`] comparisons in one turn it fails, on purpose, which is the
//!   one way out of the join's loop. The join leaves the row it was at as it
//!   was, so [`Turns`] hands control back and then asks it to go on.
//!
//! The join reads the same batches and makes the same comparisons as it did,
//! in the same order.
//!
//! That a failed condition can be tried again is how DataFusion 55.2's join
//! is written, not something it promises:
//! `a_join_run_in_turns_gives_the_same_rows` (`ursa-sql/tests/stopping.rs`)
//! fails if an upgrade changes it.

use std::cell::Cell;
use std::fmt;
use std::hash::Hash;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use datafusion::arrow::array::RecordBatch;
use datafusion::arrow::datatypes::{DataType, Schema, SchemaRef};
use datafusion::common::config::ConfigOptions;
use datafusion::common::tree_node::{Transformed, TreeNode, TreeNodeRecursion};
use datafusion::common::Statistics;
use datafusion::error::{DataFusionError, Result};
use datafusion::execution::{RecordBatchStream, SendableRecordBatchStream, TaskContext};
use datafusion::logical_expr::ColumnarValue;
use datafusion::physical_expr::{OrderingRequirements, PhysicalExpr};
use datafusion::physical_optimizer::PhysicalOptimizerRule;
use datafusion::physical_plan::coop::make_cooperative;
use datafusion::physical_plan::distribution_requirements::InputDistributionRequirements;
use datafusion::physical_plan::execution_plan::{replace_children_if_necessary, CardinalityEffect};
use datafusion::physical_plan::joins::utils::JoinFilter;
use datafusion::physical_plan::joins::{
    CrossJoinExec, NestedLoopJoinExec, NestedLoopJoinExecBuilder,
};
use datafusion::physical_plan::metrics::MetricsSet;
use datafusion::physical_plan::statistics::{ChildStats, StatisticsArgs};
use datafusion::physical_plan::{DisplayAs, DisplayFormatType, ExecutionPlan, PlanProperties};
use futures::{Stream, StreamExt};

/// The comparisons a join makes in one turn: some milliseconds of a simple
/// condition on one core. A runtime looks for requests from outside once in
/// some tens of turns.
const PAIRS: usize = 4 << 20;

thread_local! {
    /// The comparisons left in the turn of the join being polled on this
    /// thread; `None` outside a [`Turns`].
    static LEFT_IN_TURN: Cell<Option<usize>> = const { Cell::new(None) };
    /// Set by a [`Counted`] that failed because the turn was over.
    static TURN_OVER: Cell<bool> = const { Cell::new(false) };
}

/// Puts each cross and nested loop join in a [`Stoppable`].
#[derive(Debug)]
pub(super) struct StoppableJoins;

impl PhysicalOptimizerRule for StoppableJoins {
    fn optimize(
        &self,
        plan: Arc<dyn ExecutionPlan>,
        _config: &ConfigOptions,
    ) -> Result<Arc<dyn ExecutionPlan>> {
        plan.transform_up(|node| {
            if node.is::<NestedLoopJoinExec>() || node.is::<CrossJoinExec>() {
                Ok(Transformed::yes(Arc::new(Stoppable::try_new(node)?) as _))
            } else {
                Ok(Transformed::no(node))
            }
        })
        .map(|plan| plan.data)
    }

    fn name(&self) -> &str {
        "stoppable_joins"
    }

    fn schema_check(&self) -> bool {
        true
    }
}

/// A join that stops when its stream is dropped. In a plan it is `shown`,
/// the join as planned.
#[derive(Debug)]
struct Stoppable {
    shown: Arc<dyn ExecutionPlan>,
    /// `shown` as it is run: a nested loop join with its condition
    /// [`Counted`]. It is run once for all partitions, since the join reads
    /// the input it holds once for all of them.
    run: Arc<dyn ExecutionPlan>,
}

impl Stoppable {
    fn try_new(shown: Arc<dyn ExecutionPlan>) -> Result<Self> {
        let run = match shown.downcast_ref::<NestedLoopJoinExec>() {
            Some(join) => match join.filter() {
                Some(filter) => {
                    let counted = JoinFilter::new(
                        Arc::new(Counted(Arc::clone(filter.expression()))),
                        filter.column_indices().to_vec(),
                        Arc::clone(filter.schema()),
                    );
                    let join = NestedLoopJoinExecBuilder::new(
                        Arc::clone(join.left()),
                        Arc::clone(join.right()),
                        *join.join_type(),
                    )
                    .with_filter(Some(counted))
                    .with_projection_ref(join.projection().clone())
                    .build()?;
                    Arc::new(join) as _
                }
                // Every pair matches: it gives batches as a cross join does.
                None => Arc::clone(&shown),
            },
            // A cross join gives a batch for each row it holds: counting
            // those is enough.
            None => Arc::clone(&shown),
        };
        Ok(Self { shown, run })
    }
}

impl DisplayAs for Stoppable {
    fn fmt_as(&self, t: DisplayFormatType, f: &mut fmt::Formatter) -> fmt::Result {
        self.shown.fmt_as(t, f)
    }
}

impl ExecutionPlan for Stoppable {
    fn name(&self) -> &str {
        self.shown.name()
    }

    fn properties(&self) -> &Arc<PlanProperties> {
        self.shown.properties()
    }

    fn input_distribution_requirements(&self) -> InputDistributionRequirements {
        self.shown.input_distribution_requirements()
    }

    fn required_input_ordering(&self) -> Vec<Option<OrderingRequirements>> {
        self.shown.required_input_ordering()
    }

    fn maintains_input_order(&self) -> Vec<bool> {
        self.shown.maintains_input_order()
    }

    fn benefits_from_input_partitioning(&self) -> Vec<bool> {
        self.shown.benefits_from_input_partitioning()
    }

    fn children(&self) -> Vec<&Arc<dyn ExecutionPlan>> {
        self.shown.children()
    }

    fn apply_expressions(
        &self,
        f: &mut dyn FnMut(&Arc<dyn PhysicalExpr>) -> Result<TreeNodeRecursion>,
    ) -> Result<TreeNodeRecursion> {
        self.shown.apply_expressions(f)
    }

    fn with_new_children(
        self: Arc<Self>,
        children: Vec<Arc<dyn ExecutionPlan>>,
    ) -> Result<Arc<dyn ExecutionPlan>> {
        let shown = replace_children_if_necessary(Arc::clone(&self.shown), children)?;
        Ok(Arc::new(Self::try_new(shown)?))
    }

    fn execute(
        &self,
        partition: usize,
        context: Arc<TaskContext>,
    ) -> Result<SendableRecordBatchStream> {
        let join = self.run.execute(partition, context)?;
        Ok(make_cooperative(Box::pin(Turns { join })))
    }

    fn metrics(&self) -> Option<MetricsSet> {
        self.run.metrics()
    }

    fn child_stats_requests(&self, partition: Option<usize>) -> Vec<ChildStats> {
        self.shown.child_stats_requests(partition)
    }

    fn statistics_from_inputs(
        &self,
        input_stats: &[Arc<Statistics>],
        args: &StatisticsArgs,
    ) -> Result<Arc<Statistics>> {
        self.shown.statistics_from_inputs(input_stats, args)
    }

    fn cardinality_effect(&self) -> CardinalityEffect {
        self.shown.cardinality_effect()
    }
}

/// A join's stream, polled a turn at a time: [`PAIRS`] comparisons, then
/// control goes back to the runtime.
struct Turns {
    join: SendableRecordBatchStream,
}

impl Stream for Turns {
    type Item = Result<RecordBatch>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        // A join below this one on the same thread has turns of its own,
        // within this one's.
        let outer = LEFT_IN_TURN.replace(Some(PAIRS));
        let outer_over = TURN_OVER.replace(false);
        let next = self.join.poll_next_unpin(cx);
        LEFT_IN_TURN.set(outer);
        let over = TURN_OVER.replace(outer_over);
        match next {
            // The condition failed because the turn was over, and the join
            // is where it was.
            Poll::Ready(Some(Err(_))) if over => {
                hand_back(cx);
                Poll::Pending
            }
            next => next,
        }
    }
}

impl RecordBatchStream for Turns {
    fn schema(&self) -> SchemaRef {
        self.join.schema()
    }
}

/// Have the task polled again once the runtime has seen to what else waits:
/// the caller returns `Poll::Pending`. As `tokio::task::yield_now`, which
/// wakes the task only after the worker has looked for other tasks and for
/// I/O, a request to stop among them. A task that wakes itself at once is
/// polled again before either.
fn hand_back(cx: &mut Context<'_>) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::future::Future;
        let _ = std::pin::pin!(tokio::task::yield_now()).poll(cx);
    }
    // The browser has no runtime.
    #[cfg(target_arch = "wasm32")]
    cx.waker().wake_by_ref();
}

/// A nested loop join's condition, which counts the rows it is evaluated on
/// against the turn of the [`Turns`] it runs in, and fails once the turn is
/// over. Outside one it is the condition and nothing more.
#[derive(Debug, Eq)]
struct Counted(Arc<dyn PhysicalExpr>);

impl PartialEq for Counted {
    fn eq(&self, other: &Self) -> bool {
        self.0.eq(&other.0)
    }
}

impl Hash for Counted {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

impl fmt::Display for Counted {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl PhysicalExpr for Counted {
    fn data_type(&self, input_schema: &Schema) -> Result<DataType> {
        self.0.data_type(input_schema)
    }

    fn nullable(&self, input_schema: &Schema) -> Result<bool> {
        self.0.nullable(input_schema)
    }

    fn evaluate(&self, batch: &RecordBatch) -> Result<ColumnarValue> {
        match LEFT_IN_TURN.get() {
            Some(0) => {
                TURN_OVER.set(true);
                return Err(DataFusionError::Internal(
                    "a join's turn was over, and the join was not asked to go on".to_string(),
                ));
            }
            Some(left) => LEFT_IN_TURN.set(Some(left.saturating_sub(batch.num_rows().max(1)))),
            None => {}
        }
        self.0.evaluate(batch)
    }

    fn children(&self) -> Vec<&Arc<dyn PhysicalExpr>> {
        vec![&self.0]
    }

    fn with_new_children(
        self: Arc<Self>,
        children: Vec<Arc<dyn PhysicalExpr>>,
    ) -> Result<Arc<dyn PhysicalExpr>> {
        let [condition]: [Arc<dyn PhysicalExpr>; 1] = children.try_into().map_err(|_| {
            DataFusionError::Internal("a counted condition has one child".to_string())
        })?;
        Ok(Arc::new(Self(condition)))
    }

    fn fmt_sql(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt_sql(f)
    }
}
