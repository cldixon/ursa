//! DuckDB habits that DataFusion plans differently or refuses with a message
//! that does not say what to write (#417).
//!
//! Accepted, by changing the statement before it is planned
//! ([`accept`]):
//!
//! - `SET threads = n` is `SET datafusion.execution.target_partitions = n`.
//! - `CREATE TEMP TABLE` and `CREATE TEMP VIEW`: every table and view of a
//!   session is temporary already (a database file stores views, never as
//!   `TEMP`), so the keyword is dropped. DataFusion refuses it.
//!
//! Accepted when the statement fails to plan, by planning it again
//! ([`retry`]):
//!
//! - `ORDER BY ALL` (`ASC`, `DESC`, `NULLS …`) is `ORDER BY 1, 2, …`, one
//!   position per column of the `SELECT` list, when that list names its
//!   columns. A column named `all` is still ordered by first.
//!
//! Explained when the statement fails ([`explain`]):
//!
//! - a graph function called as a scalar, `SELECT pagerank(g)`: it is a table
//!   function, `SELECT * FROM pagerank(g)`;
//! - a graph function named as a column, `SELECT pagerank FROM g.nodes`: join
//!   its rows on `id`;
//! - a graph named as a table, `FROM g` (#300): read `g.nodes` or
//!   `g.edges`, match a pattern with `GRAPH_TABLE`, or call a graph function;
//!   and `FROM g.nodes` on a graph of several vertex tables, which has no
//!   `nodes`: read the vertex table itself;
//! - an unquoted file name, `FROM edges.csv`, read as schema `edges`, table
//!   `csv`: quote the path;
//! - DuckPGQ's scalar path functions (`iterativelength`, `shortestpath`,
//!   `reachability`, `cheapest_path_length`), the plumbing of its `MATCH`:
//!   find paths with `GRAPH_TABLE … ANY SHORTEST` or `shortest_path()` (#298);
//! - `SET` of a name with no `ursa.` or `datafusion.` prefix;
//! - `ORDER BY ALL` after `SELECT *`;
//! - a DuckDB function DataFusion has under another name, `len(s)`: use
//!   `length(s)` (URSA-24).

use std::ops::ControlFlow;

use datafusion::common::{Column, SchemaError};
use datafusion::error::DataFusionError;
use datafusion::prelude::SessionContext;
use datafusion::sql::parser::{CopyToSource, Statement as DFStatement};
use datafusion::sql::sqlparser::ast::{
    Expr, Ident, ObjectName, OrderByKind, Query, Select, SelectItem, Set, SetExpr,
    Statement as SqlStatement, Value, Visit, VisitMut, Visitor, VisitorMut,
};
use ursa_engine::error::matched;
use ursa_engine::graph::functions;

/// DataFusion's setting for DuckDB's `threads`.
const THREADS: [&str; 3] = ["datafusion", "execution", "target_partitions"];

/// `statement` with the DuckDB forms DataFusion refuses but means the same
/// as one it takes (see the module docs).
pub(crate) fn accept(statement: &mut DFStatement) -> datafusion::error::Result<()> {
    let DFStatement::Statement(inner) = statement else {
        return Ok(());
    };
    match inner.as_mut() {
        // `SET name = ['a', 'b']`: DataFusion's own error is a dump of the
        // expression (URSA-140). DuckPGQ's `SET active_grammar_extensions`
        // never gets here; the parser takes it.
        SqlStatement::Set(Set::SingleAssignment {
            variable, values, ..
        }) if values.iter().any(|v| matches!(v, Expr::Array(_))) => {
            let values: Vec<String> = values.iter().map(ToString::to_string).collect();
            return Err(DataFusionError::Plan(format!(
                "SET {variable} = {}: a setting takes one value, not a list. SHOW ALL lists \
                 the settings and their values",
                values.join(", ")
            )));
        }
        SqlStatement::Set(Set::SingleAssignment { variable, .. })
            if is_word(variable, "threads") =>
        {
            if cfg!(target_arch = "wasm32") {
                return Err(DataFusionError::NotImplemented(
                    "SET threads is not supported in the browser, which runs each query on one \
                     thread"
                        .into(),
                ));
            }
            *variable = ObjectName::from(THREADS.map(Ident::new).to_vec());
        }
        SqlStatement::CreateTable(table) => table.temporary = false,
        SqlStatement::CreateView(view) => view.temporary = false,
        _ => {}
    }
    Ok(())
}

