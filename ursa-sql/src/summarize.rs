//! DuckPGQ's `SUMMARIZE PROPERTY GRAPH g` and its table function
//! `summarize_property_graph('g')` (URSA-142 follow-up): one row per vertex
//! and edge table, with DuckPGQ's 22 columns and statistics.
//!
//! - A vertex table's row has its `vertex_count`; the rest is NULL.
//! - An edge table's row has its `source_table` and `destination_table`
//!   (the vertex tables it references, NULL without one), `edge_count`, the
//!   distinct non-NULL source and destination keys, the vertices no edge
//!   leaves (`isolated_sources`) or reaches (`isolated_destinations`), and
//!   the average, least, greatest and quartiles of the in- and out-degrees,
//!   over the keys that have edges.
//!
//! Tables are named as the graph's definition wrote them, case kept. The
//! quartiles are `approx_percentile_cont`'s, as DuckPGQ's are DuckDB's
//! `approx_quantile`'s; on small tables the two can differ.
//!
//! `FROM (SUMMARIZE PROPERTY GRAPH g)`, which sqlparser cannot read, becomes
//! `FROM (SELECT * FROM summarize_property_graph('g'))` before parsing
//! ([`rewrite_mapped`]), and the call becomes the summary's rows
//! ([`expand`]).

use std::ops::ControlFlow;

use datafusion::common::ScalarValue;
use datafusion::error::{DataFusionError, Result};
use datafusion::prelude::SessionContext;
use datafusion::sql::parser::Statement as DFStatement;
use datafusion::sql::sqlparser::ast::{
    Expr, FunctionArg, FunctionArgExpr, Query, TableFactor, Value, VisitorMut,
};
use datafusion::sql::sqlparser::dialect::{Dialect, GenericDialect};
use datafusion::sql::sqlparser::parser::Parser;
use datafusion::sql::sqlparser::tokenizer::{Token, TokenWithSpan, Tokenizer};
use ursa_engine::graph::composite::key_sql;
use ursa_engine::graph::{self, PropertyGraph};

use crate::duckdb::for_each_mut;
use crate::parser::byte_offset;
use crate::source_map::Rewritten;

/// DuckPGQ's table function.
const FUNCTION: &str = "summarize_property_graph";

/// `sql` with each `(SUMMARIZE [PROPERTY] GRAPH name)` as
/// `(SELECT * FROM summarize_property_graph('name'))`. Text that does not
/// tokenize is returned as it is.
pub(crate) fn rewrite_mapped(sql: &str, dialect: &dyn Dialect) -> Rewritten {
    let mut out = Rewritten::new(sql.len());
    if !sql.to_ascii_uppercase().contains("SUMMARIZE") {
        return out.finish(sql);
    }
    let Ok(tokens) = Tokenizer::new(dialect, sql).tokenize_with_location() else {
        return out.finish(sql);
    };
    let tokens: Vec<&TokenWithSpan> = tokens
        .iter()
        .filter(|t| !matches!(t.token, Token::Whitespace(_) | Token::EOF))
        .collect();
    let word = |i: usize, w: &str| match tokens.get(i).map(|t| &t.token) {
        Some(Token::Word(word)) => word.quote_style.is_none() && word.value.eq_ignore_ascii_case(w),
        _ => false,
    };
    let mut replacements = Vec::new();
    for i in 0..tokens.len() {
        if tokens[i].token != Token::LParen || !word(i + 1, "SUMMARIZE") {
            continue;
        }
        let at = if word(i + 2, "PROPERTY") {
            i + 3
        } else {
            i + 2
        };
        if !word(at, "GRAPH") {
            continue;
        }
        let Some(Token::Word(name)) = tokens.get(at + 1).map(|t| &t.token) else {
            continue;
        };
        if tokens.get(at + 2).map(|t| &t.token) != Some(&Token::RParen) {
            continue;
        }
        let name = match name.quote_style {
            Some(_) => name.value.clone(),
            None => name.value.to_lowercase(),
        };
        let (Some(start), Some(end)) = (
            byte_offset(sql, tokens[i + 1].span.start),
            byte_offset(sql, tokens[at + 1].span.end),
        ) else {
            continue;
        };
        let with = format!("SELECT * FROM {FUNCTION}('{}')", name.replace('\'', "''"));
        replacements.push((start, end, with));
    }
    for (start, end, with) in replacements {
        out.replace(sql, start, end, &with);
    }
    out.finish(sql)
}

