//! `LABEL BY n` and `WEIGHT BY w`: what names the nodes on the canvas and
//! how heavy the edges are drawn (URSA-26, URSA-27), and what each is when
//! nothing is asked for.
//!
//! **Labels.** `LABEL BY` finds its values as `SIZE BY` does, after the
//! columns the rule itself made (a pattern's `b.name`). Without it a drawing
//! of up to [`MAX_DEFAULT_LABELS`] nodes is labelled by a text column that
//! names things: `label`, `name`, `title`, `code` and so on, the first whose
//! values are short if there is one, or else the first text column whose
//! values mostly differ (a category names nothing). A node
//! with no value, and every node of a drawing with no such column, is named
//! by its key, which every front end has.
//!
//! **Weights.** `WEIGHT BY` names a numeric column of the result's rows when
//! they are edges, or of the graph's edge tables. Without it, the edges are
//! weighted by `AS edges(…, w)`'s third column, or by a column `weight`.
//! Edges that were read by the graph's index (`induced_edges`) have no
//! columns with them: their weights are looked up in the edge table by
//! their two ends, and parallel edges all take the heaviest's.

use std::collections::{HashMap, HashSet};

use datafusion::arrow::array::{Array, ArrayRef, Float32Array, RecordBatch};
use datafusion::arrow::compute::cast;
use datafusion::arrow::datatypes::DataType;
use datafusion::arrow::util::display::{ArrayFormatter, FormatOptions};
use datafusion::error::Result;
use datafusion::prelude::SessionContext;
use ursa_viz::model::{Column as ModelColumn, Role, Values};

use super::build::EdgeList;
use super::clauses::Name;
use super::style::{
    degree_column, find_name, resolve, run_algorithms, vertex_column, Column, Found, NodeValues,
};
use super::{plan_err, scan_columns, Drawing, RunSql, Style};
use crate::graph::schema::graph_table;
use crate::graph::PropertyGraph;

/// The most nodes a drawing nobody asked to label is labelled for: a label
/// is a string a node, sent with the graph.
pub const MAX_DEFAULT_LABELS: usize = 200_000;
/// The most edges a drawing nobody asked to weigh is weighed for.
pub const MAX_DEFAULT_WEIGHTS: usize = 1_000_000;
/// The edge column that weighs the edges unless another is named.
pub const WEIGHT: &str = "weight";
/// The mean length, in characters, up to which names are short ([`short`]).
const MAX_SHORT: usize = 20;
/// What the label column is called when another node column has its name.
pub const LABEL_SUFFIX: &str = " (label)";

/// Column names that name a node, the best first.
const NAMES: [&str; 8] = [
    "label",
    "name",
    "title",
    "display_name",
    "full_name",
    "handle",
    "username",
    "code",
];

/// The nodes' names: a column the drawing has already, or one to add.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum LabelBy {
    Has(String),
    New { by: String, values: Values },
}

fn is_text(t: &DataType) -> bool {
    match t {
        DataType::Utf8 | DataType::LargeUtf8 | DataType::Utf8View => true,
        DataType::Dictionary(_, values) => is_text(values),
        _ => false,
    }
}

/// How good a name for a label `name` is: lower is better.
fn rank(name: &str) -> Option<usize> {
    NAMES.iter().position(|n| n.eq_ignore_ascii_case(name))
}

/// Of `columns` (name, type), the text ones that may name the nodes: those
/// whose own names say so, the best first, and then the rest in order. The
/// flag is whether the name says so.
fn candidates(columns: &[(String, DataType)]) -> Vec<(String, bool)> {
    let mut named: Vec<(usize, &String)> = Vec::new();
    let mut rest = Vec::new();
    for (name, _) in columns.iter().filter(|(_, t)| is_text(t)) {
        match rank(name) {
            Some(r) => named.push((r, name)),
            None => rest.push((name.clone(), false)),
        }
    }
    named.sort();
    let named = named.into_iter().map(|(_, n)| (n.clone(), true));
    named.chain(rest).collect()
}

/// Every value as text, NULL for none.
fn texts(values: &ArrayRef) -> Result<Vec<Option<String>>> {
    let options = FormatOptions::default();
    let shown = ArrayFormatter::try_new(values.as_ref(), &options)?;
    Ok((0..values.len())
        .map(|i| values.is_valid(i).then(|| shown.value(i).to_string()))
        .collect())
}

fn dict(texts: &[Option<String>]) -> Values {
    Values::dict(texts.iter().map(|t| t.as_deref()))
}

/// Whether most of the values that are there differ: names do, categories
/// do not.
fn mostly_differ(texts: &[Option<String>]) -> bool {
    let given = texts.iter().flatten().count();
    let distinct: HashSet<&String> = texts.iter().flatten().collect();
    given > 0 && 2 * distinct.len() > given
}

