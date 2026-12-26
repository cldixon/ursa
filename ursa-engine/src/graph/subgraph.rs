//! A subgraph answered from the index of the graph it filters (URSA-46).
//!
//! A graph over a filtered view (`CREATE VIEW strong AS SELECT * FROM ties
//! WHERE weight >= 3`) is a graph of its own, and used to get an index of its
//! own: a read of every edge, every id hashed, a CSR built and stored. When
//! the session already holds the index of the unfiltered edges, the filter is
//! instead evaluated over their rows into an [`EdgeMask`], one bit per edge,
//! and the kernels run on that index through the mask.
//!
//! ## The node set
//!
//! **A masked subgraph returns exactly the rows a graph built from the kept
//! rows returns.** Its nodes are the endpoints of the kept edges (SQL/PGQ's
//! definition, and what a build of the filtered view gives), not the parent's
//! nodes, which the mask would give for free: a node with no kept edge has no
//! row and is not counted. The rows come in the subgraph's own first-seen
//! order ([`nodes_by_first_edge`]), which is *not* the parent's restricted to
//! the kept nodes, and a component is labelled by its first node in that
//! order. With a vertex table the nodes are its keys, edges or not, in both
//! graphs, so there the parent's nodes and order stay ([`View::nodes`] is
//! `None`).
//!
//! ## Which functions
//!
//! The parent's index numbers its nodes differently from the subgraph's own:
//! in another first-seen order, and relabelled by the parent's in-degrees. So
//! a kernel runs under the mask only when its result does not depend on the
//! numbering or on the count of nodes without an edge: see [`covers`], which
//! says why for each. A node with any call not covered builds the subgraph's
//! own index, as before; and once that index is held, every call uses it. So
//! does a call that costs more under the mask than that index, when the filter
//! keeps few edges ([`Needs`], [`FEW_KEPT`]).
//!
//! ## Which plans
//!
//! [`Subgraph::of`] takes an edge plan apart: filters, projections and
//! aliases over one file scan. The parent is the same scan and endpoint
//! columns with no filter, whatever views or aliases it was reached through
//! ([`bare`]), and its index must be held already, in the session or its
//! database: building the parent's to answer for the subgraph would cost more
//! than the subgraph's own. Anything else (a join, an aggregate, a `UNION`, a
//! `LIMIT`, a subquery or a volatile function in the filter, an in-memory
//! table) is no subgraph here.
//!
//! ## The cache
//!
//! A [`View`] (the mask and the nodes) is kept on the parent's
//! [`GraphIndex`], with the weights read for it ([`Views`]), keyed by the
//! subgraph's own index key: its plan's fingerprint and its files' identities. A changed file changes both keys,
//! so neither the old index nor its views are found again, and a view lives
//! at most as long as the index it masks.

use std::collections::HashSet;
use std::fmt;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use datafusion::arrow::array::{Array, ArrayRef, AsArray, BooleanArray, UInt32Array};
use datafusion::arrow::buffer::BooleanBuffer;
use datafusion::arrow::compute::{filter, take};
use datafusion::arrow::datatypes::UInt32Type;
use datafusion::common::tree_node::{Transformed, TreeNode};
use datafusion::common::Column;
use datafusion::error::{DataFusionError, Result};
use datafusion::execution::context::SessionState;
use datafusion::execution::TaskContext;
use datafusion::logical_expr::logical_plan::TableScanBuilder;
use datafusion::logical_expr::utils::conjunction;
use datafusion::logical_expr::{Expr, LogicalPlan, LogicalPlanBuilder, TableScan};
use datafusion::physical_plan::ExecutionPlan;
use ursa_core::algo::nodes_by_first_edge;
use ursa_core::catalog::Call;
use ursa_core::topology::{Direction, EdgeMask};

use super::exec::{
    index_key, preserves_order, without_round_robin, Edges, WeightReader, WeightedInput,
};
use super::in_order::{in_units, InOrder, UNIT_BYTES};
use super::index::{
    file_identities, fingerprint, portable_in, BuildInfo, GraphIndex, IndexCache, WeightCache,
    Weights, ONE_WAY_SAMPLE,
};
use super::node::Output;
use crate::notices::{self, NoticeLevel, Notifier};
use crate::options::IndexLayout;