/// Replace each `summarize_property_graph('g')` in `FROM` with its rows.
///
/// The summary is worked out first and its rows written in as `VALUES`:
/// DataFusion 55 pushes a filter whose column is a constant below an
/// aggregate with no `GROUP BY`, which then still gives its one row, so
/// `WHERE is_vertex_table` over the query itself kept the edge tables' rows.
pub(crate) async fn expand(ctx: &SessionContext, statement: &mut DFStatement) -> Result<()> {
    let mut calls = Calls {
        replace: None,
        found: Vec::new(),
    };
    for_each_mut(statement, &mut calls);
    if calls.found.is_empty() {
        return Ok(());
    }
    let mut queries = Vec::new();
    for graph in std::mem::take(&mut calls.found) {
        queries.push(rows_query(ctx, &graph?).await?);
    }
    queries.reverse();
    let mut calls = Calls {
        replace: Some(queries),
        found: Vec::new(),
    };
    for_each_mut(statement, &mut calls);
    Ok(())
}

/// Finds the calls (the graph each names), then, given their queries in
/// order, puts each in place of its call.
struct Calls {
    /// The queries still to put in, last first.
    replace: Option<Vec<Query>>,
    found: Vec<Result<String>>,
}

impl VisitorMut for Calls {
    type Break = ();

    fn pre_visit_table_factor(&mut self, factor: &mut TableFactor) -> ControlFlow<()> {
        let TableFactor::Table {
            name,
            args: Some(args),
            alias,
            ..
        } = factor
        else {
            return ControlFlow::Continue(());
        };
        let is_ours = matches!(name.0.as_slice(), [part]
            if part.as_ident().is_some_and(|i| i.value.eq_ignore_ascii_case(FUNCTION)));
        if !is_ours {
            return ControlFlow::Continue(());
        }
        match &mut self.replace {
            None => {
                let graph = match args.args.as_slice() {
                    [FunctionArg::Unnamed(FunctionArgExpr::Expr(expr))] => graph_name(expr),
                    _ => None,
                };
                self.found.push(graph.ok_or_else(|| {
                    DataFusionError::Plan(format!(
                        "{FUNCTION} takes one argument, the graph's name: {FUNCTION}('g')"
                    ))
                }));
            }
            Some(queries) => {
                if let Some(query) = queries.pop() {
                    *factor = TableFactor::Derived {
                        lateral: false,
                        subquery: Box::new(query),
                        alias: alias.take(),
                        sample: None,
                    };
                }
            }
        }
        ControlFlow::Continue(())
    }
}

/// The graph a call names: a string folds to lower case, as DuckPGQ's
/// names do (URSA-139); a bare name too, a quoted one keeps its case.
fn graph_name(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Value(v) => match &v.value {
            Value::SingleQuotedString(s) => Some(s.to_lowercase()),
            _ => None,
        },
        Expr::Identifier(i) if i.quote_style.is_none() => Some(i.value.to_lowercase()),
        Expr::Identifier(i) => Some(i.value.clone()),
        _ => None,
    }
}

