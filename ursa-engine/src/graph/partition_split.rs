//! The edges of a `partition =>` call, read once for all its runs
//! (URSA-231).
//!
//! A run of a `partition =>` call ([`super::partition`]) is the call over the
//! edge table filtered to one value. Planned and read as written, that is one
//! pass over the edge table per value: a view is optimised and planned again
//! each time, however few rows it has, and a file is scanned again. Instead,
//! [`EdgeSplit`] plans the edge table once, reads the columns the call needs
//! and the partition's value once, keeps the rows in memory, and gives each
//! run the rows of its value through a table of its own ([`SplitEdges`]).
//!
//! **A run returns exactly what it returns over the filtered table**, and that
//! depends on the order of its rows, which numbers the nodes. The rows of a
//! value are in the order the read gives them, and there are two cases, as in
//! [`super::exec::KeepEdgeOrder`]:
//!
//! - the edge table's plan keeps an order (a scan, a filter, a projection).
//!   So does the filtered plan, and it is the same order;
//! - it does not (a join, an aggregate, a `UNION`), and the filtered plan's
//!   rows are sorted before the index is built. The rows here are then said to
//!   have no order ([`PartitionRowsExec::ordered`]), so the same sort is put
//!   over them.
//!
//! A `UNION ALL` can be either, value by value: a branch whose value is a
//! constant (`SELECT *, 'jan' AS month FROM …`) is dropped from the plan for
//! any other value, and a union left with one branch is that branch, in its
//! order ([`Branches`]). Where that is not certain, the filtered plan is made
//! for that value, only to see.
//!
//! The rows are kept only up to [`MOST_BYTES`], less when memory is short, and
//! only over plans known to be safe to read once ([`readable`]). Otherwise the
//! runs are planned and read one by one, as they are for an error, so that its
//! message is the same.
//!
//! An index is cached and stored for each value as any graph's is, under a key
//! made of the edge table's plan, the value and the files' identities. The
//! edges are read when the first run needs them: if every run finds its index,
//! they are not read at all (but for a `UNION ALL`, whose order needs them).

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use datafusion::arrow::array::{Array, ArrayRef, StringViewArray};
use datafusion::arrow::compute::{interleave, SortOptions};
use datafusion::arrow::datatypes::{DataType, SchemaRef};
use datafusion::arrow::record_batch::{RecordBatch, RecordBatchOptions};
use datafusion::arrow::row::{RowConverter, SortField};
use datafusion::catalog::default_table_source::{provider_as_source, source_as_provider};
use datafusion::catalog::{Session, TableProvider};
use datafusion::common::stats::Precision;
use datafusion::common::tree_node::{Transformed, TreeNode, TreeNodeRecursion};
use datafusion::common::{Column, ScalarValue, Statistics, TableReference};
use datafusion::error::{DataFusionError, Result};
use datafusion::execution::context::SessionState;
use datafusion::execution::memory_pool::{MemoryConsumer, MemoryReservation};
use datafusion::execution::TaskContext;
use datafusion::logical_expr::logical_plan::Union;
use datafusion::logical_expr::{
    BinaryExpr, Expr, ExprSchemable, Extension, JoinType, LogicalPlan, LogicalPlanBuilder,
    Operator, TableType,
};
use datafusion::physical_expr::{EquivalenceProperties, PhysicalExpr};
use datafusion::physical_plan::execution_plan::{Boundedness, EmissionType};
use datafusion::physical_plan::filter::FilterExec;
use datafusion::physical_plan::projection::ProjectionExec;
use datafusion::physical_plan::statistics::StatisticsArgs;
use datafusion::physical_plan::stream::RecordBatchStreamAdapter;
use datafusion::physical_plan::union::UnionExec;
use datafusion::physical_plan::{
    collect, DisplayAs, DisplayFormatType, ExecutionPlan, ExecutionPlanProperties, Partitioning,
    PlanProperties, SendableRecordBatchStream,
};

use super::exec::{plan_rows, preserves_order, without_round_robin};
use super::in_order::{available_memory, in_units, InOrder, UNIT_BYTES};
use super::index::{file_identities, fingerprint, FileIdentity};
use super::node::GraphAlgorithmNode;
use super::partition::VALUES;

/// The most bytes of edges kept in memory for the runs of one call: about
/// 16M edges of two integer ids and an integer value.
const MOST_BYTES: usize = 512 << 20;