/// Whether `output` can be computed on the parent's index under a mask, bit
/// for bit as on the subgraph's own. `layout` is the parent's.
///
/// Covered, as each value is a property of the kept edges alone:
///
/// - **Counts and exact integers**: `degree`, `triangle_count`,
///   `core_number`, `articulation_points`, `bridges` (named by its first
///   row); and what is one division of them: `clustering_coefficient`,
///   `transitivity`, `density`, `describe`, `avg_neighbor_degree`, and
///   `closeness` without the scaling.
/// - **`connected_components`**, weak and strong: a partition, its labels
///   renamed ([`View::relabel`]).
/// - **`harmonic`**: each node's sum runs over its own search's levels.
/// - **`strength`**, and `avg_neighbor_degree` with a weight along or against
///   the edges: each node's floating-point sum runs over its edges in row
///   order, which a mask keeps. Only in the plain layout: the compressed one
///   sorts a node's edges by the neighbour's number.
///
/// Not covered, because the bits depend on how nodes are numbered or counted:
///
/// - `pagerank`, `eigenvector`, `katz`, `hits`: 1/n, and sums over the nodes
///   in their order.
/// - `betweenness`, `edge_betweenness`, `efficiency`, `assortativity`: sums of
///   floats in node (or search) order; sampled sources are drawn by number.
/// - `closeness` and `harmonic` sampled: the sources are drawn by number.
/// - `closeness` scaled (the default): the share of the nodes reached; and
///   `degree` normalized: the share of the other nodes.
/// - `louvain`, `label_propagation`, `robustness`, the layouts: visit orders,
///   ties and starting positions follow the numbering.
/// - A sampled `avg_path_length` or `diameter`: the sources are drawn by
///   number, and `diameter` left to choose weighs the node count.
/// - Weighted `clustering_coefficient`, and `avg_neighbor_degree` with a
///   weight ignoring direction: sums over neighbours sorted by number.
///
/// Not covered, because an index of its own is faster: `eccentricity`, and
/// `avg_path_length` and `diameter` when exact. They search from every node and
/// test the mask on every edge of every search, 1.4 to 2.5 times the time with
/// 90% and 50% of 100,000 edges kept and 10 times with 5%, where the build saved
/// is a few milliseconds. (`harmonic` and `closeness` copy the kept edges first.)
pub(super) fn covers(output: &Output, layout: IndexLayout) -> bool {
    let weighted = output.weight.is_some();
    // `articulation_points`' stranded weight sums floats in search order.
    let spec = output.call.spec();
    if super::functions::outputs(spec)
        .get(output.field)
        .is_some_and(super::functions::needs_node_weights)
    {
        return false;
    }
    let in_row_order = layout == IndexLayout::Plain;
    match output.call {
        Call::Degree {
            normalized: false, ..
        }
        | Call::ConnectedComponents { .. }
        | Call::TriangleCount
        | Call::Transitivity
        | Call::CoreNumber
        | Call::ArticulationPoints
        | Call::Bridges
        | Call::Density { .. }
        | Call::Describe { .. } => true,
        Call::ClusteringCoefficient { .. }
        | Call::Harmonic {
            sample: None,
            sample_size: None,
            ..
        }
        | Call::Closeness {
            wf_improved: false,
            sample: None,
            sample_size: None,
            ..
        } => !weighted,
        Call::Strength { .. } => !weighted || in_row_order,
        Call::AvgNeighborDegree { direction } => {
            !weighted || (in_row_order && direction != Direction::Both)
        }
        _ => false,
    }
}

/// An edge plan that filters another graph's: that graph's edges (`base`),
/// and the filter over the rows of its scan.
#[derive(Clone)]
pub(super) struct Subgraph {
    /// The endpoints of every row of the scan: the parent's edge plan, but
    /// for the names of the views it is read through.
    base: LogicalPlan,
    /// One boolean per row of the scan: whether the filter keeps it.
    keep: LogicalPlan,
    state: Arc<SessionState>,
}

impl fmt::Debug for Subgraph {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Subgraph({})", self.keep.display())
    }
}

/// A plan taken apart into the scan under it, each of its columns as an
/// expression over the scan's, and the filters over the scan.
struct Parts {
    scan: TableScan,
    columns: Vec<Expr>,
    filters: Vec<Expr>,
}

impl Parts {
    /// `None` when `plan` is more than filters, projections and aliases over
    /// one scan.
    fn of(plan: &LogicalPlan) -> Option<Parts> {
        match plan {
            LogicalPlan::TableScan(scan) if scan.fetch.is_none() => Some(Parts {
                columns: columns(plan),
                filters: scan.filters.clone(),
                scan: scan.clone(),
            }),
            // Columns keep their places under an alias.
            LogicalPlan::SubqueryAlias(alias) => Parts::of(&alias.input),
            LogicalPlan::Projection(projection) => {
                let input = Parts::of(&projection.input)?;
                let columns = projection
                    .expr
                    .iter()
                    .map(|e| input.over_scan(&projection.input, e))
                    .collect::<Option<_>>()?;
                Some(Parts { columns, ..input })
            }
            LogicalPlan::Filter(filter) => {
                let mut input = Parts::of(&filter.input)?;
                let predicate = input.over_scan(&filter.input, &filter.predicate)?;
                input.filters.push(predicate);
                Some(input)
            }
            _ => None,
        }
    }

