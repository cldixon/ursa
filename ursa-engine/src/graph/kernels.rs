//! Running a graph node's calls on a graph index, through
//! `ursa_core::catalog`'s dispatch (`tests/parity.rs` holds the results to
//! a recorded reference).
//!
//! Every output of one node goes through one [`Evaluator`], so work shared
//! between its calls is done once: the triangle pass behind `triangle_count`
//! and `clustering_coefficient`, the symmetric views behind the
//! `direction => 'both'` forms, a layout's `x` and `y`, and a call repeated
//! under two names.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::sync::Arc;

use datafusion::arrow::array::{
    make_comparator, new_null_array, Array, ArrayRef, AsArray, Int64Array, UInt32Array,
};
use datafusion::arrow::compute::{
    cast, cast_with_options, sort_to_indices, take, CastOptions, SortOptions,
};
use datafusion::arrow::datatypes::{DataType, Float64Type, UInt32Type};
use datafusion::common::ScalarValue;
use datafusion::error::{DataFusionError, Result};
use ursa_core::algo::{
    connected_components_weak_without, kept_nodes, without_nodes, AggKind, Subgraph,
};
use ursa_core::catalog::{Call, ColumnType, DispatchError, Evaluator, Inputs, OutputDtype};
use ursa_core::topology::EdgeMask;

use super::gather;
use super::id_batches::{concat_wide, Column, GraphRows};
use super::index::GraphIndex;
use super::node::Output;
use super::projection::Columns;
use super::result_cache::{self, Computed, Reads};
use super::traversal;
use crate::notices::{NoticeLevel, Notifier};