/// They are at most this share (one in N) of the memory available.
const MEMORY_SHARE: u64 = 8;

/// The rows one batch of a run's edges holds.
const BATCH_ROWS: usize = 1 << 16;

/// The name of the value's column in the read.
const VALUE: &str = "__ursa_partition_value";

/// The edges of a call, planned to be read once, and the call over them.
pub(super) struct EdgeSplit {
    state: Arc<SessionState>,
    /// The call, optimized, over [`Self::table`] in place of the edge table
    /// filtered to a value.
    template: LogicalPlan,
    table: Arc<SplitEdges>,
    source: Arc<Source>,
    order: Order,
    files: Arc<Vec<FileIdentity>>,
    /// The edge table and the partition's expression, for
    /// [`Self::keeps_order`].
    edges: LogicalPlan,
    value: Expr,
    /// The source and destination columns, by their places in the edge table.
    ends: [usize; 2],
}

/// What is known of the order of a run's rows (see the module docs).
enum Order {
    /// The filtered plan gives them in the order they are read in.
    AsRead,
    /// It gives them in no fixed order.
    Unordered,
    /// It depends on the value.
    ByBranch(Branches),
}

/// The branches of the `UNION ALL` the edge table is.
struct Branches {
    /// What each branch's value is.
    values: Vec<BranchValue>,
    /// Whether each branch alone keeps an order.
    ordered: Vec<bool>,
}

/// What a branch gives as the value of its rows, which says whether the plan
/// filtered to a value still has the branch.
enum BranchValue {
    /// A constant: only the plan filtered to it has the branch.
    Constant(ScalarValue),
    /// A column as it is stored, with no other condition on it: any may.
    Column,
    /// Something else, which a filter may contradict.
    Unknown,
}

impl Branches {
    /// Whether the plan filtered to `value`, whose rows all come from the
    /// branch `from`, keeps an order; `None` if that is not certain.
    fn keep_order(&self, value: &ScalarValue, from: usize) -> Option<bool> {
        if matches!(&self.values[from], BranchValue::Constant(v) if v != value) {
            return None;
        }
        let mut certain = true;
        for (i, other) in self.values.iter().enumerate() {
            match other {
                _ if i == from => {}
                // It stays, with no rows of this value: a union still.
                BranchValue::Column => return Some(false),
                BranchValue::Constant(v) if v == value => return Some(false),
                BranchValue::Constant(_) => {}
                BranchValue::Unknown => certain = false,
            }
        }
        certain.then_some(self.ordered[from])
    }
}

