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

type Rows =
    Shared<BoxFuture<'static, std::result::Result<Arc<Vec<RecordBatch>>, Arc<DataFusionError>>>>;

/// The rows of a search that several operators of a plan give.
#[derive(Debug)]
pub(super) struct SharedSearch {
    /// Every column one of them gives.
    columns: Columns,
    /// How many they are.
    uses: usize,
    current: Mutex<Option<Current>>,
}

/// One execution's rows, kept until every operator has asked for them: what
/// is left holds them only as long as it reads them.
struct Current {
    /// The execution: another one, of the same plan, runs the search again.
    context: Weak<TaskContext>,
    rows: Rows,
    left: usize,
}

impl std::fmt::Debug for Current {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Current({} left)", self.left)
    }
}

impl SharedSearch {
    pub(super) fn new(columns: Columns, uses: usize) -> Self {
        Self {
            columns,
            uses,
            current: Mutex::new(None),
        }
    }

    pub(super) fn columns(&self) -> &Columns {
        &self.columns
    }

    /// The rows for one of the operators in the execution `context`, which
    /// `run` finds if it is the first.
    pub(super) fn of(
        &self,
        context: &Arc<TaskContext>,
        run: impl FnOnce() -> BoxFuture<'static, Result<Vec<RecordBatch>>>,
    ) -> Rows {
        let mut current = self.current.lock().unwrap_or_else(|e| e.into_inner());
        let (rows, left) = match current.take() {
            // The weak pointer keeps the address from being used again.
            Some(c) if std::ptr::eq(c.context.as_ptr(), Arc::as_ptr(context)) => (c.rows, c.left),
            _ => {
                let rows = run().map(|r| r.map(Arc::new).map_err(Arc::new)).boxed();
                (rows.shared(), self.uses)
            }
        };
        if left > 1 {
            *current = Some(Current {
                context: Arc::downgrade(context),
                rows: rows.clone(),
                left: left - 1,
            });
        }
        rows
    }
}