/// The rows of `outputs` over `index`: `id` first when `per_node`, then one
/// column per output; of these, the columns `columns` gives. A per-edge
/// function's keys come back as the graph's: its node numbers as node ids,
/// its edge ids as rows of the edge table ([`GraphIndex::edge_row`]). `weights` holds
/// one column per weight expression, one `f64` per edge row in the order the
/// index was built from; `values` one value per node, in dense order, for a
/// neighbour aggregation. A column whose type in the schema is not the
/// kernel's `Float64` is converted to it: a count to an integer, the `min` or
/// `max` of values read by order back to a value (see
/// [`neighbors_agg_type`]).
///
/// What a call has to say about its result beside it (a PageRank that did
/// not converge, a diameter that is a lower bound: the catalog's
/// [`Caveat`](ursa_core::catalog::Caveat)s, URSA-132) is said to `notifier`, at `ursa.notices = 'on'`.
///
/// Every output is computed, whether its column is given or not (an error
/// or a notice of a kernel's does not depend on what the query reads); a
/// column not given is not converted or put in order, and the `id` column
/// not given is not read (URSA-76). An `id` column given as node numbers
/// ([`Columns::with_node_numbers`]) is the row numbers, its ids read for the
/// rows a limit keeps (URSA-98).
///
/// With a `result_limit`, a call whose result the session keeps for this
/// index is answered from it, and one computed is kept, within that many
/// bytes ([`super::result_cache`]).
#[allow(clippy::too_many_arguments)]
pub fn batch(
    index: &GraphIndex,
    outputs: &[Output],
    weights: &[std::sync::Arc<Vec<f64>>],
    values: Option<&NodeValues>,
    per_node: bool,
    columns: &Columns,
    notifier: &Notifier,
    exclusion: Option<&Exclusion>,
    result_limit: Option<u64>,
) -> Result<GraphRows> {
    let first = usize::from(per_node);
    // Excluded edges are masked out of the index; excluded nodes leave it,
    // so the calls run over the compacted graph, its weights and values
    // gathered to its edges and nodes (URSA-131), unless every one of them
    // passes over the nodes itself (URSA-249).
    // A filtered subgraph's edges are masked out too, and its results then
    // given as its own index would give them (URSA-46, `super::subgraph`).
    let without = match exclusion {
        Some(Exclusion::Nodes(without)) => Some(without),
        _ => None,
    };
    let passed_over = without.filter(|_| outputs.iter().all(Without::passes_over));
    let compacted = match passed_over {
        Some(_) => None,
        None => without.map(|w| without_nodes(&index.topology, &w.keep, w.edges.as_ref())),
    };
    let kept = passed_over.map(|w| kept_nodes(&index.topology, &w.keep));
    // Every output is then the same column.
    let components = passed_over
        .zip(kept.as_ref())
        .map(|(without, kept)| without.components(index, kept));
    let (topology, mask, sub, view) = match exclusion {
        None => (&*index.topology, None, None, None),
        Some(Exclusion::Edges(mask)) => (&*index.topology, Some(mask), None, None),
        Some(Exclusion::Nodes(_)) => match &compacted {
            Some(sub) => (&sub.topology, None, Some(sub), None),
            None => (&*index.topology, None, None, None),
        },
        Some(Exclusion::Filtered(view)) => (&*index.topology, Some(&view.mask), None, Some(view)),
    };
    let sub_weights: Vec<Vec<f64>> = match sub {
        Some(sub) => weights.iter().map(|w| sub.gather(w)).collect(),
        None => Vec::new(),
    };
    let sub_values: Option<Vec<Option<f64>>> = sub
        .zip(values)
        .map(|(sub, v)| sub.nodes.iter().map(|&n| v.values[n as usize]).collect());
    // A correlation of values that are not finite numbers is none.
    let correlated = outputs.iter().any(|o| {
        matches!(o.call, Call::Assortativity { .. })
            && values.is_some_and(|v| v.values.iter().flatten().any(|x| !x.is_finite()))
    });
    if correlated {
        return Err(DataFusionError::Execution(
            "assortativity(): a node's value is NaN or an infinity; the values must be finite \
             numbers, or NULL for a node without one"
                .into(),
        ));
    }
    // The evaluator memoizes by weight address: the columns outlive it.
    let by_id = outputs.iter().any(|o| {
        matches!(
            o.call,
            Call::LabelPropagation {
                synchronous: true,
                ..
            }
        )
    });
    let id_order = match by_id {
        true => Some(nodes_by_id(index, sub)?),
        false => None,
    };
    let mut eval = Evaluator::new(topology, mask).with_id_order(id_order.as_deref());
    let mut rows = per_node.then(|| match (&kept, view) {
        (Some(kept), _) => kept.len(),
        (None, Some(view)) => view.n_nodes(index),
        (None, None) => topology.n_nodes(),
    });
    let mut computed = Vec::with_capacity(outputs.len());
    // The rows of an `exclude` query have no identity to keep a result under.
    let results = match exclusion {
        None | Some(Exclusion::Filtered(_)) => index.results().zip(result_limit),
        Some(Exclusion::Edges(_) | Exclusion::Nodes(_)) => None,
    };
    // The calls asked of the results kept so far: each once, for all its
    // columns, so what it has to say is said once.
    let mut asked: Vec<(Call, Option<usize>, Arc<Computed>)> = Vec::new();
    let mut caveats = Vec::new();
    for (i, o) in outputs.iter().enumerate() {
        // An output of the SQL engine's own (`functions::outputs`).
        let column = if let Some(components) = &components {
            Arc::clone(components)
        } else if o.field >= o.call.spec().outputs.len() {
            match super::functions::outputs(o.call.spec()).get(o.field) {
                // The weight each node strands (URSA-163), over the graph
                // the call runs on; a node with no value weighs nothing.
                Some(out) if super::functions::needs_node_weights(out) => {
                    let values: Vec<f64> = match (&sub_values, values) {
                        (Some(v), _) => v.iter().map(|x| x.unwrap_or(0.0)).collect(),
                        (None, Some(v)) => v.values.iter().map(|x| x.unwrap_or(0.0)).collect(),
                        (None, None) => vec![0.0; topology.n_nodes()],
                    };
                    let stranded = ursa_core::algo::stranded_weight(topology, mask, &values);
                    Arc::new(datafusion::arrow::array::Float64Array::from(stranded)) as ArrayRef
                }
                _ => engine_output(index, view, o)?,
            }
        } else {
            let column_weights = o.weight.map(|i| match sub {
                Some(_) => sub_weights[i].as_slice(),
                None => weights[i].as_slice(),
            });
            let node_values = match &sub_values {
                Some(v) => Some(v.as_slice()),
                None => values.map(|v| v.values.as_slice()),
            };
            let inputs = Inputs {
                weights: column_weights,
                attribute: (o.call.spec().reads_attribute()
                    || super::functions::kernel_takes_node_values(o.call.spec())
                    || super::functions::node_labels(o.call.spec()).is_some())
                .then_some(node_values)
                .flatten(),
            };
            let (call, field) = match view {
                Some(view) => view.call(&o.call, o.field),
                None => (o.call, o.field),
            };
            let failed =
                |e: DispatchError| DataFusionError::Internal(format!("{}: {e}", o.call.name()));
            let read = o.weight.map(|i| &weights[i]);
            let results = results.filter(|_| {
                result_cache::keeps(&call)
                    && inputs.attribute.is_none()
                    && read.is_none_or(|w| index.holds_weights(w))
            });
            let column = match results {
                None => eval
                    .column(&call, inputs, field, OutputDtype::F64)
                    .map_err(failed)?,
                Some((results, limit)) => {
                    let before = asked
                        .iter()
                        .find(|(c, w, _)| *c == call && *w == o.weight)
                        .map(|(_, _, found)| Arc::clone(found));
                    let found = match before {
                        Some(found) => found,
                        None => {
                            // Said by the calls before this one.
                            caveats.extend(eval.take_caveats());
                            let reads = Reads {
                                weights: read,
                                view,
                            };
                            let (found, held) = results
                                .get_or_compute(&call, reads, limit, || {
                                    let columns = eval.evaluate(&call, inputs)?;
                                    Ok(Computed {
                                        columns,
                                        caveats: eval.take_caveats(),
                                    })
                                })
                                .map_err(failed)?;
                            if held {
                                notifier.say(NoticeLevel::All, || {
                                    format!(
                                        "{}() was not computed again: its result is kept \
                                         (ursa.result_cache)",
                                        o.call.name()
                                    )
                                });
                            }
                            caveats.extend(found.caveats.iter().cloned());
                            asked.push((call, o.weight, Arc::clone(&found)));
                            found
                        }
                    };
                    let column = found.columns.get(field).cloned();
                    column.ok_or_else(|| {
                        failed(DispatchError::NoSuchOutput {
                            function: call.name(),
                            output: field,
                        })
                    })?
                }
            };
            match (sub, view) {
                (Some(sub), _) => in_parent(index, sub, o, column, values.is_some()),
                (None, Some(view)) if per_node => view.per_node(index, &call, column)?,
                _ => column,
            }
        };
        rows.get_or_insert(column.len());
        computed.push(columns.has(first + i).then_some(column));
    }
    caveats.extend(eval.take_caveats());
    for caveat in caveats {
        notifier.say(NoticeLevel::On, || caveat.to_string());
    }
    // A relabelled index (#172) gives its nodes' rows in original (first-seen)
    // order, as an index that was not relabelled gives them: its id column
    // and each kernel's column are gathered into that order.
    // The compacted graph's nodes, and a filtered subgraph's, are in original
    // order already: `nodes`, by the index's numbers.
    let nodes = match (sub, view) {
        (Some(sub), _) => Some(&sub.nodes),
        (None, Some(view)) => view.nodes.as_ref(),
        (None, None) => kept.as_ref(),
    };
    let order = index
        .topology
        .nodes_in_original_order()
        .filter(|_| per_node && nodes.is_none());
    let ordered = values.and_then(|v| v.ordered.as_ref());
    columns.rows(rows.unwrap_or(0), |i| {
        if i < first {
            // Each row's node number in place of its id, to be read back
            // after a limit (`super::late_ids`): row `r` is the node whose
            // original (first-seen) number is `r`.
            if let Some(nodes) = nodes {
                // The kept nodes: their original numbers, or their ids.
                if columns.node_numbers() {
                    let numbers = nodes.iter().map(|&v| index.topology.original_id(v));
                    let numbers = UInt32Array::from_iter_values(numbers);
                    return Ok(Column::Array(Arc::new(numbers)));
                }
                return Ok(Column::nodes(nodes.clone()));
            }
            if columns.node_numbers() {
                let n = u32::try_from(index.topology.n_nodes())
                    .map_err(|_| DataFusionError::Internal("more nodes than u32 numbers".into()))?;
                let numbers = UInt32Array::from_iter_values(0..n);
                return Ok(Column::Array(Arc::new(numbers)));
            }
            return Ok(Column::EveryNode);
        }
        let column = computed[i - first].take().ok_or_else(|| {
            DataFusionError::Internal(format!("column {i} of a graph function is given twice"))
        })?;
        let o = &outputs[i - first];
        let column = match o.call.output_type(o.field) {
            None => Column::Array(column),
            // A per-edge function's keys, or labels that are nodes: node
            // numbers to ids, edge ids to rows of the edge table.
            Some(ColumnType::Node) => Column::Nodes(column.as_primitive().clone()),
            Some(ColumnType::Edge) => {
                let edges = column.as_primitive::<UInt32Type>();
                if let Some(view) = view {
                    let rows = view.edge_rows(index, edges.values());
                    return Ok(Column::Array(Arc::new(Int64Array::from(rows))));
                }
                let rows = edges.values().iter().map(|&e| index.edge_row(e) as i64);
                Column::Array(Arc::new(Int64Array::from_iter_values(rows)))
            }
            Some(_) => {
                let to = columns.full().field(i).data_type();
                match (o.call, values) {
                    (Call::LabelPropagation { .. }, Some(v)) => labels_of(&column, to, v),
                    _ => retype(column, to, ordered)?,
                }
            }
        };
        let Some(order) = order else {
            return Ok(column);
        };
        Ok(match column {
            Column::Array(column) => Column::Array(gather::column(&column, order)?),
            Column::Nodes(nodes) => Column::Nodes(numbers(gather::column(&array(nodes), order)?)),
            Column::Taken { values, at } => Column::Taken {
                values,
                at: numbers(gather::column(&array(at), order)?),
            },
            Column::EveryNode => Column::EveryNode,
        })
    })
}