/// Whether `name` is the single unquoted identifier `word`.
fn is_word(name: &ObjectName, word: &str) -> bool {
    match name.0.as_slice() {
        [part] => part
            .as_ident()
            .is_some_and(|i| i.quote_style.is_none() && i.value.eq_ignore_ascii_case(word)),
        _ => false,
    }
}

/// `statement` again, with `ORDER BY ALL` as positions, if `err` is the
/// error DataFusion gives for it and there is an `ORDER BY ALL` to rewrite.
pub(crate) fn retry(statement: &DFStatement, err: &DataFusionError) -> Option<DFStatement> {
    let (field, _) = field_not_found(err)?;
    if field.relation.is_some() || field.name != "all" {
        return None;
    }
    let mut statement = statement.clone();
    let mut rewrite = OrderByAll { rewrote: false };
    for_each_mut(&mut statement, &mut rewrite);
    rewrite.rewrote.then_some(statement)
}

/// Rewrites `ORDER BY ALL` into positions where the `SELECT` list's width is
/// known.
struct OrderByAll {
    rewrote: bool,
}

impl VisitorMut for OrderByAll {
    type Break = ();

    fn pre_visit_query(&mut self, query: &mut Query) -> ControlFlow<()> {
        let Some(order_by) = &mut query.order_by else {
            return ControlFlow::Continue(());
        };
        let OrderByKind::Expressions(exprs) = &mut order_by.kind else {
            return ControlFlow::Continue(());
        };
        let ([only], Some(width)) = (exprs.as_mut_slice(), select_width(&query.body)) else {
            return ControlFlow::Continue(());
        };
        if !is_all(&only.expr) {
            return ControlFlow::Continue(());
        }
        let template = only.clone();
        *exprs = (1..=width)
            .map(|n| {
                let mut e = template.clone();
                e.expr = Expr::value(Value::Number(n.to_string(), false));
                e
            })
            .collect();
        self.rewrote = true;
        ControlFlow::Continue(())
    }
}

/// Whether `expr` is the unquoted name `all`.
fn is_all(expr: &Expr) -> bool {
    matches!(expr, Expr::Identifier(i) if i.quote_style.is_none() && i.value.eq_ignore_ascii_case("all"))
}

/// How many columns a `SELECT` returns, when its list names each (no `*`).
fn select_width(body: &SetExpr) -> Option<usize> {
    match body {
        SetExpr::Select(select) => {
            let Select { projection, .. } = select.as_ref();
            projection
                .iter()
                .all(|item| {
                    matches!(
                        item,
                        SelectItem::UnnamedExpr(_) | SelectItem::ExprWithAlias { .. }
                    )
                })
                .then_some(projection.len())
        }
        SetExpr::Query(query) => select_width(&query.body),
        SetExpr::SetOperation { left, .. } => select_width(left),
        _ => None,
    }
}

/// `err`, or a message that says what to write instead when it is one of the
/// errors the module docs list.
pub(crate) fn explain(
    ctx: &SessionContext,
    statement: &DFStatement,
    err: DataFusionError,
) -> DataFusionError {
    let message = ursa_engine::user_message(&err);
    let hint = duckdb_function(&message)
        .or_else(|| scalar_graph_call(statement, &message))
        .or_else(|| duckpgq_path_call(&message))
        .or_else(|| graph_as_table(ctx, statement, &message))
        .or_else(|| graph_function_as_column(ctx, &err))
        .or_else(|| unquoted_file(statement, &message))
        .or_else(|| close_table(ctx, &message))
        .or_else(|| close_table_function(ctx, &message))
        .or_else(|| unknown_setting(statement, &message))
        .or_else(|| order_by_all(statement, &err));
    match hint {
        // DataFusion's diagnostic stays, so the error still says where in
        // the statement it is (`span::locate`).
        Some(hint) => match err.diagnostic() {
            Some(diagnostic) => DataFusionError::Plan(hint).with_diagnostic(diagnostic.clone()),
            None => DataFusionError::Plan(hint),
        },
        None => err,
    }
}