/// What labels `drawing`'s nodes: what `style` asks, or else a column that
/// names them, if there is one.
pub(super) async fn label(
    ctx: &SessionContext,
    sql: &dyn RunSql,
    drawing: &mut Drawing,
    style: &Style,
    nodes: Option<&NodeValues>,
) -> Result<()> {
    let n = drawing.edges.n as usize;
    drawing.edges.label = match &style.label {
        Some(name) => Some(asked_label(ctx, sql, drawing, nodes, name).await?),
        None if n <= MAX_DEFAULT_LABELS => default_label(ctx, drawing).await,
        None => None,
    };
    Ok(())
}

async fn asked_label(
    ctx: &SessionContext,
    sql: &dyn RunSql,
    drawing: &Drawing,
    nodes: Option<&NodeValues>,
    name: &Name,
) -> Result<LabelBy> {
    let edges = &drawing.edges;
    let has = edges.node_columns.iter().map(|c| c.name.as_str());
    if let Some(i) = find_name(has, &name.ident) {
        return Ok(LabelBy::Has(edges.node_columns[i].name.clone()));
    }
    let graph = drawing.graph.as_deref();
    let own = drawing.own.as_ref();
    let column = match resolve(ctx, graph, nodes, own, "LABEL BY", name).await? {
        Found::Nodes(i) => nodes.expect("NODES was given").column(i),
        Found::Own(i) => own.expect("the result's rows").column(i),
        Found::Vertex => vertex_column(ctx, graph.expect("a graph"), &name.ident).await?,
        Found::Algorithm(algorithm) => {
            let graph = graph.expect("an algorithm has a graph");
            run_algorithms(ctx, sql, graph, &[algorithm])
                .await?
                .column_named(algorithm)
        }
        Found::Degree => degree_column(edges),
    };
    let texts = texts(&column.per_node(&drawing.index, edges.n as usize)?)?;
    if texts.iter().all(Option::is_none) {
        return plan_err(format!(
            "LABEL BY {}: no node has a value (are the ids the graph's?)",
            name.shown
        ));
    }
    Ok(LabelBy::New {
        by: name.shown.clone(),
        values: dict(&texts),
    })
}

/// A column that names the nodes, if there is one. What cannot be read is
/// no label, not an error: nobody asked.
async fn default_label(ctx: &SessionContext, drawing: &Drawing) -> Option<LabelBy> {
    let edges = &drawing.edges;
    let n = edges.n as usize;
    // The rule's own: a pattern's properties.
    let texts_of = |c: &ModelColumn| matches!(c.values, Values::Dict { .. });
    let columns: Vec<(String, DataType)> = (edges.node_columns.iter())
        .filter(|c| texts_of(c))
        .map(|c| (c.name.clone(), DataType::Utf8))
        .collect();
    for (name, says) in candidates(&columns) {
        let column = edges.node_columns.iter().find(|c| c.name == name)?;
        let Values::Dict { values, codes } = &column.values else {
            continue;
        };
        let given = codes
            .iter()
            .filter(|&&c| c != ursa_viz::model::NULL)
            .count();
        if says || 2 * values.len() > given {
            return Some(LabelBy::Has(name));
        }
    }
    let new = |name: String, says: bool, column: Column| -> Option<LabelBy> {
        let texts = texts(&column.per_node(&drawing.index, n).ok()?).ok()?;
        let good = match says {
            true => texts.iter().any(Option::is_some),
            false => mostly_differ(&texts),
        };
        good.then(|| LabelBy::New {
            by: name,
            values: dict(&texts),
        })
    };
    // The result's rows, when each is a node.
    if let Some(own) = &drawing.own {
        for (name, says) in candidates(&own.value_columns()) {
            if let Some(label) = new(name.clone(), says, own.column_named(&name)) {
                return Some(label);
            }
        }
    }
    // The graph's vertex tables. Text keys are names already, unless a
    // column says it has better ones.
    let graph = drawing.graph.as_deref()?;
    let state = ctx.state();
    let mut columns: Vec<(String, DataType)> = Vec::new();
    let mut text_keys = false;
    for v in &graph.vertex_tables {
        let schema = graph_table(&state, &graph.name, &v.table)
            .await
            .ok()?
            .schema();
        for f in schema.fields() {
            if f.name() == &v.key {
                text_keys |= is_text(f.data_type());
            } else if !columns.iter().any(|(name, _)| name == f.name()) {
                columns.push((f.name().clone(), f.data_type().clone()));
            }
        }
    }
    let mut long = None;
    for (name, says) in candidates(&columns) {
        // Long names are better than keys, or than a column that may not
        // name at all.
        if !says && (text_keys || long.is_some()) {
            break;
        }
        let column = vertex_column(ctx, graph, &name).await.ok()?;
        let Some(label) = new(name, says, column) else {
            continue;
        };
        if short(&label) {
            return Some(label);
        }
        long = long.or(Some(label));
    }
    long
}