    /// `expr`, over the columns of `plan`, over the scan's columns; `None`
    /// if it reads more than its row.
    fn over_scan(&self, plan: &LogicalPlan, expr: &Expr) -> Option<Expr> {
        let mut own_row = !expr.is_volatile();
        let over = expr
            .clone()
            .transform_up(|e| {
                Ok(match &e {
                    Expr::Column(c) => match plan.schema().maybe_index_of_column(c) {
                        Some(i) => Transformed::yes(self.columns[i].clone().unalias_nested().data),
                        None => {
                            own_row = false;
                            Transformed::no(e)
                        }
                    },
                    Expr::Exists(_)
                    | Expr::InSubquery(_)
                    | Expr::ScalarSubquery(_)
                    | Expr::SetComparison(_)
                    | Expr::OuterReferenceColumn(..)
                    | Expr::Placeholder(_) => {
                        own_row = false;
                        Transformed::no(e)
                    }
                    _ => Transformed::no(e),
                })
            })
            .ok()?
            .data;
        own_row.then_some(over)
    }
}

fn columns(plan: &LogicalPlan) -> Vec<Expr> {
    plan.schema()
        .iter()
        .map(|(table, field)| Expr::Column(Column::new(table.cloned(), field.name())))
        .collect()
}

impl Subgraph {
    /// The subgraph the edge plan `input` (optimized, with the endpoints at
    /// `endpoints`) is of the plan without its filters; `None` if it has
    /// none, or is another shape of plan. Nothing is planned or read yet.
    pub(super) fn of(
        input: &LogicalPlan,
        endpoints: (usize, usize),
        state: &SessionState,
    ) -> Option<Subgraph> {
        let parts = Parts::of(input)?;
        // What the optimizer pushed into the scan stays in the plan too, if
        // the scan does not apply it whole: once each is enough.
        let mut filters: Vec<Expr> = Vec::new();
        for f in parts.filters {
            if !filters.contains(&f) {
                filters.push(f);
            }
        }
        let keep = conjunction(filters)?;
        let scan = LogicalPlan::TableScan(
            TableScanBuilder::new(
                parts.scan.table_name.clone(),
                Arc::clone(&parts.scan.source),
            )
            .build()
            .ok()?,
        );
        // The endpoints in their places in the plan, under their names.
        let schema = input.schema();
        let ends = [endpoints.0.min(endpoints.1), endpoints.0.max(endpoints.1)].map(|i| {
            let name = schema.field(i).name();
            match &parts.columns[i] {
                Expr::Column(c) if c.name == *name => parts.columns[i].clone(),
                e => e.clone().unalias().alias(name),
            }
        });
        let project = |exprs: Vec<Expr>| {
            LogicalPlanBuilder::from(scan.clone())
                .project(exprs)
                .and_then(LogicalPlanBuilder::build)
                .ok()
        };
        Some(Subgraph {
            base: project(ends.to_vec())?,
            keep: project(vec![keep.alias("keep")])?,
            state: Arc::new(state.clone()),
        })
    }

    /// The parent's edge plan's fingerprint ([`fingerprint`]), but for its
    /// aliases ([`bare`]).
    fn parent_fingerprint(&self) -> Option<String> {
        fingerprint(&self.state.optimize(&self.base).ok()?)
    }

    /// The plan of the filter over every row of the parent's scan, in the
    /// scan's order; `None` when its order is not the scan's.
    async fn rows(&self) -> Result<Option<Arc<dyn ExecutionPlan>>> {
        let plan = self.state.create_physical_plan(&self.keep).await?;
        let plan = without_round_robin(plan)?;
        Ok(preserves_order(&plan).then_some(plan))
    }
}

/// `fingerprint` (of a plan of one scan) without its `SubqueryAlias` lines,
/// the qualifiers those give the two endpoints, and the indentation: the same
/// for the same rows read through a table, a view of it, or a view of that.
/// The rows an index is built from do not depend on an alias. Endpoints that
/// are expressions keep their qualifiers, so there the parent is found only
/// under the same alias.
pub(super) fn bare(fingerprint: &str) -> String {
    let lines = || fingerprint.lines().map(str::trim_start);
    let aliases: Vec<&str> = lines()
        .filter_map(|l| l.strip_prefix(ALIAS))
        .map(|l| l.split(" [").next().unwrap_or(l))
        .chain([SCANNED])
        .collect();
    let lines: Vec<String> = lines()
        .filter(|l| !l.starts_with(ALIAS))
        .map(|l| unqualified(l, &aliases).unwrap_or_else(|| l.to_string()))
        .collect();
    lines.join("\n")
}

