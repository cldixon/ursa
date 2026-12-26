//! How many walks a quantified edge has, by length or by one of their ends,
//! without listing them (URSA-80).
//!
//! `-[]->{1,3}` under `WALK` is every walk of one to three edges, and a path
//! search holds an entry for each prefix of each: a histogram of their
//! lengths over a graph of a few million edges is hundreds of millions of
//! entries, refused past `ursa.max_paths`. A [`WalkCountNode`] stands for a
//! [`PathSearchNode`] whose walks are only counted (see
//! [`super::match_count`]) and holds a number per node instead
//! ([`ursa_core::algo::walks`]): no path, so `ursa.max_paths` does not limit
//! how many are counted. Its rows are the counts that are not 0, by the
//! columns of the search it is asked for ([`By`]).
//!
//! A count is a `BIGINT`. One that does not fit is an error, not a wrapped
//! number: the walks between a few nodes pass 2^63 at a few dozen edges.
//! `ursa.max_paths` still limits the rows of a count by length and node,
//! which are at most one per walk, so nothing a search could list is refused.

use std::fmt;
use std::ops::{ControlFlow, Range};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use datafusion::arrow::array::{Array, ArrayRef, Int64Array};
use datafusion::arrow::compute::cast;
use datafusion::arrow::datatypes::{DataType, Field, Schema, SchemaRef};
use datafusion::arrow::record_batch::{RecordBatch, RecordBatchOptions};
use datafusion::common::tree_node::TreeNodeRecursion;
use datafusion::common::{DFSchema, DFSchemaRef};
use datafusion::error::{DataFusionError, Result};
use datafusion::execution::{SendableRecordBatchStream, TaskContext};
use datafusion::logical_expr::{Expr, LogicalPlan, UserDefinedLogicalNodeCore};
use datafusion::physical_expr::{EquivalenceProperties, Partitioning, PhysicalExpr};
use datafusion::physical_plan::execution_plan::{Boundedness, EmissionType};
use datafusion::physical_plan::stream::RecordBatchStreamAdapter;
use datafusion::physical_plan::{
    replace_children_if_necessary, DisplayAs, DisplayFormatType, ExecutionPlan, PlanProperties,
};
use futures::TryStreamExt;
use ursa_core::algo::triangle_match::Step;
use ursa_core::algo::walks::{ending_at, starting_at, walks_by_length, Ended, Scratch};
use ursa_core::{IdMap, Topology};

use super::exec::{search_keys, searched_index, PathSearchExec};
use super::id_batches::{key_at, split};
use super::path_search::{gather_keys, Goals, PathSearchNode, Search, END, LENGTH, START};
use super::pattern::Direction;
use super::triangles::StopOnDrop;

/// The number of walks.
pub const WALKS: &str = "__walks";

/// Rows per output batch.
const BATCH_ROWS: usize = 8192;

/// What walks are counted by: columns of the search. Not by both ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd)]
pub struct By {
    pub start: bool,
    pub end: bool,
    pub length: bool,
}

impl By {
    /// The columns' names, in the search's order.
    pub fn columns(self) -> impl Iterator<Item = &'static str> {
        [(self.start, START), (self.end, END), (self.length, LENGTH)]
            .into_iter()
            .filter_map(|(given, name)| given.then_some(name))
    }
}

impl fmt::Display for By {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names: Vec<_> = self.columns().collect();
        write!(f, "by=[{}]", names.join(", "))
    }
}

/// The walks of a path search, counted (see the module docs). Its inputs are
/// the search's.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct WalkCountNode {
    pub search: PathSearchNode,
    pub by: By,
    /// Whether rows are added up above, so all together must fit too.
    pub summed: bool,
    schema: DFSchemaRef,
}

impl WalkCountNode {
    pub fn try_new(search: PathSearchNode, by: By, summed: bool) -> Result<Self> {
        let from = UserDefinedLogicalNodeCore::schema(&search);
        let mut fields = by
            .columns()
            .map(|name| Ok(from.field_with_unqualified_name(name)?.as_ref().clone()))
            .collect::<Result<Vec<Field>>>()?;
        fields.push(Field::new(WALKS, DataType::Int64, false));
        Ok(Self {
            schema: Arc::new(DFSchema::try_from(Schema::new(fields))?),
            search,
            by,
            summed,
        })
    }
}