/// The nodes of `index`, or of the part `sub` of it by its own numbers, in
/// the order of their ids: integers by value, strings by their bytes, as `ORDER BY id` gives them.
fn nodes_by_id(index: &GraphIndex, sub: Option<&Subgraph>) -> Result<Vec<u32>> {
    let sorted = sort_to_indices(&index.ids.user_id_array(), None, None)?;
    let Some(sub) = sub else {
        return Ok(sorted.values().to_vec());
    };
    let mut number = vec![None; index.ids.len()];
    for (new, &old) in (0u32..).zip(&sub.nodes) {
        number[old as usize] = Some(new);
    }
    let kept = sorted.values().iter().filter_map(|&v| number[v as usize]);
    Ok(kept.collect())
}

fn array(numbers: UInt32Array) -> ArrayRef {
    Arc::new(numbers)
}

fn numbers(column: ArrayRef) -> UInt32Array {
    column.as_primitive::<UInt32Type>().clone()
}

/// The nodes a call keeps when it leaves some out, and the edges.
///
/// How the call runs without them is up to [`batch`] (URSA-249): the weak
/// components pass over them in the kernel, at the cost of the plain call;
/// for everything else they leave a copy of the index
/// ([`without_nodes`]), 4 bytes per kept edge for the call, because what a
/// removed node changes is more than its edges (the node count in PageRank's
/// teleport, a sample's draw, a statistic's denominator).
#[derive(Debug)]
pub struct Without {
    /// Whether each node of the index is kept.
    pub keep: Vec<bool>,
    /// The edges kept, when edges are left out too.
    pub edges: Option<EdgeMask>,
}