/// `line`, if it is a projection of two items, with each one's leading
/// qualifier, one of `aliases`, dropped.
fn unqualified(line: &str, aliases: &[&str]) -> Option<String> {
    let (items, schema) = line.strip_prefix(PROJECTION)?.split_once(" [")?;
    let (first, second) = items.split_once(", ")?;
    if second.contains(", ") {
        return None;
    }
    let bare = |item: &str| {
        aliases
            .iter()
            .find_map(|a| item.strip_prefix(a)?.strip_prefix('.'))
            .map(str::to_string)
    };
    let (first, second) = (bare(first)?, bare(second)?);
    Some(format!("{PROJECTION}{first}, {second} [{schema}"))
}

/// `ours` with the aliases and indentation of `theirs`, a fingerprint equal
/// to it but for those (and for how paths are written): the key their index
/// is cached under.
pub(super) fn with_aliases_of(theirs: &str, ours: &str) -> String {
    let mut ours = ours
        .lines()
        .map(str::trim_start)
        .filter(|l| !l.starts_with(ALIAS));
    let lines: Vec<String> = theirs
        .lines()
        .map(|line| {
            let bare = line.trim_start();
            if bare.starts_with(ALIAS) {
                return line.to_string();
            }
            let same = ours.next().unwrap_or(bare);
            // Theirs names its aliases; no path is in it.
            if bare.starts_with(PROJECTION) {
                return line.to_string();
            }
            format!("{}{same}", &line[..line.len() - bare.len()])
        })
        .collect();
    lines.join("\n")
}

const ALIAS: &str = "SubqueryAlias: ";
const PROJECTION: &str = "Projection: ";
/// The name a fingerprint gives the first file scan.
const SCANNED: &str = "\u{0}file 0\u{0}";

/// A subgraph of a held index: which of its edges are kept, and the nodes
/// they join.
#[derive(Debug)]
pub(crate) struct View {
    /// The edges kept, by the parent's edge ids.
    pub mask: EdgeMask,
    /// The parent's node behind each node of the subgraph, in the
    /// subgraph's order; `None` when a vertex table gives both the same.
    pub nodes: Option<Vec<u32>>,
    /// Which rows of the parent's edge plan pass the filter, when the parent
    /// dropped some of its rows (a NULL end, or one that is not a key):
    /// otherwise its edges are its rows, and the mask says.
    passed: Option<BooleanBuffer>,
    /// The rows that pass the filter and are no edge.
    pub n_dropped: u64,
    one_way: OnceLock<bool>,
}

impl View {
    /// The subgraph of `index` whose rows `passed` marks, one bit per row
    /// of the parent's edge plan; `None` when they are not its rows. With a
    /// vertex table (`keyed`), its nodes are the parent's.
    fn new(index: &GraphIndex, passed: BooleanBuffer, keyed: bool) -> Result<Option<View>> {
        let n_edges = index.topology.n_edges();
        let kept = index.kept_rows();
        if passed.len() != kept.map_or(n_edges, BooleanBuffer::len) {
            return Ok(None);
        }
        let n_passed = passed.count_set_bits();
        let rows = BooleanArray::new(passed.clone(), None);
        let mask = match kept {
            None => EdgeMask::from_boolean_array(&rows),
            Some(kept) => {
                let edges = filter(&rows, &BooleanArray::new(kept.clone(), None))?;
                EdgeMask::from_boolean_array(edges.as_boolean())
            }
        };
        if mask.n_edges() != n_edges {
            return Ok(None);
        }
        Ok(Some(View {
            nodes: (!keyed).then(|| nodes_by_first_edge(&index.topology, &mask)),
            passed: kept.map(|_| passed),
            n_dropped: (n_passed - mask.n_kept()) as u64,
            one_way: OnceLock::new(),
            mask,
        }))
    }

    /// The bytes the view holds.
    pub(super) fn heap_bytes(&self) -> usize {
        self.mask.words().len() * 8
            + self.nodes.as_ref().map_or(0, |n| n.len() * 4)
            + self.passed.as_ref().map_or(0, |p| p.len().div_ceil(8))
    }

    /// The subgraph's node count, over the parent `index`.
    pub(super) fn n_nodes(&self, index: &GraphIndex) -> usize {
        match &self.nodes {
            Some(nodes) => nodes.len(),
            None => index.topology.n_nodes(),
        }
    }