impl EdgeSplit {
    /// The call `template` of a [`super::apply::GraphApplyNode`] planned over
    /// edges read once; `None` when they are to be read run by run.
    pub(super) async fn plan(
        template: &LogicalPlan,
        state: &Arc<SessionState>,
        context: &Arc<TaskContext>,
    ) -> Result<Option<Self>> {
        let Some((edges, value)) = partitioned_edges(template)? else {
            return Ok(None);
        };
        // Compared as a hash of their bytes does, but for floats (0.0 and
        // -0.0) and nested values.
        let of = value.get_type(edges.schema())?;
        if of.is_nested() || of.is_floating() || of == DataType::Null || value.is_volatile() {
            return Ok(None);
        }
        // The edge table is one table, by one name.
        let Some(Some(name)) = edges.schema().iter().next().map(|(n, _)| n.cloned()) else {
            return Ok(None);
        };
        if edges.schema().iter().any(|(n, _)| n != Some(&name)) {
            return Ok(None);
        }
        let Some(ends) = ends(template, &edges) else {
            return Ok(None);
        };

        let table = Arc::new(SplitEdges {
            schema: Arc::new(edges.schema().as_arrow().clone()),
            keys: Mutex::default(),
            run: Mutex::default(),
        });
        let scan = LogicalPlanBuilder::scan(
            name.clone(),
            provider_as_source(Arc::clone(&table) as Arc<dyn TableProvider>),
            None,
        )?
        .build()?;
        let template = template
            .clone()
            .transform_down(|node| match run_filter(&node) {
                Some(_) => Ok(Transformed::new(
                    scan.clone(),
                    true,
                    TreeNodeRecursion::Jump,
                )),
                None => Ok(Transformed::no(node)),
            })?
            .data;
        let template = state.optimize(&template)?;

        // The columns each reader of the table takes, and all of them.
        let mut readers: Vec<Vec<usize>> = Vec::new();
        template.apply(|node| {
            if let LogicalPlan::TableScan(scan) = node {
                if SplitEdges::of(scan).is_some() {
                    let columns = match &scan.projection {
                        Some(columns) => columns.clone(),
                        None => (0..table.schema.fields().len()).collect(),
                    };
                    if !readers.contains(&columns) {
                        readers.push(columns);
                    }
                }
            }
            Ok(TreeNodeRecursion::Continue)
        })?;
        let mut columns: Vec<usize> = readers.iter().flatten().copied().chain(ends).collect();
        columns.sort_unstable();
        columns.dedup();

        let logical = state.optimize(&read_of(&edges, &name, &columns, &value)?)?;
        if !readable(&logical)? {
            return Ok(None);
        }
        let read = physical(state, &logical).await?;
        let most = available_memory()
            .and_then(|bytes| usize::try_from(bytes / MEMORY_SHARE).ok())
            .map_or(MOST_BYTES, |share| share.min(MOST_BYTES));
        // Eight bytes a column, at least for the ids.
        let rows = plan_rows(&read).map_or(0, |(rows, _)| rows);
        if rows.saturating_mul(8 * (columns.len() as u64 + 1)) > most as u64 {
            return Ok(None);
        }
        let Some((order, branch_of)) = order(state, &logical, &read).await? else {
            return Ok(None);
        };

        // The index of a value's edges is found again by what they are.
        let mut keys = HashMap::new();
        for columns in readers {
            let plan = state.optimize(&read_of(&edges, &name, &columns, &value)?)?;
            if let Some(key) = fingerprint(&plan) {
                keys.insert(columns, key);
            }
        }
        let files = match keys.is_empty() {
            true => Vec::new(),
            false => file_identities(&read, context).await?,
        };
        *table.keys.lock().unwrap_or_else(|e| e.into_inner()) = keys;
        Ok(Some(Self {
            state: Arc::clone(state),
            template,
            table,
            source: Arc::new(Source {
                read,
                columns,
                branch_of,
                most,
                rows: tokio::sync::OnceCell::new(),
            }),
            order,
            files: Arc::new(files),
            edges,
            value,
            ends,
        }))
    }

    /// The call's rows, run over the edges of `value`.
    pub(super) async fn call(
        &self,
        value: &ScalarValue,
        context: &Arc<TaskContext>,
    ) -> Result<Vec<RecordBatch>> {
        let ordered = match &self.order {
            Order::AsRead => true,
            Order::Unordered => false,
            Order::ByBranch(branches) => self.by_branch(branches, value, context).await?,
        };
        *self.table.run.lock().unwrap_or_else(|e| e.into_inner()) = Some(RunEdges {
            source: Arc::clone(&self.source),
            value: value.clone(),
            ordered,
            files: Arc::clone(&self.files),
        });
        let plan = physical_of(&self.state, &self.template).await?;
        collect(plan, Arc::clone(context)).await
    }

    /// Whether the plan filtered to `value` keeps the order the rows of
    /// `value` are read in, or none is needed.
    async fn by_branch(
        &self,
        branches: &Branches,
        value: &ScalarValue,
        context: &Arc<TaskContext>,
    ) -> Result<bool> {
        let rows = self.source.rows(context).await?;
        let Some(of_value) = rows.of(value)? else {
            return Ok(false);
        };
        let from = match of_value.from {
            _ if of_value.rows.len() < 2 => return Ok(true),
            // Rows of two branches: neither was dropped.
            From::Several => return Ok(false),
            From::Branch(branch) => branch,
        };
        if let Some(keeps) = branches.keep_order(value, from) {
            return Ok(keeps);
        }
        // Sorted already, without a tie: the same with the sort and without.
        if rows.are_sorted(of_value, self.source.places(&self.ends)?)? {
            return Ok(true);
        }
        self.keeps_order(value).await
    }

    /// Whether the edge table's plan filtered to `value` keeps an order: the
    /// plan is made to see.
    async fn keeps_order(&self, value: &ScalarValue) -> Result<bool> {
        let ends = self
            .ends
            .map(|i| Expr::Column(Column::from(self.edges.schema().qualified_field(i))));
        let plan = LogicalPlanBuilder::from(self.edges.clone())
            .filter(self.value.clone().eq(Expr::Literal(value.clone(), None)))?
            .project(ends)?
            .build()?;
        let plan = physical(&self.state, &self.state.optimize(&plan)?).await?;
        Ok(preserves_order(&plan))
    }
}