/// The summary of graph `name` as a query of its rows, worked out now.
pub(crate) async fn rows_query(ctx: &SessionContext, name: &str) -> Result<Query> {
    let Some(graph) = graph::registry_of(ctx).get(name) else {
        return Err(DataFusionError::Plan(format!(
            "graph '{name}' does not exist; SHOW GRAPHS lists the graphs"
        )));
    };
    let batches = ctx.sql(&summary_sql(&graph)).await?.collect().await?;
    let mut rows = Vec::new();
    for batch in &batches {
        for row in 0..batch.num_rows() {
            let mut cells = Vec::new();
            for column in batch.columns() {
                cells.push(sql_literal(&ScalarValue::try_from_array(column, row)?));
            }
            rows.push(format!("({})", cells.join(", ")));
        }
    }
    let mut columns = vec![
        "CAST(column1 AS VARCHAR) AS table_name".to_string(),
        "CAST(column2 AS BOOLEAN) AS is_vertex_table".to_string(),
    ];
    for (i, (column, ty)) in COLUMNS.iter().enumerate() {
        columns.push(format!("CAST(column{} AS {ty}) AS {column}", i + 3));
    }
    let sql = format!(
        "SELECT {} FROM (VALUES {}) AS summary",
        columns.join(", "),
        rows.join(", ")
    );
    Parser::new(&GenericDialect {})
        .try_with_sql(&sql)
        .and_then(|mut p| p.parse_query())
        .map(|q| *q)
        .map_err(|e| DataFusionError::Internal(format!("SUMMARIZE PROPERTY GRAPH: {e}, in {sql}")))
}

/// `value` as SQL: one of the summary's types, or NULL.
fn sql_literal(value: &ScalarValue) -> String {
    match value {
        ScalarValue::Utf8(Some(s))
        | ScalarValue::Utf8View(Some(s))
        | ScalarValue::LargeUtf8(Some(s)) => literal(s),
        ScalarValue::Boolean(Some(b)) => b.to_string(),
        ScalarValue::Int64(Some(i)) => i.to_string(),
        // Debug prints the shortest text that reads back as the same f64.
        ScalarValue::Float64(Some(f)) => format!("{f:?}"),
        _ => "NULL".to_string(),
    }
}

fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// DuckPGQ's columns after `is_vertex_table`, with their types.
const COLUMNS: [(&str, &str); 20] = [
    ("source_table", "VARCHAR"),
    ("destination_table", "VARCHAR"),
    ("vertex_count", "BIGINT"),
    ("edge_count", "BIGINT"),
    ("unique_source_count", "BIGINT"),
    ("unique_destination_count", "BIGINT"),
    ("isolated_sources", "BIGINT"),
    ("isolated_destinations", "BIGINT"),
    ("avg_in_degree", "DOUBLE"),
    ("min_in_degree", "BIGINT"),
    ("max_in_degree", "BIGINT"),
    ("q25_in_degree", "BIGINT"),
    ("q50_in_degree", "BIGINT"),
    ("q75_in_degree", "BIGINT"),
    ("avg_out_degree", "DOUBLE"),
    ("min_out_degree", "BIGINT"),
    ("max_out_degree", "BIGINT"),
    ("q25_out_degree", "BIGINT"),
    ("q50_out_degree", "BIGINT"),
    ("q75_out_degree", "BIGINT"),
];

/// One row's select list: `table_name`, `is_vertex_table`, then each of
/// [`COLUMNS`] from `value`, NULL where it gives none, cast to its type.
fn row(table_name: &str, is_vertex: bool, value: impl Fn(&str) -> Option<String>) -> String {
    let mut items = vec![
        format!("CAST({} AS VARCHAR) AS table_name", literal(table_name)),
        format!("{is_vertex} AS is_vertex_table"),
    ];
    for (column, ty) in COLUMNS {
        let v = value(column).unwrap_or_else(|| "NULL".into());
        items.push(format!("CAST({v} AS {ty}) AS {column}"));
    }
    items.join(", ")
}

/// The degree statistics of `table` grouped by `key`, as one row of
/// `{prefix}avg`, `min`, `max`, `q25`, `q50`, `q75`.
fn degrees(table: &str, key: &str, prefix: &str) -> String {
    format!(
        "(SELECT avg(d) AS {prefix}avg, min(d) AS {prefix}min, max(d) AS {prefix}max, \
         approx_percentile_cont(d, 0.25) AS {prefix}q25, \
         approx_percentile_cont(d, 0.5) AS {prefix}q50, \
         approx_percentile_cont(d, 0.75) AS {prefix}q75 \
         FROM (SELECT count(*) AS d FROM {table} GROUP BY {key}) AS degree_groups)"
    )
}