impl PartialOrd for WalkCountNode {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        match self.search.partial_cmp(&other.search) {
            Some(std::cmp::Ordering::Equal) => {
                (self.by, self.summed).partial_cmp(&(other.by, other.summed))
            }
            unequal => unequal,
        }
    }
}

impl UserDefinedLogicalNodeCore for WalkCountNode {
    fn name(&self) -> &str {
        "WalkCount"
    }

    fn inputs(&self) -> Vec<&LogicalPlan> {
        self.search.inputs()
    }

    fn schema(&self) -> &DFSchemaRef {
        &self.schema
    }

    fn expressions(&self) -> Vec<Expr> {
        vec![]
    }

    fn fmt_for_explain(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "WalkCount: graph={}, search={}, {}",
            self.search.graph, self.search.search, self.by
        )
    }

    fn with_exprs_and_inputs(&self, exprs: Vec<Expr>, inputs: Vec<LogicalPlan>) -> Result<Self> {
        Ok(Self {
            search: self.search.with_exprs_and_inputs(exprs, inputs)?,
            ..self.clone()
        })
    }

    fn necessary_children_exprs(&self, output_columns: &[usize]) -> Option<Vec<Vec<usize>>> {
        self.search.necessary_children_exprs(output_columns)
    }

    /// A filter on the counts stays above them.
    fn prevent_predicate_push_down_columns(&self) -> std::collections::HashSet<String> {
        self.schema
            .fields()
            .iter()
            .map(|f| f.name().clone())
            .collect()
    }
}

/// Counts the walks of a [`PathSearchExec`], in its place: its children are
/// that search's.
#[derive(Debug)]
pub struct WalkCountExec {
    /// The [`PathSearchExec`], which does not run.
    search: Arc<dyn ExecutionPlan>,
    by: By,
    summed: bool,
    schema: SchemaRef,
    properties: Arc<PlanProperties>,
}

impl WalkCountExec {
    pub(super) fn new(node: &WalkCountNode, search: PathSearchExec) -> Self {
        let schema = Arc::new(node.schema.as_arrow().clone());
        Self::with(Arc::new(search), node.by, node.summed, schema)
    }

    fn with(search: Arc<dyn ExecutionPlan>, by: By, summed: bool, schema: SchemaRef) -> Self {
        let properties = Arc::new(PlanProperties::new(
            EquivalenceProperties::new(Arc::clone(&schema)),
            Partitioning::UnknownPartitioning(1),
            EmissionType::Final,
            Boundedness::Bounded,
        ));
        Self {
            search,
            by,
            summed,
            schema,
            properties,
        }
    }

    /// The search whose walks it counts.
    pub(super) fn search(&self) -> &PathSearchExec {
        self.search
            .downcast_ref::<PathSearchExec>()
            .expect("made from a path search")
    }

    /// This node over `search`, the same one with other children.
    pub(super) fn with_search(&self, search: Arc<dyn ExecutionPlan>) -> Self {
        Self::with(search, self.by, self.summed, Arc::clone(&self.schema))
    }
}

impl DisplayAs for WalkCountExec {
    fn fmt_as(&self, t: DisplayFormatType, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "WalkCountExec: {}, ", self.by)?;
        self.search().fmt_as(t, f)
    }
}

impl ExecutionPlan for WalkCountExec {
    fn name(&self) -> &str {
        "WalkCountExec"
    }

    fn properties(&self) -> &Arc<PlanProperties> {
        &self.properties
    }

    fn children(&self) -> Vec<&Arc<dyn ExecutionPlan>> {
        self.search.children()
    }

    fn benefits_from_input_partitioning(&self) -> Vec<bool> {
        self.search.benefits_from_input_partitioning()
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
        let search = replace_children_if_necessary(Arc::clone(&self.search), children)?;
        Ok(Arc::new(self.with_search(search)))
    }