/// The physical plan of the optimized `plan`.
async fn physical_of(
    state: &Arc<SessionState>,
    plan: &LogicalPlan,
) -> Result<Arc<dyn ExecutionPlan>> {
    state
        .query_planner()
        .create_physical_plan(plan, state.as_ref())
        .await
}

/// [`physical_of`], without the round-robin repartitions that lose the order
/// of its rows, as a graph node reads it.
async fn physical(state: &Arc<SessionState>, plan: &LogicalPlan) -> Result<Arc<dyn ExecutionPlan>> {
    without_round_robin(physical_of(state, plan).await?)
}

/// If `node` is the edge table filtered to the value of a run
/// ([`super::partition::Partition::edges`]): the edge table, and the
/// partition's expression.
fn run_filter(node: &LogicalPlan) -> Option<(&LogicalPlan, &Expr)> {
    let LogicalPlan::Filter(filter) = node else {
        return None;
    };
    let Expr::BinaryExpr(BinaryExpr {
        left,
        op: Operator::Eq,
        right,
    }) = &filter.predicate
    else {
        return None;
    };
    match right.as_ref() {
        Expr::OuterReferenceColumn(_, c)
            if c.relation.as_ref().is_some_and(|r| r.table() == VALUES) =>
        {
            Some((&filter.input, left))
        }
        _ => None,
    }
}

/// The edge table `template` is run over and the partition's expression;
/// `None` if it refers to its value in any other place.
fn partitioned_edges(template: &LogicalPlan) -> Result<Option<(LogicalPlan, Expr)>> {
    let mut found: Option<(LogicalPlan, Expr)> = None;
    let mut other = false;
    template.apply_with_subqueries(|node| {
        if let Some((edges, value)) = run_filter(node) {
            match &found {
                Some((e, v)) if e != edges || v != value => other = true,
                Some(_) => {}
                None => found = Some((edges.clone(), value.clone())),
            }
            return Ok(TreeNodeRecursion::Jump);
        }
        for e in node.expressions() {
            other |= e.exists(|e| Ok(matches!(e, Expr::OuterReferenceColumn(..))))?;
        }
        Ok(TreeNodeRecursion::Continue)
    })?;
    Ok(found.filter(|_| !other))
}

/// The places in `edges` of the source and destination columns of the graph
/// call `template` makes.
fn ends(template: &LogicalPlan, edges: &LogicalPlan) -> Option<[usize; 2]> {
    let mut found = None;
    let _ = template.apply(|node| {
        if let LogicalPlan::Extension(Extension { node }) = node {
            if let Some(node) = node.as_any().downcast_ref::<GraphAlgorithmNode>() {
                let place = |e: &Expr| match e {
                    Expr::Column(c) => edges.schema().maybe_index_of_column(c),
                    _ => None,
                };
                found = place(&node.source).zip(place(&node.destination));
                return Ok(TreeNodeRecursion::Stop);
            }
        }
        Ok(TreeNodeRecursion::Continue)
    });
    found.map(|(source, destination)| [source, destination])
}

/// The read of `columns` of `edges`, a table named `name`, and of `value`,
/// where it is not NULL.
fn read_of(
    edges: &LogicalPlan,
    name: &TableReference,
    columns: &[usize],
    value: &Expr,
) -> Result<LogicalPlan> {
    let schema = edges.schema();
    let columns = columns
        .iter()
        .map(|&i| Expr::Column(Column::new(Some(name.clone()), schema.field(i).name())));
    LogicalPlanBuilder::from(edges.clone())
        .filter(value.clone().is_not_null())?
        .project(columns.chain([value.clone().alias(VALUE)]))?
        .build()
}