/// The vertices of `vertex` (table, key of `v`) that no edge of `table`
/// meets at `column` (of `e`).
fn isolated(vertex: Option<(String, String)>, table: &str, column: &str, alias: &str) -> String {
    match vertex {
        Some((vertex_table, key)) => format!(
            "(SELECT count({key}) AS {alias} FROM {vertex_table} AS v \
             LEFT JOIN {table} AS e ON {key} = {column} WHERE {column} IS NULL)"
        ),
        None => format!("(SELECT CAST(NULL AS BIGINT) AS {alias})"),
    }
}

fn summary_sql(graph: &PropertyGraph) -> String {
    let mut parts = Vec::new();
    for v in &graph.vertex_tables {
        let select = row(graph.spelled(&v.name), true, |c| {
            (c == "vertex_count").then(|| "count(*)".to_string())
        });
        parts.push(format!(
            "SELECT {select} FROM {}",
            v.table.to_quoted_string()
        ));
    }
    for e in &graph.edge_tables {
        let table = e.table.to_quoted_string();
        // A key of several columns is compared as one value (URSA-143).
        let end = |of: Option<&str>, source: bool| match source {
            true => key_sql(of, &e.source, &e.source_columns),
            false => key_sql(of, &e.destination, &e.destination_columns),
        };
        let (source, destination) = (end(None, true), end(None, false));
        let vertex = |name: &Option<String>| {
            name.as_ref()
                .and_then(|n| graph.vertex_tables.iter().find(|v| &v.name == n))
        };
        let (from, to) = (vertex(&e.source_vertex), vertex(&e.destination_vertex));
        let spelled = |v: Option<&ursa_engine::graph::VertexTable>| {
            v.map(|v| literal(graph.spelled(&v.name)))
        };
        let key = |v: Option<&ursa_engine::graph::VertexTable>| {
            v.map(|v| {
                let key = key_sql(Some("v"), &v.key, &v.key_columns);
                (v.table.to_quoted_string(), key)
            })
        };
        let (source_table, destination_table) = (spelled(from), spelled(to));
        let select = row(graph.spelled(&e.name), false, |c| match c {
            "source_table" => source_table.clone(),
            "destination_table" => destination_table.clone(),
            "edge_count" => Some("counts.edge_count".into()),
            "unique_source_count" => Some("counts.unique_sources".into()),
            "unique_destination_count" => Some("counts.unique_destinations".into()),
            "isolated_sources" => Some("isolated_from.isolated_sources".into()),
            "isolated_destinations" => Some("isolated_to.isolated_destinations".into()),
            "vertex_count" => None,
            other => {
                // `avg_in_degree` → `in_degrees.in_avg`.
                let (stat, side) = other.split_once('_')?;
                let side = side.strip_suffix("_degree")?;
                Some(format!("{side}_degrees.{side}_{stat}"))
            }
        });
        parts.push(format!(
            "SELECT {select} FROM \
             (SELECT count(*) AS edge_count, count(DISTINCT {source}) AS unique_sources, \
               count(DISTINCT {destination}) AS unique_destinations FROM {table}) AS counts \
             CROSS JOIN {} AS in_degrees \
             CROSS JOIN {} AS out_degrees \
             CROSS JOIN {} AS isolated_from \
             CROSS JOIN {} AS isolated_to",
            degrees(&table, &destination, "in_"),
            degrees(&table, &source, "out_"),
            isolated(key(from), &table, &end(Some("e"), true), "isolated_sources"),
            isolated(
                key(to),
                &table,
                &end(Some("e"), false),
                "isolated_destinations"
            ),
        ));
    }
    parts.join(" UNION ALL ")
}