impl Without {
    /// Whether `o`'s kernel can pass over the nodes left out.
    fn passes_over(o: &Output) -> bool {
        matches!(o.call, Call::ConnectedComponents { strong: false })
            && o.field < o.call.spec().outputs.len()
    }

    /// The component of each of `nodes`, the kept ones: the original number of
    /// its first node, as [`in_parent`] names it.
    fn components(&self, index: &GraphIndex, nodes: &[u32]) -> ArrayRef {
        let labels =
            connected_components_weak_without(&index.topology, &self.keep, self.edges.as_ref());
        let labels = nodes.iter().map(|&v| labels[v as usize]);
        Arc::new(UInt32Array::from_iter_values(labels))
    }
}

/// What a call leaves out of the graph (URSA-131): edges, masked out of the
/// index, or nodes (with any edges), which leave it.
#[derive(Debug)]
pub enum Exclusion {
    /// Only edges: the graph keeps every node.
    Edges(EdgeMask),
    /// Nodes, and with them every edge at one of them, and any edges
    /// excluded too.
    Nodes(Without),
    /// The edges a filtered subgraph drops, over the index of the graph it
    /// filters: the calls run through the view's mask, and give the rows of
    /// the subgraph's own nodes.
    Filtered(Arc<super::subgraph::View>),
}

