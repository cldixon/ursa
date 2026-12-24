//! One run of a path search for every copy of it in a plan (URSA-79).
//!
//! A search that starts from the nodes another reached holds a copy of that
//! other search as its start nodes' plan, and the one after it a copy of
//! both: in a chain of `k` edges, the first search is in the plan `k` times.
//! [`super::pattern_fuse`] finds the copies (each has the number of the
//! search it was lowered as) and gives them one [`SharedSearch`]: the first
//! to run runs the search, with every column any of them gives, and the
//! others take its rows.

use std::sync::{Arc, Mutex, Weak};

use datafusion::arrow::record_batch::RecordBatch;
use datafusion::error::{DataFusionError, Result};
use datafusion::execution::TaskContext;
use futures::future::{BoxFuture, Shared};
use futures::FutureExt;

use super::projection::Columns;

/// What a [`SharedRun`] gives: one run's result.
type Running<T> = Shared<BoxFuture<'static, std::result::Result<Arc<T>, Arc<DataFusionError>>>>;

/// One run, in each execution of a plan, of work that several operators or
/// partitions of it take the result of.
pub(super) struct SharedRun<T> {
    /// How many they are.
    uses: usize,
    current: Mutex<Option<Current<T>>>,
}

/// One execution's result, kept until everything that uses it has asked for
/// it: what is left holds it only as long as it reads it.
struct Current<T> {
    /// The execution: another one, of the same plan, runs the work again.
    context: Weak<TaskContext>,
    running: Running<T>,
    left: usize,
}

impl<T> std::fmt::Debug for SharedRun<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SharedRun({} uses)", self.uses)
    }
}

impl<T: Send + Sync + 'static> SharedRun<T> {
    pub(super) fn new(uses: usize) -> Self {
        Self {
            uses,
            current: Mutex::new(None),
        }
    }

    /// The result for one of the uses in the execution `context`, which
    /// `run` finds if it is the first.
    pub(super) fn of(
        &self,
        context: &Arc<TaskContext>,
        run: impl FnOnce() -> BoxFuture<'static, Result<T>>,
    ) -> Running<T> {
        let mut current = self.current.lock().unwrap_or_else(|e| e.into_inner());
        let (running, left) = match current.take() {
            // The weak pointer keeps the address from being used again.
            Some(c) if std::ptr::eq(c.context.as_ptr(), Arc::as_ptr(context)) => {
                (c.running, c.left)
            }
            _ => {
                let run = run().map(|r| r.map(Arc::new).map_err(Arc::new)).boxed();
                (run.shared(), self.uses)
            }
        };
        if left > 1 {
            *current = Some(Current {
                context: Arc::downgrade(context),
                running: running.clone(),
                left: left - 1,
            });
        }
        running
    }
}

/// The rows of a search that several operators of a plan give.
#[derive(Debug)]
pub(super) struct SharedSearch {
    /// Every column one of them gives.
    pub(super) columns: Columns,
    pub(super) run: SharedRun<Vec<RecordBatch>>,
}