/// Whether `name` is a graph function: a name `ursa_functions()` lists, or
/// `ursa_functions` itself.
fn is_graph_function(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name == functions::URSA_FUNCTIONS
        || functions::names().any(|n| n == name)
        || functions::duckpgq(&name).is_some()
}

/// `SELECT iterativelength(…)`: one of DuckPGQ's scalar path functions.
fn duckpgq_path_call(message: &str) -> Option<String> {
    let rest = message.strip_prefix(matched::INVALID_FUNCTION)?;
    functions::duckpgq_path_function(&rest[..rest.find('\'')?])
}

/// `SELECT pagerank(g)`: "pagerank is a table function: SELECT * FROM
/// pagerank(g)".
fn scalar_graph_call(statement: &DFStatement, message: &str) -> Option<String> {
    let rest = message.strip_prefix(matched::INVALID_FUNCTION)?;
    let name = &rest[..rest.find('\'')?];
    if !is_graph_function(name) {
        return None;
    }
    struct Calls<'a>(&'a str);
    impl Visitor for Calls<'_> {
        type Break = String;
        fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<String> {
            match expr {
                Expr::Function(f)
                    if f.name
                        .0
                        .last()
                        .and_then(|p| p.as_ident())
                        .is_some_and(|i| i.value.eq_ignore_ascii_case(self.0)) =>
                {
                    ControlFlow::Break(f.to_string())
                }
                _ => ControlFlow::Continue(()),
            }
        }
    }
    let call = for_each(statement, &mut Calls(name)).unwrap_or_else(|| format!("{name}(…)"));
    Some(format!(
        "{name} is a table function, not a scalar one: call it in FROM, as in SELECT * FROM \
         {call}"
    ))
}

/// The column DataFusion did not find, and the columns it had, if `err` is
/// that error.
fn field_not_found(err: &DataFusionError) -> Option<(&Column, &[Column])> {
    match err {
        DataFusionError::SchemaError(e, _) => match e.as_ref() {
            SchemaError::FieldNotFound {
                field,
                valid_fields,
            } => Some((field.as_ref(), valid_fields.as_slice())),
            _ => None,
        },
        DataFusionError::Context(_, inner) | DataFusionError::Diagnostic(_, inner) => {
            field_not_found(inner)
        }
        DataFusionError::Shared(inner) => field_not_found(inner),
        _ => None,
    }
}

/// `SELECT id, pagerank FROM g.nodes` (#300): pagerank is a function of the
/// graph, not a column; join its rows on `id`. On a vertex table of a graph
/// (`FROM Student`), the call names the pair, as DuckPGQ's does.
fn graph_function_as_column(ctx: &SessionContext, err: &DataFusionError) -> Option<String> {
    let (field, valid) = field_not_found(err)?;
    if !is_graph_function(&field.name) {
        return None;
    }
    // The graph whose nodes or edges table the query reads.
    let graph = valid.iter().find_map(|c| {
        let relation = c.relation.as_ref()?;
        matches!(relation.table(), "nodes" | "edges")
            .then(|| relation.schema())
            .flatten()
    });
    let name = &field.name;
    let (graph, from) = match graph {
        Some(g) => (g.to_string(), format!("{g}.nodes")),
        None => valid
            .iter()
            .find_map(|c| vertex_table_pair(ctx, c.relation.as_ref()?.table()))
            .unwrap_or_else(|| ("g".to_string(), "t".to_string())),
    };
    Some(format!(
        "{}\n{name} is a graph function, not a column: join its rows on id, as in SELECT * FROM \
         {from} JOIN {name}({graph}) USING (id)",
        ursa_engine::user_message(err)
    ))
}