/// A column of output `o` computed over `sub` in its parent's terms: a
/// per-edge function's nodes and edges as the parent's, and the labels of
/// `connected_components` and `label_propagation`, which name a node, as
/// the parent's original numbers, so a component is named as it is in a run
/// without the exclusion when its smallest node is kept. Labels the call was
/// given (`given`) name no node.
fn in_parent(
    index: &GraphIndex,
    sub: &Subgraph,
    o: &Output,
    column: ArrayRef,
    given: bool,
) -> ArrayRef {
    let ty = o.call.output_type(o.field);
    let names_node = !given
        && matches!(
            o.call,
            Call::ConnectedComponents { .. } | Call::LabelPropagation { .. }
        );
    let map = |f: &dyn Fn(u32) -> u32| -> ArrayRef {
        let values = column.as_primitive::<UInt32Type>().values();
        Arc::new(UInt32Array::from_iter_values(values.iter().map(|&x| f(x))))
    };
    match ty {
        Some(ColumnType::Node) => map(&|v| sub.nodes[v as usize]),
        Some(ColumnType::Edge) => {
            let edges = sub.edges();
            map(&|e| edges[e as usize])
        }
        Some(ColumnType::UInt32) if names_node => {
            map(&|l| index.topology.original_id(sub.nodes[l as usize]))
        }
        _ => column,
    }
}

/// An output the SQL engine adds to a catalog function's
/// (`functions::outputs`): `describe`'s `n_dropped_edges` and
/// `result_cache_bytes`, of the graph `index` is of, or of its `view`.
fn engine_output(
    index: &GraphIndex,
    view: Option<&Arc<super::subgraph::View>>,
    o: &Output,
) -> Result<ArrayRef> {
    let spec = o.call.spec();
    let one = |n: u64| {
        let n = i64::try_from(n).unwrap_or(i64::MAX);
        Ok(Arc::new(Int64Array::from(vec![n])) as ArrayRef)
    };
    match super::functions::outputs(spec).get(o.field) {
        Some(out) if out.name == super::functions::N_DROPPED_EDGES.name => {
            one(view.map_or(index.n_dropped(), |v| v.n_dropped))
        }
        Some(out) if out.name == super::functions::RESULT_CACHE_BYTES.name => {
            one(index.results().map_or(0, |r| r.bytes(view)))
        }
        _ => Err(DataFusionError::Internal(format!(
            "{} has no output {}",
            spec.name, o.field
        ))),
    }
}