/// Whether the rows of `plan`, read once and split by value, are the rows it
/// gives filtered to each value: whether it is made only of nodes whose rows
/// do not depend on which others are read. A limit's do, and so may a window
/// function's and a sum of floats, by its last bit; `random()` gives others
/// each time.
fn readable(plan: &LogicalPlan) -> Result<bool> {
    let mut readable = true;
    plan.apply(|node| {
        readable = match node {
            LogicalPlan::Projection(_)
            | LogicalPlan::Filter(_)
            | LogicalPlan::SubqueryAlias(_)
            | LogicalPlan::Union(_)
            | LogicalPlan::EmptyRelation(_)
            | LogicalPlan::Values(_) => true,
            LogicalPlan::TableScan(scan) => scan.fetch.is_none(),
            LogicalPlan::Join(join) => join.join_type == JoinType::Inner,
            LogicalPlan::Aggregate(aggregate) => {
                let groups = aggregate.schema.fields().len() - aggregate.aggr_expr.len();
                aggregate
                    .schema
                    .fields()
                    .iter()
                    .skip(groups)
                    .all(|f| !f.data_type().is_floating() && !f.data_type().is_nested())
            }
            _ => false,
        };
        for e in node.expressions() {
            readable &= !e.is_volatile()
                && !e.exists(|e| {
                    Ok(matches!(
                        e,
                        Expr::ScalarSubquery(_)
                            | Expr::Exists(_)
                            | Expr::InSubquery(_)
                            | Expr::SetComparison(_)
                            | Expr::OuterReferenceColumn(..)
                            | Expr::Placeholder(_)
                    ))
                })?;
        }
        Ok(match readable {
            true => TreeNodeRecursion::Continue,
            false => TreeNodeRecursion::Stop,
        })
    })?;
    Ok(readable)
}

/// What is known of the order of the rows `read` (planned from the optimized
/// `logical`) gives for a value, and the branch each of its partitions is of,
/// if it is a `UNION ALL`; `None` if nothing is.
async fn order(
    state: &Arc<SessionState>,
    logical: &LogicalPlan,
    read: &Arc<dyn ExecutionPlan>,
) -> Result<Option<(Order, Vec<usize>)>> {
    if preserves_order(read) {
        return Ok(Some((Order::AsRead, Vec::new())));
    }
    let mut node = logical;
    let union = loop {
        match node {
            LogicalPlan::Projection(p) => node = &p.input,
            LogicalPlan::Filter(f) => node = &f.input,
            LogicalPlan::SubqueryAlias(a) => node = &a.input,
            // Neither goes away for a value.
            LogicalPlan::Aggregate(_) | LogicalPlan::Join(_) => {
                return Ok(Some((Order::Unordered, Vec::new())))
            }
            LogicalPlan::Union(union) => break union,
            _ => return Ok(None),
        }
    };
    let mut exec = read;
    while exec.downcast_ref::<ProjectionExec>().is_some()
        || exec.downcast_ref::<FilterExec>().is_some()
    {
        exec = exec.children()[0];
    }
    let Some(branches) = exec.downcast_ref::<UnionExec>().map(|u| u.children()) else {
        return Ok(None);
    };
    if branches.len() != union.inputs.len() {
        return Ok(None);
    }
    let branch_of: Vec<usize> = branches
        .iter()
        .enumerate()
        .flat_map(|(i, b)| vec![i; b.output_partitioning().partition_count()])
        .collect();
    let mut values = Vec::with_capacity(union.inputs.len());
    for input in &union.inputs {
        // The read as it is with this branch alone.
        let alone = logical.clone().transform_down(|node| match node {
            LogicalPlan::Union(Union { schema, .. }) => Ok(Transformed::new(
                LogicalPlan::Union(Union {
                    inputs: vec![Arc::clone(input)],
                    schema,
                }),
                true,
                TreeNodeRecursion::Stop,
            )),
            node => Ok(Transformed::no(node)),
        })?;
        let alone = state.optimize(&alone.data)?;
        let last = alone.schema().fields().len() - 1;
        values.push(branch_value(&alone, last));
    }
    let ordered = branches.into_iter().map(preserves_order).collect();
    Ok(Some((
        Order::ByBranch(Branches { values, ordered }),
        branch_of,
    )))
}

/// What column `column` of `plan` is.
fn branch_value(plan: &LogicalPlan, column: usize) -> BranchValue {
    let is_present = |e: &Expr| matches!(e, Expr::IsNotNull(e) if matches!(**e, Expr::Column(_)));
    match plan {
        LogicalPlan::Projection(p) => match p.expr[column].clone().unalias_nested().data {
            Expr::Literal(value, _) => BranchValue::Constant(value),
            Expr::Column(c) => match p.input.schema().maybe_index_of_column(&c) {
                Some(i) => branch_value(&p.input, i),
                None => BranchValue::Unknown,
            },
            _ => BranchValue::Unknown,
        },
        LogicalPlan::SubqueryAlias(a) => branch_value(&a.input, column),
        LogicalPlan::Filter(f) => match branch_value(&f.input, column) {
            BranchValue::Column if !is_present(&f.predicate) => BranchValue::Unknown,
            value => value,
        },
        LogicalPlan::Values(_) => BranchValue::Column,
        LogicalPlan::TableScan(scan) if scan.filters.iter().all(is_present) => BranchValue::Column,
        _ => BranchValue::Unknown,
    }
}