    /// `call` as it is run under the mask: a statistic over the nodes on a
    /// kept edge counts those alone. `describe` and `density` read the node
    /// count; `density` is a column of `describe`.
    pub(super) fn call(&self, call: &Call, field: usize) -> (Call, usize) {
        match *call {
            _ if self.nodes.is_none() => (*call, field),
            Call::Density { direction } => (
                Call::Describe {
                    full: false,
                    direction,
                    touched: true,
                },
                2,
            ),
            Call::Describe {
                full, direction, ..
            } => (
                Call::Describe {
                    full,
                    direction,
                    touched: true,
                },
                field,
            ),
            _ => (*call, field),
        }
    }

    /// A per-node column over the parent's nodes as the subgraph's: its
    /// nodes' rows, in its order. A component's label, the parent's number
    /// of its first node, becomes the subgraph's.
    pub(super) fn per_node(
        &self,
        index: &GraphIndex,
        call: &Call,
        column: ArrayRef,
    ) -> Result<ArrayRef> {
        let Some(nodes) = &self.nodes else {
            return Ok(column);
        };
        let column = take(column.as_ref(), &UInt32Array::from(nodes.clone()), None)?;
        Ok(match call {
            Call::ConnectedComponents { .. } => self.relabel(index, &column),
            _ => column,
        })
    }

    /// Component labels, each the number of its component's first node in the
    /// parent, as the number of its first node here.
    fn relabel(&self, index: &GraphIndex, labels: &ArrayRef) -> ArrayRef {
        let mut first = vec![u32::MAX; index.topology.n_nodes()];
        let labels = labels.as_primitive::<UInt32Type>().values();
        Arc::new(UInt32Array::from_iter_values(
            labels.iter().enumerate().map(|(i, &label)| {
                let slot = &mut first[label as usize];
                if *slot == u32::MAX {
                    *slot = i as u32;
                }
                *slot
            }),
        ))
    }

    /// The rows of the subgraph's edge plan behind the parent's edges
    /// `edges`: how many rows that pass the filter come before each.
    pub(super) fn edge_rows(&self, index: &GraphIndex, edges: &[u32]) -> Vec<i64> {
        let (words, row): (Vec<u64>, Box<dyn Fn(u32) -> u64>) = match &self.passed {
            None => (self.mask.words().to_vec(), Box::new(u64::from)),
            Some(passed) => (
                passed.bit_chunks().iter_padded().collect(),
                Box::new(|e| index.edge_row(e)),
            ),
        };
        let mut before = Vec::with_capacity(words.len());
        let mut total = 0i64;
        for w in &words {
            before.push(total);
            total += i64::from(w.count_ones());
        }
        edges
            .iter()
            .map(|&e| {
                let r = row(e);
                let (word, bit) = ((r / 64) as usize, r % 64);
                before[word] + i64::from((words[word] & ((1u64 << bit) - 1)).count_ones())
            })
            .collect()
    }

    /// [`GraphIndex::looks_one_way`] over the kept edges. On a subgraph of
    /// more than [`ONE_WAY_SAMPLE`] edges the ones looked at are the first
    /// in the parent's node order.
    pub(super) fn looks_one_way(&self, index: &GraphIndex) -> bool {
        *self.one_way.get_or_init(|| {
            let out = index.topology.out();
            let mut seen: HashSet<(u32, u32)> = HashSet::new();
            for u in 0..index.topology.n_nodes() as u32 {
                let mut full = false;
                out.for_each_neighbor_row(u, |v, e| {
                    if self.mask.keep(e) {
                        match seen.len() < ONE_WAY_SAMPLE {
                            true => {
                                seen.insert((u, v));
                            }
                            false => full = true,
                        }
                    }
                });
                if full {
                    break;
                }
            }
            seen.iter().any(|&(u, v)| u != v)
                && !seen.iter().any(|&(u, v)| u != v && seen.contains(&(v, u)))
        })
    }

    /// `column`, one value per row of the subgraph's edge plan, by the
    /// parent's edges: 0 for an edge not kept, which no kernel reads. `None`
    /// when they are not the subgraph's rows.
    pub(super) fn by_edge(&self, index: &GraphIndex, column: &[f64]) -> Option<Vec<f64>> {
        let mut out = vec![0.0f64; self.mask.n_edges()];
        match (&self.passed, index.kept_rows()) {
            (Some(passed), Some(kept)) => {
                if passed.count_set_bits() != column.len() {
                    return None;
                }
                // Both ascend by row: the row's value, and its edge.
                let mut values = column.iter();
                let mut edge = 0usize;
                for (pass, keep) in passed.iter().zip(kept.iter()) {
                    let value = if pass { values.next() } else { None };
                    if keep {
                        if let Some(&x) = value {
                            out[edge] = x;
                        }
                        edge += 1;
                    }
                }
            }
            _ => {
                if self.mask.n_kept() != column.len() {
                    return None;
                }
                let mut values = column.iter();
                for (word, slots) in self.mask.words().iter().zip(out.chunks_mut(64)) {
                    let mut bits = *word;
                    while bits != 0 {
                        slots[bits.trailing_zeros() as usize] = *values.next()?;
                        bits &= bits - 1;
                    }
                }
            }
        }
        Some(out)
    }
}