/// `column`, a kernel's `Float64`, as type `to`: an integer count cast, or
/// the index of a value in `ordered` (the `min` or `max` of values read by
/// order) taken from it.
fn retype(column: ArrayRef, to: &DataType, ordered: Option<&ArrayRef>) -> Result<Column> {
    if column.data_type() == to {
        return Ok(Column::Array(column));
    }
    // Strings are held as `LargeUtf8` where there are many (`concat_wide`).
    let of = |t: &DataType| t == to || (t == &DataType::LargeUtf8 && to == &DataType::Utf8);
    match ordered {
        Some(ordered) if of(ordered.data_type()) => {
            let positions: UInt32Array = column
                .as_primitive::<Float64Type>()
                .iter()
                .map(|p| p.map(|p| p as u32))
                .collect();
            Ok(Column::Taken {
                values: Arc::clone(ordered),
                at: positions,
            })
        }
        _ => Ok(Column::Array(cast(&column, to)?)),
    }
}

/// `label_propagation`'s column over the labels it was given: `column` holds
/// each node's as an index into the distinct ones.
fn labels_of(column: &ArrayRef, to: &DataType, given: &NodeValues) -> Column {
    match &given.ordered {
        Some(labels) => Column::Taken {
            values: Arc::clone(labels),
            at: column.as_primitive::<UInt32Type>().clone(),
        },
        // The query gave no rows.
        None => Column::Array(new_null_array(to, column.len())),
    }
}

/// What the labels given to `call` must be, if values of type `t` are not:
/// `label_propagation` hands them on, and takes any value it can put in
/// order; `louvain` numbers communities.
pub fn refused_labels(call: &Call, t: &DataType) -> Option<&'static str> {
    match call {
        Call::Louvain { .. } => (!(t.is_integer() || t == &DataType::Null))
            .then_some("integers from 0, as louvain numbers communities"),
        _ => (!(t.is_numeric() || t == &DataType::Boolean || is_ordered(t)))
            .then_some("strings, numbers, booleans, dates or times"),
    }
}

/// The type of `neighbors_agg`'s column for `agg` over values of type
/// `value`: `UInt32` for `count` and `n_unique`, as `degree`'s; the values'
/// type for the `min` or `max` of values read by order (strings, dates,
/// times and timestamps, see [`is_ordered`]); else `Float64`.
pub fn neighbors_agg_type(agg: AggKind, value: &DataType) -> DataType {
    match agg {
        AggKind::Count | AggKind::NUnique => DataType::UInt32,
        AggKind::Min | AggKind::Max if is_ordered(value) => ordered_type(value),
        _ => DataType::Float64,
    }
}

/// Whether node values of type `t` are read by their order, not as numbers:
/// strings, dates, times, timestamps and durations.
pub fn is_ordered(t: &DataType) -> bool {
    match t {
        DataType::Date32
        | DataType::Date64
        | DataType::Timestamp(..)
        | DataType::Time32(_)
        | DataType::Time64(_)
        | DataType::Duration(_) => true,
        DataType::Dictionary(_, value) => is_ordered(value),
        t => is_string(t),
    }
}

/// The type node values of type `t` (read by order) are kept as: strings as
/// `Utf8`, a dictionary as its values.
pub fn ordered_type(t: &DataType) -> DataType {
    match t {
        DataType::Dictionary(_, value) => ordered_type(value),
        t if is_string(t) => DataType::Utf8,
        t => t.clone(),
    }
}