    fn execute(
        &self,
        partition: usize,
        context: Arc<TaskContext>,
    ) -> Result<SendableRecordBatchStream> {
        if partition != 0 {
            return Err(DataFusionError::Internal(format!(
                "WalkCountExec has one partition; asked for {partition}"
            )));
        }
        let search = self.search();
        let shape = search.shape.clone();
        let input = Arc::clone(&search.input);
        let starts = Arc::clone(&search.starts);
        let targets = search.targets.clone();
        let (by, summed, schema) = (self.by, self.summed, Arc::clone(&self.schema));
        let max_rows = crate::options::max_paths(context.session_config());
        let run = async move {
            let (index, kept) = searched_index(&shape, input, &context).await?;
            let starts = search_keys(&starts, "start nodes", &shape.edges, &context).await?;
            let targets = match &targets {
                Some(t) => Some(search_keys(t, "target nodes", &shape.edges, &context).await?),
                None => None,
            };
            let stop = StopOnDrop(Arc::default());
            let flag = Arc::clone(&stop.0);
            let batches = crate::run_blocking(move || {
                let counting = Counting {
                    // With a condition on the edges, the graph of those it
                    // keeps.
                    topology: match &kept {
                        Some(kept) => kept.topology(&index.topology),
                        None => &index.topology,
                    },
                    ids: &index.ids,
                    search: &shape.search,
                    starts: &starts,
                    known_only: shape.known_only,
                    by,
                    max_rows,
                    stop: &flag,
                };
                let rows = counting.run(targets.as_ref())?;
                counting.batches(rows, summed, &schema)
            })
            .await
            .map_err(|e| DataFusionError::Execution(format!("counting walks failed: {e}")))??;
            drop(stop);
            Ok::<_, DataFusionError>(futures::stream::iter(batches.into_iter().map(Ok)))
        };
        Ok(Box::pin(RecordBatchStreamAdapter::new(
            Arc::clone(&self.schema),
            futures::stream::once(run).try_flatten(),
        )))
    }
}

/// One count of a search's walks.
struct Counting<'a> {
    topology: &'a Topology,
    ids: &'a IdMap,
    search: &'a Search,
    /// The start nodes' keys.
    starts: &'a ArrayRef,
    known_only: bool,
    by: By,
    /// The most rows a count by length and node may have.
    max_rows: Option<usize>,
    stop: &'a AtomicBool,
}

/// One row: a node (by start, the start's row; by end, the last node, or
/// `Err` with the row of a start that is no node of the index), a length and
/// a number of walks. What the count is not by is 0.
struct Row {
    node: std::result::Result<u32, u32>,
    length: u32,
    walks: u64,
}