/// The filter's value for every row `plan` gives, NULL as not kept.
async fn passed(
    plan: &Arc<dyn ExecutionPlan>,
    rows: usize,
    context: &Arc<TaskContext>,
) -> Result<BooleanBuffer> {
    let plan = match cfg!(target_arch = "wasm32") {
        true => Arc::clone(plan),
        false => in_units(plan, context.session_config().options(), UNIT_BYTES),
    };
    let mut bits = datafusion::arrow::array::BooleanBufferBuilder::new(rows);
    let mut batches = InOrder::new(&plan, context);
    while let Some(batch) = batches.next().await {
        let batch = batch?;
        let keep = batch
            .column(0)
            .as_boolean_opt()
            .ok_or_else(|| DataFusionError::Internal("a filter that is not a boolean".into()))?;
        match keep.nulls() {
            None => bits.append_buffer(keep.values()),
            Some(nulls) => bits.append_buffer(&(keep.values() & nulls.inner())),
        }
    }
    Ok(bits.finish())
}

/// How many views an index keeps, most recently used last: each is one bit an
/// edge of the parent (12.5 MB for 100M edges) and four bytes a node of its
/// own.
const VIEWS: usize = 8;

type Cell = Arc<tokio::sync::OnceCell<Option<Arc<View>>>>;

/// The views of one index, by the subgraph's index key, and the weights read
/// for them. A weight column is eight bytes an edge of the parent whatever the
/// filter keeps, 64 times the mask, so the views share one cache of them, as
/// large as the index's own.
#[derive(Default)]
pub(super) struct Views {
    cells: Mutex<Vec<(String, Cell)>>,
    /// Keyed by the weighted edge plan, which has the view's filter in it.
    weights: WeightCache,
}

impl fmt::Debug for Views {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let views = self.cells.lock().unwrap_or_else(|e| e.into_inner());
        write!(f, "Views({})", views.len())
    }
}

impl Views {
    /// Whether `weights` is a column held for one of the views.
    pub(super) fn holds_weights(&self, weights: &Arc<Vec<f64>>) -> bool {
        self.weights.holds(weights)
    }

    fn cell(&self, key: &str) -> Cell {
        let mut views = self.cells.lock().unwrap_or_else(|e| e.into_inner());
        let found = views.iter().position(|(k, _)| k == key);
        let entry = match found {
            Some(i) => views.remove(i),
            None => {
                if views.len() >= VIEWS {
                    views.remove(0);
                }
                (key.to_string(), Cell::default())
            }
        };
        let cell = Arc::clone(&entry.1);
        views.push(entry);
        cell
    }
}

/// The view of `index` under `key`, evaluating `plan`, the filter over its
/// rows, if it is neither cached nor `read` already. `None` when it is not a view of `index`; that is
/// remembered too. Concurrent calls for one key wait on one evaluation.
#[allow(clippy::too_many_arguments)]
async fn view(
    index: &Arc<GraphIndex>,
    key: &str,
    graph: &str,
    plan: &Arc<dyn ExecutionPlan>,
    read: Option<BooleanBuffer>,
    keyed: bool,
    needs: Needs,
    context: &Arc<TaskContext>,
) -> Result<Option<Arc<View>>> {
    let notifier = Notifier::of(context.session_config());
    let cell = index.views.cell(key);
    cell.get_or_try_init(|| async {
        let started = (notifier.level() >= NoticeLevel::All).then(Instant::now);
        let rows = index
            .kept_rows()
            .map_or(index.topology.n_edges(), BooleanBuffer::len);
        let passed = match read {
            Some(read) => read,
            None => passed(plan, rows, context).await?,
        };
        let parent = Arc::clone(index);
        let view = crate::run_blocking(move || View::new(&parent, passed, keyed))
            .await
            .map_err(|e| DataFusionError::Execution(format!("masking an index failed: {e}")))??;
        // Not said of a view the call then does not use ([`masked`]).
        let used = view.as_ref().filter(|v| needs.worth_it(v, index));
        if let (Some(view), Some(started)) = (used, started) {
            notifier.say(NoticeLevel::All, || {
                format!(
                    "masked the index of the edges {graph} filters: {} of {} edges kept, in {} \
                     ({}); no index built",
                    notices::count(view.mask.n_kept() as u64),
                    notices::count(view.mask.n_edges() as u64),
                    notices::duration(started.elapsed()),
                    notices::size(view.heap_bytes() as u64)
                )
            });
        }
        Ok(view.map(Arc::new))
    })
    .await
    .cloned()
}