/// A neighbour aggregation's node values, one per node in dense order.
#[derive(Debug)]
pub struct NodeValues {
    /// Each node's value as the kernels read it: a number, or for values read
    /// by order, the index of its value in `ordered`.
    pub values: Vec<Option<f64>>,
    /// For values read by order ([`is_ordered`]): the distinct values,
    /// sorted, so the order of two indexes is that of their values.
    pub ordered: Option<ArrayRef>,
}

/// For each row of `columns` (values read by order), the index of its value
/// among the distinct values, sorted; and those values.
fn order_codes(columns: &[&ArrayRef]) -> Result<(Vec<Vec<Option<f64>>>, ArrayRef)> {
    let to = ordered_type(columns[0].data_type());
    let cast_columns = columns
        .iter()
        .map(|c| cast(c, &to))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let all = concat_wide(&cast_columns, &to)?;
    let sorted = sort_to_indices(&all, None, None)?;
    let compare = make_comparator(all.as_ref(), all.as_ref(), SortOptions::default())?;
    let mut codes: Vec<Option<f64>> = vec![None; all.len()];
    let mut distinct: Vec<u32> = Vec::new();
    for &row in sorted.values() {
        if all.is_null(row as usize) {
            continue;
        }
        let new = distinct
            .last()
            .is_none_or(|&last| compare(last as usize, row as usize) != Ordering::Equal);
        if new {
            distinct.push(row);
        }
        codes[row as usize] = Some((distinct.len() - 1) as f64);
    }
    let ordered = take(all.as_ref(), &UInt32Array::from(distinct), None)?;
    let mut per_column = Vec::with_capacity(columns.len());
    let mut rest = codes.as_slice();
    for c in columns {
        let (head, tail) = rest.split_at(c.len());
        per_column.push(head.to_vec());
        rest = tail;
    }
    Ok((per_column, ordered))
}

/// Whether a column of type `t` holds strings.
pub fn is_string(t: &DataType) -> bool {
    match t {
        DataType::Utf8 | DataType::LargeUtf8 | DataType::Utf8View => true,
        DataType::Dictionary(_, value) => is_string(value),
        _ => false,
    }
}