/// `FROM g`, where `g` is a graph (#300): a graph is not a table. And `FROM
/// g.nodes` (or `g.edges`) on a graph of several element tables, which has
/// no implied pair and so no such tables.
fn graph_as_table(ctx: &SessionContext, statement: &DFStatement, message: &str) -> Option<String> {
    if !(message.starts_with(matched::TABLE_NOT_FOUND_START)
        && message.ends_with(matched::TABLE_NOT_FOUND_END))
    {
        return None;
    }
    let registry = ursa_engine::graph::registry_of(ctx);
    struct Graphs<'a>(&'a ursa_engine::graph::GraphRegistry);
    impl Visitor for Graphs<'_> {
        type Break = (
            std::sync::Arc<ursa_engine::graph::PropertyGraph>,
            Option<String>,
        );
        fn pre_visit_relation(&mut self, relation: &ObjectName) -> ControlFlow<Self::Break> {
            let parts: Option<Vec<String>> = relation
                .0
                .iter()
                .map(|p| {
                    p.as_ident().map(|i| match i.quote_style {
                        Some(_) => i.value.clone(),
                        None => i.value.to_lowercase(),
                    })
                })
                .collect();
            let found = match parts.as_deref() {
                Some([graph]) => self.0.get(graph).map(|g| (g, None)),
                Some([graph, table]) if table == "nodes" || table == "edges" => {
                    self.0.get(graph).map(|g| (g, Some(table.clone())))
                }
                _ => None,
            };
            match found {
                Some(found) => ControlFlow::Break(found),
                None => ControlFlow::Continue(()),
            }
        }
    }
    let (graph, table) = for_each(statement, &mut Graphs(&registry))?;
    let g = &graph.name;
    let one_pair = graph.default_pair().is_some();
    let element_tables = || {
        let vertices: Vec<&str> = graph
            .vertex_tables
            .iter()
            .map(|v| v.name.as_str())
            .collect();
        let edges: Vec<&str> = graph.edge_tables.iter().map(|e| e.name.as_str()).collect();
        format!(
            "its vertex tables are {} and its edge tables {}",
            vertices.join(", "),
            edges.join(", ")
        )
    };
    let pattern = format!("GRAPH_TABLE ({g} MATCH (a)-[e]->(b) COLUMNS (a.id, b.id))");
    match (table, one_pair) {
        (None, true) => Some(format!(
            "{message}; '{g}' is a graph, not a table: read its nodes or edges with FROM \
             {g}.nodes or FROM {g}.edges, match a pattern with SELECT * FROM {pattern}, or call \
             a graph function, as in SELECT * FROM pagerank({g})"
        )),
        (None, false) => Some(format!(
            "{message}; '{g}' is a graph, not a table: {}. Read one of them by its own name, \
             match a pattern with SELECT * FROM {pattern}, or call a graph function on a \
             vertex table and an edge table, as in SELECT * FROM pagerank({g}, <vertex table>, \
             <edge table>)",
            element_tables()
        )),
        (Some(table), false) => Some(format!(
            "{message}; graph '{g}' has several element tables, so it has no {g}.{table}: {}. \
             Read one of them by its own name, or match a pattern with SELECT * FROM {pattern}",
            element_tables()
        )),
        (Some(_), true) => None,
    }
}

/// For `table`, a vertex table of a defined graph: the arguments of a call
/// on it (`pg, student, know`, with an edge table between its rows), and
/// the table.
fn vertex_table_pair(ctx: &SessionContext, table: &str) -> Option<(String, String)> {
    let registry = ursa_engine::graph::registry_of(ctx);
    registry.names().into_iter().find_map(|name| {
        let graph = registry.get(&name)?;
        let vertex = graph
            .vertex_tables
            .iter()
            .find(|v| v.table.table() == table || v.name == table)?;
        let edge = graph
            .edge_tables
            .iter()
            .find(|e| graph.pair(Some(&vertex.name), Some(&e.name)).is_ok())?;
        Some((
            format!("{}, {}, {}", graph.name, vertex.name, edge.name),
            table.to_string(),
        ))
    })
}

/// The file extensions an unquoted `FROM edges.csv` is taken to name a
/// file by, besides a file of that name being there.
const FILE_EXTENSIONS: &[&str] = &[
    "csv", "tsv", "parquet", "json", "jsonl", "ndjson", "arrow", "avro", "gz", "zst", "bz2", "xz",
];