/// The share of the parent's edges, in percent, under which a call that makes
/// something as large as the parent ([`Needs`]) is better off with an index of
/// the kept edges alone.
///
/// Measured on 20M edges against a build of the subgraph's own index: with 50%
/// kept every covered call is faster through the mask, with 30% these are even,
/// and below 20% they are slower, up to 1.7 times. The others are about even or
/// faster down to 0.1%, so they have no threshold; strong components are up to a
/// third slower at 5%, which is what evaluating the filter only to give up on
/// the mask would cost too.
const FEW_KEPT: usize = 20;

fn few(kept: usize, all: usize) -> bool {
    kept * 100 < all * FEW_KEPT
}

/// What the outputs of a node read that is made for every edge of the parent,
/// kept or not: over few kept edges it costs more than their own index does.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Needs {
    /// A weight column, one value per edge of the parent.
    weights: bool,
    /// The parent's reverse adjacency, built if it is not there yet.
    incoming: bool,
}

impl Needs {
    pub(super) fn of(outputs: &[Output]) -> Needs {
        Needs {
            weights: outputs.iter().any(|o| o.weight.is_some()),
            incoming: outputs.iter().any(|o| match o.call {
                Call::Degree { direction, .. }
                | Call::Strength { direction }
                | Call::AvgNeighborDegree { direction } => direction != Direction::Out,
                _ => false,
            }),
        }
    }

    /// Whether `view` of `index` is worth its cost.
    fn worth_it(self, view: &View, index: &GraphIndex) -> bool {
        let more = self.weights || (self.incoming && !index.topology.incoming_is_cheap());
        !more || !few(view.mask.n_kept(), view.mask.n_edges())
    }
}

/// A subgraph answered from its parent's index: the index, the view of it,
/// and the weights, one per edge of the index, if the call reads any.
pub(super) struct Masked {
    pub index: Arc<GraphIndex>,
    pub view: Arc<View>,
    pub weights: Option<Weights>,
}

/// The parent's index and the view of it that `subgraph`, the graph of
/// `edges`, is; `None` when it is answered from an index of its own instead:
/// that index is held already, or the parent's is not, or the filter cannot be
/// evaluated over the parent's rows (an error of the filter's on a row the
/// scan would have skipped, say), or keeps too few of them for what the call
/// `needs`, or `ursa.subgraph_mask` is off.
pub(super) async fn masked(
    subgraph: &Subgraph,
    edges: &Edges,
    input: &Arc<dyn ExecutionPlan>,
    weighted: Option<&WeightedInput>,
    needs: Needs,
    context: &Arc<TaskContext>,
) -> Result<Option<Masked>> {
    let config = context.session_config();
    if !crate::options::subgraph_mask(config) {
        return Ok(None);
    }
    let Some(cache) = config.get_extension::<IndexCache>() else {
        return Ok(None);
    };
    // Not an error of the query's: its own build says what is wrong, if
    // anything is.
    let Some((index, view)) = held_view(subgraph, edges, input, &cache, needs, context)
        .await
        .unwrap_or(None)
    else {
        return Ok(None);
    };
    if !needs.worth_it(&view, &index) {
        return Ok(None);
    }
    let weights = match weighted {
        None => None,
        Some(weighted) => match view_weights(&index, &view, weighted, context).await? {
            Some(weights) => Some(weights),
            None => return Ok(None),
        },
    };
    Ok(Some(Masked {
        index,
        view,
        weights,
    }))
}