/// The node values of a neighbour aggregation, one per node of `index` in
/// dense order, from the `(id, value)` rows `batches` holds.
///
/// A row whose id is
/// null or not a node of the graph is skipped, a null value leaves its node
/// without one, and numbers are read as `f64`. Strings, dates, times and
/// timestamps (for `count`, `n_unique`, `min` and `max`, checked when the
/// query is planned) are read by order: as the index of the value among the
/// distinct values, sorted; so are values of any type with `categories`, for a
/// function that only asks which are equal. The ids follow the node-id rule of the traversals (#271): integers,
/// or strings that are exactly an integer on a graph with integer ids. A node given two rows is an error: which one
/// counts would depend on row order.
///
/// The labels of `call`, a function that takes them
/// ([`super::functions::node_labels`]), are read by order whatever their type
/// (a number too: an `Int64` need not fit an `f64`), except `louvain`'s, which
/// are its community numbers; and `notifier` is told how many ids are not
/// nodes.
pub fn node_values(
    index: &GraphIndex,
    graph: &str,
    call: Option<Call>,
    categories: bool,
    batches: Vec<Vec<ArrayRef>>,
    notifier: &Notifier,
) -> Result<NodeValues> {
    let function = call.map_or("", |c| c.name());
    let labels = call.and_then(|c| super::functions::node_labels(c.spec()));
    let (param, one) = labels.map_or(("values", "value"), |p| (p.name, "label"));
    let numbers_communities = matches!(call, Some(Call::Louvain { .. }));
    let id_type = index.ids.user_type();
    let wrong_id = |got: String| {
        let kind = match id_type {
            DataType::Int64 => "integers",
            _ => "strings",
        };
        DataFusionError::Execution(format!(
            "{function}({param} =>): the first column must be node ids of graph '{graph}', \
             which are {kind}; got {got}"
        ))
    };
    let mut out: Vec<Option<f64>> = vec![None; index.ids.len()];
    let mut given = vec![false; out.len()];
    let by_order = batches.first().is_some_and(|b| {
        let ty = b[1].data_type();
        (labels.is_some() && !numbers_communities)
            || is_ordered(ty)
            || (categories && ty != &DataType::Null)
    });
    let mut missing: HashSet<String> = HashSet::new();
    let (mut codes, ordered) = if by_order {
        let columns: Vec<&ArrayRef> = batches.iter().map(|b| &b[1]).collect();
        let (codes, ordered) = order_codes(&columns)?;
        (codes.into_iter(), Some(ordered))
    } else {
        (Vec::new().into_iter(), None)
    };
    let strict = CastOptions {
        safe: false,
        ..CastOptions::default()
    };
    for batch in batches {
        let (ids, values) = (&batch[0], &batch[1]);
        // The traversals' rule (#271): integers, or strings that are exactly
        // an integer on a graph with integer ids.
        if let Some(row) = traversal::first_refused_node_id(ids, &id_type) {
            return Err(wrong_id(sql_text(ids, row)));
        }
        let user_ids = cast_with_options(ids, &id_type, &strict).map_err(|_| {
            // The first id that does not cast (out of range), as SQL writes it.
            let lenient = cast(ids, &id_type).ok();
            let row =
                lenient.and_then(|l| (0..ids.len()).find(|&i| ids.is_valid(i) && l.is_null(i)));
            wrong_id(row.map_or_else(
                || format!("a column of type {}", ids.data_type()),
                |row| sql_text(ids, row),
            ))
        })?;
        let dense = index
            .ids
            .dense_from_array(user_ids.as_ref())
            .map_err(|e| DataFusionError::Execution(format!("{function}({param} =>): {e}")))?;
        let value_of: Box<dyn Fn(usize) -> Option<f64>> = if by_order {
            let row_codes = codes.next().unwrap_or_default();
            Box::new(move |i| row_codes[i])
        } else {
            let numbers = cast(values, &DataType::Float64)?;
            let numbers = numbers.as_primitive::<Float64Type>().clone();
            Box::new(move |i| numbers.is_valid(i).then(|| numbers.value(i)))
        };
        for (row, node) in dense.iter().enumerate() {
            let Some(node) = *node else {
                if labels.is_some() && user_ids.is_valid(row) {
                    missing.insert(sql_text(&user_ids, row));
                }
                continue;
            };
            let node = node as usize;
            if std::mem::replace(&mut given[node], true) {
                return Err(DataFusionError::Execution(format!(
                    "{function}({param} =>) gives node {} more than one {one}; give each \
                     node one row",
                    sql_text(ids, row)
                )));
            }
            out[node] = value_of(row);
            if let Some(x) = out[node].filter(|_| numbers_communities) {
                if !(0.0..=f64::from(u32::MAX)).contains(&x) {
                    return Err(DataFusionError::Execution(format!(
                        "{function}({param} =>): the labels must be integers from 0, below \
                         2^32; got {}",
                        sql_text(values, row)
                    )));
                }
            }
        }
    }
    if !missing.is_empty() {
        notifier.say(NoticeLevel::On, || {
            super::exec::skipped_ids(function, param, graph, missing.len())
        });
    }
    Ok(NodeValues {
        values: out,
        ordered,
    })
}

/// Row `row` of `values` as SQL writes it (`'Valjean'`, `2.5`).
fn sql_text(values: &ArrayRef, row: usize) -> String {
    let Ok(mut value) = ScalarValue::try_from_array(values, row) else {
        return format!("a value of type {}", values.data_type());
    };
    while let ScalarValue::Dictionary(_, inner) = value {
        value = *inner;
    }
    match value.try_as_str() {
        Some(Some(s)) => format!("'{}'", s.replace('\'', "''")),
        _ => value.to_string(),
    }
}