/// Whether most nodes have a value and it is short enough to read beside a
/// disc: an airport's `code`, not its `name`.
fn short(label: &LabelBy) -> bool {
    let LabelBy::New { values, .. } = label else {
        return true;
    };
    let Values::Dict { values, codes } = values else {
        return true;
    };
    let given = codes.iter().filter(|&&c| c != ursa_viz::model::NULL);
    let chars: usize = values.iter().map(|v| v.chars().count()).sum();
    2 * given.count() > codes.len() && chars <= MAX_SHORT * values.len()
}

/// The numeric columns of `graph`'s edge tables, each once.
async fn edge_numbers(ctx: &SessionContext, graph: &PropertyGraph) -> Result<Vec<String>> {
    let state = ctx.state();
    let mut out: Vec<String> = Vec::new();
    for e in &graph.edge_tables {
        let schema = graph_table(&state, &graph.name, &e.table).await?.schema();
        for f in schema.fields() {
            let end = f.name() == &e.source || f.name() == &e.destination;
            if !end && f.data_type().is_numeric() && !out.contains(f.name()) {
                out.push(f.name().clone());
            }
        }
    }
    Ok(out)
}

/// The edge column of `graph` that `asked` names, or [`WEIGHT`] when nothing
/// is asked: its name in the tables. An error when what was asked for is
/// not there.
pub(super) async fn graph_weight(
    ctx: &SessionContext,
    graph: &PropertyGraph,
    asked: Option<&Name>,
) -> Result<Option<String>> {
    let columns = edge_numbers(ctx, graph).await?;
    let ident = asked.map_or(WEIGHT, |n| n.ident.as_str());
    let found = find_name(columns.iter().map(String::as_str), ident);
    match (found, asked) {
        (Some(i), _) => Ok(Some(columns[i].clone())),
        (None, None) => Ok(None),
        (None, Some(name)) => plan_err(format!(
            "WEIGHT BY {}: graph '{}' has no numeric edge column named '{}'. {}",
            name.shown,
            graph.name,
            name.ident,
            match columns.is_empty() {
                true => "Its edges have none".to_string(),
                false => format!("Its edges have {}", columns.join(", ")),
            }
        )),
    }
}

/// `values` as weights: NaN for NULL.
pub(super) fn weights(values: &ArrayRef) -> Result<Vec<f32>> {
    let numbers = cast(values, &DataType::Float32)?;
    let numbers = numbers
        .as_any()
        .downcast_ref::<Float32Array>()
        .expect("cast to Float32");
    Ok(numbers.iter().map(|v| v.unwrap_or(f32::NAN)).collect())
}

/// What weighs `drawing`'s edges, once they are read: a column they came
/// with, or the edge table's.
pub(super) async fn weigh(
    ctx: &SessionContext,
    drawing: &mut Drawing,
    asked: Option<&Name>,
) -> Result<()> {
    let edges = &mut drawing.edges;
    if edges.weight_by.is_some() {
        return Ok(());
    }
    // `AS edges(…, w)`, and then a column by its name.
    let by_role = drawing.roles.iter().find(|(_, role)| role == WEIGHT);
    let ident = match (asked, by_role) {
        (Some(name), _) => name.ident.as_str(),
        (None, Some((column, _))) => column.as_str(),
        (None, None) => WEIGHT,
    };
    let numeric = |c: &&ModelColumn| !matches!(c.values, Values::Dict { .. });
    let has: Vec<&str> = (edges.edge_columns.iter())
        .filter(numeric)
        .map(|c| c.name.as_str())
        .collect();
    if let Some(i) = find_name(has.iter().copied(), ident) {
        edges.weight_by = Some(has[i].to_string());
        return Ok(());
    }
    let Some(graph) = &drawing.graph else {
        return match asked {
            None => Ok(()),
            Some(name) => plan_err(format!(
                "WEIGHT BY {}: the edges drawn have no numeric column named '{}'{}",
                name.shown,
                name.ident,
                match has.is_empty() {
                    true => String::new(),
                    false => format!("; they have {}", has.join(", ")),
                }
            )),
        };
    };
    if asked.is_none() && edges.src.len() > MAX_DEFAULT_WEIGHTS {
        return Ok(());
    }
    let column = match graph_weight(ctx, graph, asked).await {
        Ok(Some(column)) => column,
        Err(e) if asked.is_some() => return Err(e),
        _ => return Ok(()),
    };
    let index = &drawing.index;
    let found = between(
        ctx,
        graph,
        &column,
        |ids| index.lookup(ids),
        &edges.src,
        &edges.dst,
    )
    .await;
    match found {
        Ok(values) => add_weights(edges, column, values),
        Err(e) if asked.is_some() => return Err(e),
        Err(_) => {}
    }
    Ok(())
}