/// The read of a call's edges, and its rows once a run needed them.
struct Source {
    read: Arc<dyn ExecutionPlan>,
    /// The columns read, by their places in the edge table.
    columns: Vec<usize>,
    /// The branch of a `UNION ALL` each partition is of.
    branch_of: Vec<usize>,
    /// The most bytes to keep.
    most: usize,
    rows: tokio::sync::OnceCell<Rows>,
}

impl fmt::Debug for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Source(columns {:?})", self.columns)
    }
}

impl Source {
    async fn rows(&self, context: &Arc<TaskContext>) -> Result<&Rows> {
        self.rows.get_or_try_init(|| self.read(context)).await
    }

    /// The places among the columns read of the edge table's `columns`.
    fn places<'a>(&self, columns: impl IntoIterator<Item = &'a usize>) -> Result<Vec<usize>> {
        columns
            .into_iter()
            .map(|c| {
                self.columns
                    .binary_search(c)
                    .map_err(|_| DataFusionError::Internal(format!("edge column {c} was not read")))
            })
            .collect()
    }

    async fn read(&self, context: &Arc<TaskContext>) -> Result<Rows> {
        let plan = match self.branch_of.is_empty() && !cfg!(target_arch = "wasm32") {
            true => in_units(&self.read, context.session_config().options(), UNIT_BYTES),
            false => Arc::clone(&self.read),
        };
        let reservation =
            MemoryConsumer::new("the edges of partition =>").register(context.memory_pool());
        let n = self.columns.len();
        let mut rows = Rows {
            batches: Vec::new(),
            values: RowConverter::new(vec![SortField::new(
                self.read.schema().field(n).data_type().clone(),
            )])?,
            of: Vec::new(),
            by_value: HashMap::new(),
            reservation,
        };
        let mut batches = InOrder::new(&plan, context);
        while let Some(batch) = batches.next().await {
            let batch = batch?;
            if batch.num_rows() == 0 {
                continue;
            }
            let branch = self.branch_of.get(batches.partition()).copied();
            rows.push(&batch, n, branch.unwrap_or(0))?;
            if rows.reservation.size() > self.most {
                return Err(DataFusionError::ResourcesExhausted(
                    "the edges are too many to keep in memory".into(),
                ));
            }
        }
        Ok(rows)
    }
}

/// The edges read, and which are of which value.
struct Rows {
    batches: Vec<RecordBatch>,
    values: RowConverter,
    of: Vec<OfValue>,
    /// Each value's place in `of`, by its bytes.
    by_value: HashMap<Box<[u8]>, usize>,
    reservation: MemoryReservation,
}

/// The rows of one value, in the order read, each a batch and a row of it.
struct OfValue {
    rows: Vec<(u32, u32)>,
    from: From,
}

/// Which branches of a `UNION ALL` a value's rows come from.
#[derive(Clone, Copy, PartialEq)]
enum From {
    Branch(usize),
    Several,
}

impl Rows {
    /// Add `batch`, whose first `n` columns are the edges' and whose next is
    /// their value, read from the branch `branch`.
    fn push(&mut self, batch: &RecordBatch, n: usize, branch: usize) -> Result<()> {
        let at = u32::try_from(self.batches.len()).map_err(|_| too_many())?;
        let values = self
            .values
            .convert_columns(&[Arc::clone(batch.column(n))])?;
        // Rows of one value tend to come together.
        let mut last: Option<usize> = None;
        for (row, value) in values.iter().enumerate() {
            let same = last.filter(|_| row > 0 && values.row(row - 1) == value);
            let place = match same.or_else(|| self.by_value.get(value.as_ref()).copied()) {
                Some(place) => place,
                None => {
                    self.of.push(OfValue {
                        rows: Vec::new(),
                        from: From::Branch(branch),
                    });
                    let place = self.of.len() - 1;
                    self.by_value.insert(value.as_ref().into(), place);
                    place
                }
            };
            let of = &mut self.of[place];
            if of.from != From::Branch(branch) {
                of.from = From::Several;
            }
            of.rows.push((at, row as u32));
            last = Some(place);
        }
        let columns: Vec<ArrayRef> = batch.columns()[..n].iter().map(compact).collect();
        let bytes: usize = columns.iter().map(|c| c.get_array_memory_size()).sum();
        self.reservation
            .try_grow(bytes + batch.num_rows() * size_of::<(u32, u32)>())?;
        let schema = Arc::new(batch.schema().project(&(0..n).collect::<Vec<_>>())?);
        self.batches.push(RecordBatch::try_new_with_options(
            schema,
            columns,
            &RecordBatchOptions::new().with_row_count(Some(batch.num_rows())),
        )?);
        Ok(())
    }