async fn held_view(
    subgraph: &Subgraph,
    edges: &Edges,
    input: &Arc<dyn ExecutionPlan>,
    cache: &IndexCache,
    needs: Needs,
    context: &Arc<TaskContext>,
) -> Result<Option<(Arc<GraphIndex>, Arc<View>)>> {
    let config = context.session_config();
    let Some(own) = index_key(edges, input, context).await? else {
        return Ok(None);
    };
    if cache.holds(config, &own).is_some() {
        return Ok(None);
    }
    let Some(parent) = subgraph.parent_fingerprint() else {
        return Ok(None);
    };
    // Before anything is planned: is there an index of these edges at all?
    if !cache.holds_like(config, &parent) {
        return Ok(None);
    }
    let Some(rows) = subgraph.rows().await? else {
        return Ok(None);
    };
    let mut of_parent = edges.clone();
    of_parent.fingerprint = Some(parent);
    // The files of the scan without the filter, which may have pruned some.
    let Some(key) = index_key(&of_parent, &rows, context).await? else {
        return Ok(None);
    };
    let info = BuildInfo {
        graph: Some(format!("the edges {} filters", edges.graph)),
        size: None,
    };
    // Loading a stored index and checking it is most of what the mask costs:
    // when few kept edges would rule the mask out, count them first.
    let mut read = None;
    if (needs.weights || needs.incoming) && cache.held_here(&key).is_none() {
        let passed = passed(&rows, 0, context).await?;
        if few(passed.count_set_bits(), passed.len()) {
            return Ok(None);
        }
        read = Some(passed);
    }
    let Some(index) = cache.held(config, &key, &info).await else {
        return Ok(None);
    };
    let checked = Arc::clone(&index);
    let whole = crate::run_blocking(move || checked.verify_stored())
        .await
        .map_err(|e| DataFusionError::Execution(format!("checking an index failed: {e}")))?;
    if whole.is_err() {
        cache.record_damaged_load();
        return Ok(None);
    }
    let key = format!("{}\n{:?}", own.0, own.1);
    let keyed = edges.vertices.is_some();
    let view = view(
        &index,
        &key,
        &edges.graph,
        &rows,
        read,
        keyed,
        needs,
        context,
    )
    .await?;
    Ok(view.map(|view| (index, view)))
}

/// The weight columns of `weighted`, the subgraph's own rows, by the edges of
/// `index`: read once, then kept beside the views. `None` when the rows read are
/// not the view's.
async fn view_weights(
    index: &Arc<GraphIndex>,
    view: &Arc<View>,
    weighted: &WeightedInput,
    context: &Arc<TaskContext>,
) -> Result<Option<Weights>> {
    let config = context.session_config();
    let key = match &weighted.fingerprint {
        Some(f) => Some(format!(
            "{}\n{:?}",
            portable_in(f, config),
            file_identities(&weighted.plan, context).await?
        )),
        None => None,
    };
    if let Some(weights) = key.as_ref().and_then(|k| index.views.weights.get(k)) {
        return Ok(Some(weights));
    }
    let plan = match cfg!(target_arch = "wasm32") {
        true => Arc::clone(&weighted.plan),
        false => in_units(&weighted.plan, config.options(), UNIT_BYTES),
    };
    let mut read = WeightReader::new(&weighted.weights, view.mask.n_kept());
    let mut batches = InOrder::new(&plan, context);
    while let Some(batch) = batches.next().await {
        read.push(&batch?);
    }
    let mut columns = Vec::with_capacity(weighted.weights.len());
    for column in read.finish()? {
        match view.by_edge(index, &column) {
            Some(column) => columns.push(Arc::new(column)),
            None => return Ok(None),
        }
    }
    let weights: Weights = Arc::new(columns);
    if let Some(key) = key {
        index.views.weights.put(key, Arc::clone(&weights));
    }
    Ok(Some(weights))
}

#[cfg(test)]
mod tests {
    use super::*;

    const THEIRS: &str = "Projection: e.dst, e.src AS s [dst:Int64;N, s:Int64;N]
  SubqueryAlias: e [src:Int64;N, dst:Int64;N]
    TableScan: \u{0}file 0\u{0} projection=[src, dst] [src:Int64;N, dst:Int64;N]
\u{0}file 0\u{0}: paths [\"db/e.parquet\"]";
    const OURS: &str =
        "Projection: \u{0}file 0\u{0}.dst, \u{0}file 0\u{0}.src AS s [dst:Int64;N, s:Int64;N]
  TableScan: \u{0}file 0\u{0} projection=[src, dst] [src:Int64;N, dst:Int64;N]
\u{0}file 0\u{0}: paths [\"file:///x/e.parquet\"]";

    #[test]
    fn a_fingerprint_is_the_same_under_any_alias() {
        assert_eq!(
            bare(&THEIRS.replace("db/", "file:///x/")),
            bare(OURS),
            "an alias over the scan"
        );
        assert_ne!(
            bare(OURS),
            bare(&OURS.replace(
                ".dst, \u{0}file 0\u{0}.src AS s",
                ".src, \u{0}file 0\u{0}.dst AS s"
            ))
        );
        // Only a leading qualifier goes, and only an alias of the plan's.
        let kept = "Projection: f.dst, f.src [dst:Int64;N, src:Int64;N]";
        assert_eq!(bare(kept), kept);
    }

    #[test]
    fn a_stored_key_gets_this_sessions_paths() {
        assert_eq!(
            with_aliases_of(THEIRS, OURS),
            THEIRS.replace("db/", "file:///x/")
        );
    }
}