/// `FROM karate_edges.csv`, read as schema `karate_edges`, table `csv`:
/// quote the path.
fn unquoted_file(statement: &DFStatement, message: &str) -> Option<String> {
    if !(message.starts_with(matched::TABLE_NOT_FOUND_START)
        && message.ends_with(matched::TABLE_NOT_FOUND_END))
    {
        return None;
    }
    struct Files;
    impl Visitor for Files {
        type Break = String;
        fn pre_visit_relation(&mut self, relation: &ObjectName) -> ControlFlow<String> {
            match file_name(relation) {
                Some(path) => ControlFlow::Break(path),
                None => ControlFlow::Continue(()),
            }
        }
    }
    let path = match statement {
        DFStatement::CopyTo(copy) => match &copy.source {
            CopyToSource::Relation(name) => file_name(name),
            CopyToSource::Query(_) => None,
        },
        _ => None,
    }
    .or_else(|| for_each(statement, &mut Files))?;
    Some(format!(
        "{message}; to read the file {path}, quote its path: FROM '{path}'"
    ))
}

/// "table 'datafusion.public.karate_edgs' not found; did you mean
/// 'karate_edges'?": a table or view of the session's default schema whose
/// name is close (URSA-24).
fn close_table(ctx: &SessionContext, message: &str) -> Option<String> {
    let name = message
        .strip_prefix(matched::TABLE_NOT_FOUND_START)?
        .strip_suffix(matched::TABLE_NOT_FOUND_END)?;
    let last = name.rsplit('.').next()?.trim_matches('"');
    // A short name is close to too much: `t` is not a typo for `v`.
    if last.chars().count() < 4 {
        return None;
    }
    let state = ctx.state();
    let options = &state.config().options().catalog;
    let schema = ctx
        .catalog(&options.default_catalog)?
        .schema(&options.default_schema)?;
    let names = schema.table_names();
    let close = functions::did_you_mean(last, names.iter().map(String::as_str))?;
    Some(format!("{message}; did you mean '{close}'?"))
}

/// "table function 'generate_seris' not found; did you mean
/// 'generate_series'?" (URSA-24).
fn close_table_function(ctx: &SessionContext, message: &str) -> Option<String> {
    let name = message
        .strip_prefix(matched::TABLE_FUNCTION_NOT_FOUND_START)?
        .strip_suffix(matched::TABLE_FUNCTION_NOT_FOUND_END)?;
    if name.chars().count() < 4 {
        return None;
    }
    let mut names: Vec<String> = ctx.state().table_functions().keys().cloned().collect();
    names.extend(functions::names().map(str::to_string));
    let close = functions::did_you_mean(name, names.iter().map(String::as_str))?.to_string();
    Some(format!("{message}; did you mean '{close}'?"))
}

/// The path an unquoted name of two or more parts spells, if it looks like a
/// file: its last part is a file extension, or a file of that name exists.
fn file_name(name: &ObjectName) -> Option<String> {
    let parts: Vec<&Ident> = name.0.iter().map(|p| p.as_ident()).collect::<Option<_>>()?;
    if parts.len() < 2 || parts.iter().any(|i| i.quote_style.is_some()) {
        return None;
    }
    let path = parts
        .iter()
        .map(|i| i.value.as_str())
        .collect::<Vec<_>>()
        .join(".");
    let extension = parts.last()?.value.to_ascii_lowercase();
    (FILE_EXTENSIONS.contains(&extension.as_str()) || std::path::Path::new(&path).is_file())
        .then_some(path)
}