    /// The rows of `value`, if there are any.
    fn of(&self, value: &ScalarValue) -> Result<Option<&OfValue>> {
        let key = self.values.convert_columns(&[value.to_array()?])?;
        Ok(self
            .by_value
            .get(key.row(0).as_ref())
            .map(|&place| &self.of[place]))
    }

    /// The columns `columns` (by their places among those read) of `rows`.
    fn take(&self, rows: &[(u32, u32)], columns: &[usize]) -> Result<Vec<ArrayRef>> {
        let picks: Vec<(usize, usize)> = rows
            .iter()
            .map(|&(batch, row)| (batch as usize, row as usize))
            .collect();
        columns
            .iter()
            .map(|&c| {
                let arrays: Vec<&dyn Array> =
                    self.batches.iter().map(|b| b.column(c).as_ref()).collect();
                Ok(interleave(&arrays, &picks)?)
            })
            .collect()
    }

    /// Whether the rows of `of` rise by the columns `columns`, NULLs last,
    /// with no two the same.
    fn are_sorted(&self, of: &OfValue, columns: Vec<usize>) -> Result<bool> {
        let columns = self.take(&of.rows, &columns)?;
        let options = SortOptions {
            descending: false,
            nulls_first: false,
        };
        let fields = columns
            .iter()
            .map(|c| SortField::new_with_options(c.data_type().clone(), options))
            .collect();
        let rows = RowConverter::new(fields)?.convert_columns(&columns)?;
        Ok((1..rows.num_rows()).all(|i| rows.row(i - 1) < rows.row(i)))
    }
}

fn too_many() -> DataFusionError {
    DataFusionError::ResourcesExhausted("the edges are in too many batches".into())
}

/// `column` without the buffers it shares with rows that are not its own: a
/// view of strings holds whole pages of the file it was read from.
fn compact(column: &ArrayRef) -> ArrayRef {
    match column.as_any().downcast_ref::<StringViewArray>() {
        Some(views) => Arc::new(views.gc()),
        None => Arc::clone(column),
    }
}

/// The edge table of a run: the rows of the value being run. The runs are one
/// after another, each planned once it is set here.
pub(super) struct SplitEdges {
    schema: SchemaRef,
    /// By the columns read, the fingerprint of the read of them and the value.
    keys: Mutex<HashMap<Vec<usize>, String>>,
    run: Mutex<Option<RunEdges>>,
}

/// The edges of one run.
#[derive(Debug, Clone)]
struct RunEdges {
    source: Arc<Source>,
    value: ScalarValue,
    ordered: bool,
    files: Arc<Vec<FileIdentity>>,
}

impl fmt::Debug for SplitEdges {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SplitEdges")
    }
}

impl SplitEdges {
    /// The table `scan` reads, if it is one.
    fn of(scan: &datafusion::logical_expr::TableScan) -> Option<Arc<dyn TableProvider>> {
        source_as_provider(&scan.source)
            .ok()
            .filter(|p| p.downcast_ref::<Self>().is_some())
    }

    fn run(&self) -> Option<RunEdges> {
        self.run.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// What `columns` of the run's edges are, for [`fingerprint`]; `None` if
    /// they have no stable identity.
    pub(super) fn key(&self, columns: Option<&[usize]>) -> Option<String> {
        let columns = match columns {
            Some(columns) => columns.to_vec(),
            None => (0..self.schema.fields().len()).collect(),
        };
        let keys = self.keys.lock().unwrap_or_else(|e| e.into_inner());
        let read = keys.get(&columns)?;
        let value = self.run()?.value;
        Some(format!(
            "the edges whose {VALUE} is {value:?} ({}) of\n{read}",
            value.data_type()
        ))
    }
}

#[async_trait]
impl TableProvider for SplitEdges {
    fn schema(&self) -> SchemaRef {
        Arc::clone(&self.schema)
    }

    fn table_type(&self) -> TableType {
        TableType::Temporary
    }