/// Weigh the edges by the column `name`, one value an edge.
pub(super) fn add_weights(edges: &mut EdgeList, name: String, values: Vec<f32>) {
    let column = ModelColumn::new(name.clone(), Some(Role::Metric), Values::F32(values));
    edges.edge_columns.push(column);
    edges.weight_by = Some(name);
}

/// The value `graph`'s edge tables have in `column` for each edge
/// `(src[i], dst[i])`, nodes as `node_of` finds them by their keys: NaN for
/// an edge with none. An edge the tables have only the other way round (a
/// path walked against it) takes that one's.
pub(super) async fn between(
    ctx: &SessionContext,
    graph: &PropertyGraph,
    column: &str,
    node_of: impl Fn(&ArrayRef) -> Result<Vec<Option<u32>>>,
    src: &[u32],
    dst: &[u32],
) -> Result<Vec<f32>> {
    let mut found: HashMap<(u32, u32), f32> = (src.iter().zip(dst))
        .flat_map(|(&s, &d)| [((s, d), f32::NAN), ((d, s), f32::NAN)])
        .collect();
    let state = ctx.state();
    for e in &graph.edge_tables {
        let provider = graph_table(&state, &graph.name, &e.table).await?;
        if provider.schema().index_of(column).is_err() {
            continue;
        }
        let columns = [e.source.as_str(), e.destination.as_str(), column];
        for b in scan_columns(ctx, graph, &e.table, &columns).await? {
            let (s, d) = (node_of(b.column(0))?, node_of(b.column(1))?);
            for (i, w) in weights(b.column(2))?.into_iter().enumerate() {
                let (Some(s), Some(d)) = (s[i], d[i]) else {
                    continue;
                };
                if let Some(most) = found.get_mut(&(s, d)) {
                    // NaN is less than any weight here.
                    *most = most.max(w);
                }
            }
        }
    }
    Ok((src.iter().zip(dst))
        .map(|(&s, &d)| {
            let own = found[&(s, d)];
            if own.is_nan() {
                found[&(d, s)]
            } else {
                own
            }
        })
        .collect())
}

/// The third column of `batches` for the rows whose first two, an edge's
/// ends, are both there: the rows a drawing's edges are made of.
pub(super) fn weights_of_rows(batches: &[RecordBatch], out: &mut Vec<f32>) -> Result<()> {
    for b in batches {
        let (s, d) = (b.column(0), b.column(1));
        let values = weights(b.column(2))?;
        let kept = (0..b.num_rows()).filter(|&i| s.is_valid(i) && d.is_valid(i));
        out.extend(kept.map(|i| values[i]));
    }
    Ok(())
}

/// The names `graph`'s vertex tables have in `column` for the `count` nodes
/// `node_of` finds by their keys, numbered from 0: for the nodes a step of
/// an explore session adds. `None` when no table has the column.
pub(super) async fn names_of(
    ctx: &SessionContext,
    graph: &PropertyGraph,
    column: &str,
    node_of: impl Fn(&ArrayRef) -> Result<Vec<Option<u32>>>,
    count: usize,
) -> Result<Option<Vec<Option<String>>>> {
    let state = ctx.state();
    let mut out = None;
    for v in &graph.vertex_tables {
        let schema = graph_table(&state, &graph.name, &v.table).await?.schema();
        let names = schema.fields().iter().map(|f| f.name().as_str());
        let Some(at) = find_name(names, column) else {
            continue;
        };
        let field = schema.field(at).name().as_str();
        if field == v.key {
            continue;
        }
        let out = out.get_or_insert_with(|| vec![None; count]);
        for b in scan_columns(ctx, graph, &v.table, &[v.key.as_str(), field]).await? {
            let options = FormatOptions::default();
            let shown = ArrayFormatter::try_new(b.column(1).as_ref(), &options)?;
            for (i, node) in node_of(b.column(0))?.into_iter().enumerate() {
                let Some(slot) = node.and_then(|n| out.get_mut(n as usize)) else {
                    continue;
                };
                if slot.is_none() && b.column(1).is_valid(i) {
                    *slot = Some(shown.value(i).to_string());
                }
            }
        }
    }
    Ok(out)
}