/// "Invalid function 'len'.": a DuckDB function DataFusion has under
/// another name, or a way to write it (URSA-24). It replaces DataFusion's
/// "Did you mean" for the name, which goes by spelling (`len` gets `ln`).
fn duckdb_function(message: &str) -> Option<String> {
    let name = message
        .strip_prefix(matched::INVALID_FUNCTION)?
        .split_once('\'')?
        .0;
    let instead = match name.to_ascii_lowercase().as_str() {
        "len" => "length (cardinality for a list)",
        "strlen" => "octet_length",
        "string_split" | "str_split" => "string_to_array",
        "regexp_matches" => "regexp_like",
        "list" => "array_agg",
        "argmax" | "max_by" => "arg_max",
        "argmin" | "min_by" => "arg_min",
        "first" => "first_value",
        "count_if" | "countif" => "count(*) FILTER (WHERE …)",
        "group_concat" => "string_agg",
        "prefix" => "starts_with",
        "suffix" => "ends_with",
        "lcase" => "lower",
        "ucase" => "upper",
        _ => return None,
    };
    Some(format!(
        "{}{name}'.\nhint: use {instead} instead",
        matched::INVALID_FUNCTION
    ))
}

/// `SET memory_limit = '1GB'`: Ursa's settings start with `ursa.` or
/// `datafusion.`.
fn unknown_setting(statement: &DFStatement, message: &str) -> Option<String> {
    if !message.contains(matched::UNKNOWN_SETTING) {
        return None;
    }
    let DFStatement::Statement(inner) = statement else {
        return None;
    };
    let SqlStatement::Set(Set::SingleAssignment { variable, .. }) = inner.as_ref() else {
        return None;
    };
    let name = variable.to_string();
    let duckdb = if name.eq_ignore_ascii_case("memory_limit") {
        "; DuckDB's memory_limit is datafusion.runtime.memory_limit, as in SET \
         datafusion.runtime.memory_limit = '1G'"
    } else {
        ""
    };
    Some(format!(
        "{name} is not a setting: Ursa's settings start with ursa. or datafusion., and SHOW ALL \
         lists them{duckdb}"
    ))
}

/// `SELECT * … ORDER BY ALL`, which [`retry`] cannot rewrite: name the
/// columns.
fn order_by_all(statement: &DFStatement, err: &DataFusionError) -> Option<String> {
    let (field, _) = field_not_found(err)?;
    if field.relation.is_some() || field.name != "all" {
        return None;
    }
    struct Finds;
    impl Visitor for Finds {
        type Break = ();
        fn pre_visit_query(&mut self, query: &Query) -> ControlFlow<()> {
            match query.order_by.as_ref().map(|o| &o.kind) {
                Some(OrderByKind::Expressions(exprs))
                    if exprs.len() == 1 && is_all(&exprs[0].expr) =>
                {
                    ControlFlow::Break(())
                }
                _ => ControlFlow::Continue(()),
            }
        }
    }
    for_each(statement, &mut Finds)?;
    Some(format!(
        "{}\nORDER BY ALL is supported only where the SELECT list names its columns; after \
         SELECT *, name the columns or their positions: ORDER BY 1, 2, …",
        ursa_engine::user_message(err)
    ))
}

/// Visit each sqlparser part of `statement` with `visitor`, giving the
/// first break.
fn for_each<V: Visitor>(statement: &DFStatement, visitor: &mut V) -> Option<V::Break> {
    let flow = match statement {
        DFStatement::Statement(s) => s.visit(visitor),
        DFStatement::CopyTo(copy) => match &copy.source {
            CopyToSource::Query(q) => q.visit(visitor),
            CopyToSource::Relation(_) => ControlFlow::Continue(()),
        },
        DFStatement::Explain(explain) => return for_each(&explain.statement, visitor),
        _ => ControlFlow::Continue(()),
    };
    match flow {
        ControlFlow::Break(b) => Some(b),
        ControlFlow::Continue(()) => None,
    }
}

/// [`for_each`], mutably.
pub(crate) fn for_each_mut<V: VisitorMut>(statement: &mut DFStatement, visitor: &mut V) {
    let _ = match statement {
        DFStatement::Statement(s) => s.visit(visitor),
        DFStatement::CopyTo(copy) => match &mut copy.source {
            CopyToSource::Query(q) => q.visit(visitor),
            CopyToSource::Relation(_) => ControlFlow::Continue(()),
        },
        DFStatement::Explain(explain) => {
            for_each_mut(&mut explain.statement, visitor);
            ControlFlow::Continue(())
        }
        _ => ControlFlow::Continue(()),
    };
}