    async fn scan(
        &self,
        _state: &dyn Session,
        projection: Option<&Vec<usize>>,
        _filters: &[Expr],
        _limit: Option<usize>,
    ) -> Result<Arc<dyn ExecutionPlan>> {
        let run = self.run().ok_or_else(|| {
            DataFusionError::Internal("the edges of a partition => run have no value".into())
        })?;
        let (schema, columns) = match projection {
            Some(columns) => (Arc::new(self.schema.project(columns)?), columns.clone()),
            None => (
                Arc::clone(&self.schema),
                (0..self.schema.fields().len()).collect(),
            ),
        };
        let columns = run.source.places(&columns)?;
        Ok(Arc::new(PartitionRowsExec {
            properties: Arc::new(PlanProperties::new(
                EquivalenceProperties::new(schema),
                Partitioning::UnknownPartitioning(1),
                EmissionType::Incremental,
                Boundedness::Bounded,
            )),
            columns,
            run,
        }))
    }
}

/// The edges of one run of a `partition =>` call (see the module docs).
#[derive(Debug)]
pub(super) struct PartitionRowsExec {
    run: RunEdges,
    /// The columns given, by their places among those read.
    columns: Vec<usize>,
    properties: Arc<PlanProperties>,
}

impl PartitionRowsExec {
    /// Whether the rows come in the order of the edge table's rows; if not, in
    /// none that means anything.
    pub(super) fn ordered(&self) -> bool {
        self.run.ordered
    }

    /// The files the edges are read from.
    pub(super) fn files(&self) -> &[FileIdentity] {
        &self.run.files
    }
}

impl DisplayAs for PartitionRowsExec {
    fn fmt_as(&self, _t: DisplayFormatType, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "PartitionRowsExec: value={}", self.run.value)
    }
}

impl ExecutionPlan for PartitionRowsExec {
    fn name(&self) -> &str {
        "PartitionRowsExec"
    }

    fn properties(&self) -> &Arc<PlanProperties> {
        &self.properties
    }

    fn children(&self) -> Vec<&Arc<dyn ExecutionPlan>> {
        Vec::new()
    }

    fn apply_expressions(
        &self,
        _f: &mut dyn FnMut(&Arc<dyn PhysicalExpr>) -> Result<TreeNodeRecursion>,
    ) -> Result<TreeNodeRecursion> {
        Ok(TreeNodeRecursion::Continue)
    }

    fn with_new_children(
        self: Arc<Self>,
        _children: Vec<Arc<dyn ExecutionPlan>>,
    ) -> Result<Arc<dyn ExecutionPlan>> {
        Ok(self)
    }

    /// How many rows there are, once they are read.
    fn statistics_from_inputs(
        &self,
        _input_stats: &[Arc<Statistics>],
        _args: &StatisticsArgs,
    ) -> Result<Arc<Statistics>> {
        let mut statistics = Statistics::new_unknown(&self.schema());
        if let Some(rows) = self.run.source.rows.get() {
            let n = rows.of(&self.run.value)?.map_or(0, |of| of.rows.len());
            statistics.num_rows = Precision::Exact(n);
        }
        Ok(Arc::new(statistics))
    }

    fn execute(
        &self,
        partition: usize,
        context: Arc<TaskContext>,
    ) -> Result<SendableRecordBatchStream> {
        if partition != 0 {
            return Err(DataFusionError::Internal(format!(
                "PartitionRowsExec has one partition; asked for {partition}"
            )));
        }
        let (run, columns, schema) = (self.run.clone(), self.columns.clone(), self.schema());
        let batches = futures::stream::try_unfold(0, move |at| {
            let (run, columns) = (run.clone(), columns.clone());
            let (schema, context) = (Arc::clone(&schema), Arc::clone(&context));
            async move {
                let rows = run.source.rows(&context).await?;
                let of = rows
                    .of(&run.value)?
                    .map_or(&[][..], |of| of.rows.as_slice());
                if at >= of.len() {
                    return Ok(None);
                }
                let end = of.len().min(at + BATCH_ROWS);
                let batch = RecordBatch::try_new_with_options(
                    schema,
                    rows.take(&of[at..end], &columns)?,
                    &RecordBatchOptions::new().with_row_count(Some(end - at)),
                )?;
                Ok(Some((batch, end)))
            }
        });
        Ok(Box::pin(RecordBatchStreamAdapter::new(
            self.schema(),
            batches,
        )))
    }
}