impl Counting<'_> {
    fn run(&self, targets: Option<&ArrayRef>) -> Result<Vec<Row>> {
        let quantifier = self.search.quantifier;
        let (min, max) = (quantifier.min, quantifier.max.expect("a walk has a bound"));
        let step = match self.search.direction {
            Direction::Right => Step::Out,
            Direction::Left => Step::In,
            Direction::Any => Step::Both,
        };
        if min > max {
            return Ok(Vec::new());
        }
        let dense = self
            .ids
            .dense_from_array(self.starts.as_ref())
            .map_err(|e| DataFusionError::Execution(format!("in GRAPH_TABLE: {e}")))?;
        let goals = targets.map(|t| Goals::new(self.ids, t)).transpose()?;
        let ends: Option<Vec<u32>> = goals.as_ref().map(|g| {
            let mut ends: Vec<u32> = g.slots.keys().copied().collect();
            ends.sort_unstable();
            ends
        });
        let ends = ends.as_deref();
        // The starts that are nodes of the index, with their rows.
        let (mut rows, mut nodes) = (Vec::new(), Vec::new());
        let mut out = Vec::new();
        for (row, d) in dense.iter().enumerate() {
            if self.starts.is_null(row) {
                continue;
            }
            match d {
                Some(d) => {
                    rows.push(row as u32);
                    nodes.push(*d);
                }
                // A node with no edges has the walk of no edges alone.
                None if min == 0 && !self.known_only => {
                    let reached = match &goals {
                        None => true,
                        Some(g) => g.unknown.contains(&key_at(self.starts, row)?),
                    };
                    if reached {
                        out.push(Row {
                            node: if self.by.start {
                                Ok(row as u32)
                            } else {
                                Err(row as u32)
                            },
                            length: 0,
                            walks: 1,
                        });
                    }
                }
                None => {}
            }
        }
        if self.by.end {
            self.by_end(step, &nodes, ends, (min, max), &mut out)?;
        } else if self.by.start {
            self.by_start(step, (&rows, &nodes), ends, (min, max), &mut out)?;
        } else {
            let counts = walks_by_length(self.topology, step, &nodes, ends, (min, max), self.stop)
                .ok_or_else(stopped)?;
            out.extend(counts.into_iter().zip(min..).map(|(walks, length)| Row {
                node: Ok(0),
                length,
                walks,
            }));
            self.together(&mut out);
        }
        Ok(out)
    }

    /// Rows of a count by no node: one per length, or one.
    fn together(&self, out: &mut Vec<Row>) {
        let mut sums: Vec<Row> = Vec::new();
        for row in out.drain(..) {
            let length = if self.by.length { row.length } else { 0 };
            match sums.iter_mut().find(|r| r.length == length) {
                Some(sum) => sum.walks = sum.walks.saturating_add(row.walks),
                None => sums.push(Row {
                    node: Ok(0),
                    length,
                    walks: row.walks,
                }),
            }
        }
        *out = sums;
    }

    fn by_end(
        &self,
        step: Step,
        nodes: &[u32],
        ends: Option<&[u32]>,
        (min, max): (u32, u32),
        out: &mut Vec<Row>,
    ) -> Result<()> {
        // Every length's counts at once, when they are not told apart.
        let mut all = vec![
            0u64;
            if self.by.length {
                0
            } else {
                self.topology.n_nodes()
            }
        ];
        let mut full = Ok(());
        let ended = ending_at(
            self.topology,
            step,
            nodes,
            max,
            None,
            &mut Scratch::default(),
            self.stop,
            |length, level| {
                if length < min {
                    return ControlFlow::Continue(());
                }
                let mut keep = |v: u32, walks: u64| {
                    if self.by.length {
                        if walks > 0 {
                            out.push(Row {
                                node: Ok(v),
                                length,
                                walks,
                            });
                        }
                    } else {
                        let sum = &mut all[v as usize];
                        *sum = sum.saturating_add(walks);
                    }
                };
                match ends {
                    None => level.for_each(keep),
                    Some(ends) => ends.iter().for_each(|&v| keep(v, level.at(v))),
                }
                full = self.check_rows(out.len());
                match full.is_ok() {
                    true => ControlFlow::Continue(()),
                    false => ControlFlow::Break(()),
                }
            },
        );
        full?;
        if ended == Ended::Stopped {
            return Err(stopped());
        }
        out.extend(
            (0..)
                .zip(all)
                .filter(|(_, n)| *n > 0)
                .map(|(v, walks)| Row {
                    node: Ok(v),
                    length: 0,
                    walks,
                }),
        );
        Ok(())
    }

    fn by_start(
        &self,
        step: Step,
        (rows, nodes): (&[u32], &[u32]),
        ends: Option<&[u32]>,
        (min, max): (u32, u32),
        out: &mut Vec<Row>,
    ) -> Result<()> {
        // A few starts are followed one by one, while that reads less than a
        // pass over the graph's edges; else every node's walks are counted
        // at once, from their last nodes back.
        let before = out.len();
        let mut most = self.topology.n_edges() as u64;
        let mut scratch = Scratch::default();
        let mut followed = rows.len() <= 1024;
        for (&row, &node) in rows.iter().zip(nodes) {
            if !followed {
                break;
            }
            let mut all = 0u64;
            let ended = ending_at(
                self.topology,
                step,
                &[node],
                max,
                Some(&mut most),
                &mut scratch,
                self.stop,
                |length, level| {
                    if length >= min {
                        let walks = match ends {
                            None => level.total(),
                            Some(ends) => ends
                                .iter()
                                .fold(0u64, |sum, &v| sum.saturating_add(level.at(v))),
                        };
                        if self.by.length && walks > 0 {
                            out.push(Row {
                                node: Ok(row),
                                length,
                                walks,
                            });
                        }
                        all = all.saturating_add(walks);
                    }
                    ControlFlow::Continue(())
                },
            );
            match ended {
                Ended::Done if !self.by.length && all > 0 => out.push(Row {
                    node: Ok(row),
                    length: 0,
                    walks: all,
                }),
                Ended::Done => {}
                Ended::Stopped => return Err(stopped()),
                Ended::TooMany(_) => followed = false,
            }
        }
        if followed {
            return self.check_rows(out.len());
        }
        out.truncate(before);
        let mut all = vec![0u64; if self.by.length { 0 } else { nodes.len() }];
        let mut full = Ok(());
        let done = starting_at(self.topology, step, ends, max, self.stop, |length, ys| {
            if length < min {
                return ControlFlow::Continue(());
            }
            if self.by.length {
                for (&row, &node) in rows.iter().zip(nodes) {
                    let walks = ys[node as usize];
                    if walks > 0 {
                        out.push(Row {
                            node: Ok(row),
                            length,
                            walks,
                        });
                    }
                }
            } else {
                for (sum, &node) in all.iter_mut().zip(nodes) {
                    *sum = sum.saturating_add(ys[node as usize]);
                }
            }
            full = self.check_rows(out.len());
            match full.is_ok() {
                true => ControlFlow::Continue(()),
                false => ControlFlow::Break(()),
            }
        });
        full?;
        if !done {
            return Err(stopped());
        }
        out.extend(
            rows.iter()
                .zip(all)
                .filter(|(_, n)| *n > 0)
                .map(|(&row, walks)| Row {
                    node: Ok(row),
                    length: 0,
                    walks,
                }),
        );
        Ok(())
    }

    /// An error once a count by length and node has too many rows.
    fn check_rows(&self, rows: usize) -> Result<()> {
        match self.max_rows {
            Some(max) if self.by.length && rows > max => {
                Err(DataFusionError::Execution(format!(
                    "in GRAPH_TABLE: counting the walks of {} by length and node gives more than {max} rows (ursa.max_paths); count them by one of the two, lower the upper bound, or SET ursa.max_paths to a higher limit (0 for none)",
                    self.search
                )))
            }
            _ => Ok(()),
        }
    }

    /// The rows that count something, as batches of `schema`.
    fn batches(
        &self,
        mut rows: Vec<Row>,
        summed: bool,
        schema: &SchemaRef,
    ) -> Result<Vec<RecordBatch>> {
        rows.retain(|r| r.walks > 0);
        let most = match summed {
            true => rows.iter().map(|r| u128::from(r.walks)).sum(),
            false => u128::from(rows.iter().map(|r| r.walks).max().unwrap_or(0)),
        };
        if most > i64::MAX as u128 {
            return Err(DataFusionError::Execution(format!(
                "in GRAPH_TABLE: {} has more walks than a count can hold ({}); lower the upper bound",
                self.search,
                i64::MAX
            )));
        }
        let views = schema
            .fields()
            .iter()
            .any(|f| f.data_type() == &DataType::Utf8View);
        let every = self.ids.user_id_array();
        let keys = |nodes: Vec<u32>| gather_keys(self.starts, Some(&every), &nodes, views);
        let n = self.starts.len() as u32;
        let mut out = Vec::with_capacity(rows.len().div_ceil(BATCH_ROWS));
        for rows in rows.chunks(BATCH_ROWS) {
            let mut build = |part: Range<usize>| {
                let rows = &rows[part];
                let columns = schema
                    .fields()
                    .iter()
                    .map(|field| {
                        let column: ArrayRef = match field.name().as_str() {
                            START => {
                                let at = rows.iter().map(|r| r.node.unwrap_or_else(|row| row));
                                keys(at.collect())?
                            }
                            // The last node; or a start that is no node of
                            // the index, by its row.
                            END => keys(
                                rows.iter()
                                    .map(|r| r.node.map_or_else(|row| row, |node| n + node))
                                    .collect(),
                            )?,
                            LENGTH => Arc::new(Int64Array::from_iter_values(
                                rows.iter().map(|r| i64::from(r.length)),
                            )),
                            _ => Arc::new(Int64Array::from_iter_values(
                                rows.iter().map(|r| r.walks as i64),
                            )),
                        };
                        // Views, under `ursa.id_output = 'view'`.
                        Ok(match column.data_type() == field.data_type() {
                            true => column,
                            false => cast(&column, field.data_type())?,
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                Ok(RecordBatch::try_new_with_options(
                    Arc::clone(schema),
                    columns,
                    &RecordBatchOptions::new().with_row_count(Some(rows.len())),
                )?)
            };
            split(0..rows.len(), &mut build, &mut out)?;
        }
        Ok(out)
    }
}

fn stopped() -> DataFusionError {
    DataFusionError::Execution("counting walks was stopped".into())
}
