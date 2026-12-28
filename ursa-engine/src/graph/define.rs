//! Defining and dropping graphs: what `CREATE PROPERTY GRAPH` and
//! `DROP PROPERTY GRAPH` do once parsed.
//!
//! A definition is checked when it is created: its tables exist, element
//! names are unique, every vertex table has a key (written, or inferred from a
//! primary key or the edges' `REFERENCES`, as DuckPGQ does), the named columns
//! and properties exist, each edge table's endpoints have one node id type (an
//! integer of any width, or a string), and each vertex key's type is
//! compatible with the endpoints that refer to it. A table given as a file
//! path is opened then (see the [module docs](super)).
//!
//! The tables are read afresh by every query. [`check_ddl`] keeps them from
//! being dropped, or replaced by ones the definition no longer fits, by SQL
//! while a graph uses them.

use std::sync::Arc;

use datafusion::arrow::datatypes::{DataType, Schema, SchemaRef};
use datafusion::catalog::{CatalogProvider, TableProvider};
use datafusion::common::utils::datafusion_strsim::levenshtein;
use datafusion::common::Constraint;
use datafusion::common::{ResolvedTableReference, SchemaReference, TableReference};
use datafusion::error::{DataFusionError, Result};
use datafusion::execution::context::SessionState;
use datafusion::logical_expr::{DdlStatement, LogicalPlan};
use datafusion::prelude::SessionContext;

use super::composite::{self, written};
use super::schema::{graph_table, lookup_table, GraphSchema, EDGES, ID, NODES};
use super::{
    registry, EdgeTable, FileTable, GraphRegistry, Label, Properties, PropertyGraph, VertexTable,
};
use crate::database::check_available;
use crate::file_table::open_file_table;
use crate::paths::looks_like_location;

/// The schema DataFusion reserves for `information_schema` views.
const INFORMATION_SCHEMA: &str = "information_schema";

/// A graph as `CREATE PROPERTY GRAPH` wrote it, its identifiers normalized,
/// before [`create_graph`] resolves its vertex keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphSpec {
    pub name: String,
    pub vertex_tables: Vec<VertexSpec>,
    pub edge_tables: Vec<EdgeSpec>,
    /// Element names as written, case kept (`Person` for `person`), where
    /// they differ: DuckPGQ's `SUMMARIZE PROPERTY GRAPH` names its tables so.
    pub spellings: std::collections::BTreeMap<String, String>,
}

/// A vertex table as written: its `KEY` may be left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VertexSpec {
    pub name: String,
    pub table: TableReference,
    /// `KEY (a, b)`: its columns; empty when `KEY` was left out.
    pub key: Vec<String>,
    pub labels: Vec<Label>,
}

/// An edge table as written, with the key columns each `REFERENCES` names.
/// A `SOURCE KEY (x, y)` of several columns is `edge.source_columns`, in
/// the order written (`edge.source` is then not read); [`create_graph`]
/// puts them in the order of the key they refer to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdgeSpec {
    pub edge: EdgeTable,
    /// `SOURCE KEY (…) REFERENCES vertex (a, b)`: the columns; empty when
    /// none are named.
    pub source_column: Vec<String>,
    /// `DESTINATION KEY (…) REFERENCES vertex (a, b)`: the columns.
    pub destination_column: Vec<String>,
}

/// A graph of one edge table and at most one vertex table, as a spec: what
/// every graph was before #295, and what tests build.
impl From<super::GraphDef> for GraphSpec {
    fn from(def: super::GraphDef) -> Self {
        GraphSpec {
            name: def.name,
            vertex_tables: def
                .vertices
                .into_iter()
                .map(|v| VertexSpec {
                    name: v.name,
                    table: v.table,
                    key: match v.key_columns.is_empty() {
                        true => vec![v.key],
                        false => v.key_columns,
                    },
                    labels: v.labels,
                })
                .collect(),
            edge_tables: vec![EdgeSpec {
                edge: def.edges,
                source_column: Vec::new(),
                destination_column: Vec::new(),
            }],
            spellings: Default::default(),
        }
    }
}

/// Define `spec` in `ctx`, as `CREATE [OR REPLACE] PROPERTY GRAPH [IF NOT EXISTS]`
/// does. Follows DataFusion's `CREATE TABLE`: an existing graph is an error,
/// unless `or_replace` (replace it) or `if_not_exists` (keep it, do nothing).
pub async fn create_graph(
    ctx: &SessionContext,
    spec: impl Into<GraphSpec>,
    or_replace: bool,
    if_not_exists: bool,
) -> Result<()> {
    let spec = spec.into();
    if or_replace && if_not_exists {
        return plan_err("'IF NOT EXISTS' cannot coexist with 'REPLACE'");
    }
    let state = ctx.state();
    let graphs = registry(&state);
    let unavailable = graphs.unavailable(&spec.name);
    if let Some(why) = &unavailable {
        // The database's graph that could not be defined when it was opened
        // exists: it is kept, or replaced.
        if if_not_exists {
            return Ok(());
        }
        if !or_replace {
            return plan_err(format!(
                "graph '{}' already exists ({why}); replace it with CREATE OR REPLACE \
                 PROPERTY GRAPH",
                spec.name
            ));
        }
    }
    if graphs.get(&spec.name).is_some() {
        if if_not_exists {
            return Ok(());
        }
        if !or_replace {
            return plan_err(format!("graph '{}' already exists", spec.name));
        }
    } else if unavailable.is_none()
        && (spec.name == INFORMATION_SCHEMA
            || default_catalog(&state)?.schema(&spec.name).is_some())
    {
        return plan_err(format!(
            "cannot name a graph '{}': a schema of that name already exists, and a graph's \
             name is the name of the schema holding its nodes and edges tables",
            spec.name
        ));
    }
    check_element_names(&spec)?;

    let mut files = Vec::new();
    let mut vertex_providers = Vec::new();
    for v in &spec.vertex_tables {
        vertex_providers.push(open_table(&state, &v.table, &mut files).await?);
    }
    let mut edge_schemas = Vec::new();
    for e in &spec.edge_tables {
        edge_schemas.push(
            open_table(&state, &e.edge.table, &mut files)
                .await?
                .schema(),
        );
    }
    let def = resolve_keys(&spec, &vertex_providers)?;
    let mut schemas: Vec<(TableReference, SchemaRef)> = Vec::new();
    // Each table as the graph reads it: with the columns derived from its
    // keys of several columns.
    for (v, provider) in def.vertex_tables.iter().zip(&vertex_providers) {
        let schema = composite::keyed_schema(&def, &v.table, provider.schema())?;
        schemas.push((v.table.clone(), schema));
    }
    for (e, schema) in def.edge_tables.iter().zip(edge_schemas) {
        let schema = composite::keyed_schema(&def, &e.table, schema)?;
        schemas.push((e.table.clone(), schema));
    }
    validate(&def, &|t| {
        schemas
            .iter()
            .find(|(table, _)| table == t)
            .map(|(_, s)| Arc::clone(s))
            .expect("every table of the graph was opened")
    })?;

    let name = def.name.clone();
    let has_tables = def.default_pair().is_some();
    graphs.put_with_files(def, files);
    graphs.clear_unavailable(&name);
    let catalog = default_catalog_inner(&state)?;
    let schema = match catalog.schema(&name) {
        Some(schema) => schema,
        None => {
            let schema = Arc::new(GraphSchema::new(name.clone(), ctx.state_weak_ref()));
            catalog.register_schema(&name, Arc::clone(&schema) as _)?;
            schema
        }
    };
    // Plan both tables once, so their columns are known to listings even if a
    // table under the graph later disappears.
    if has_tables {
        for table in [NODES, EDGES] {
            schema.table(table).await?;
        }
    }
    Ok(())
}

/// Element names (an `AS` name, or else the table's name) are unique across
/// a graph's vertex and edge tables, as SQL/PGQ requires; `REFERENCES` names
/// a vertex table by its element name.
fn check_element_names(spec: &GraphSpec) -> Result<()> {
    let names: Vec<&str> = spec
        .vertex_tables
        .iter()
        .map(|v| v.name.as_str())
        .chain(spec.edge_tables.iter().map(|e| e.edge.name.as_str()))
        .collect();
    for (i, name) in names.iter().enumerate() {
        if names[..i].iter().any(|n| n.eq_ignore_ascii_case(name)) {
            return plan_err(format!(
                "graph '{}' has two element tables named '{name}'; give one a different name \
                 with AS",
                spec.name
            ));
        }
    }
    for e in &spec.edge_tables {
        for (side, key, vertex, column) in endpoints(e) {
            let Some(vertex) = vertex else {
                continue;
            };
            if spec.vertex_tables.iter().any(|v| &v.name == vertex) {
                continue;
            }
            // `REFERENCES v (column)`, or `REFERENCES v` when the column is
            // left out.
            let referenced = match column {
                [] => vertex.to_string(),
                columns => format!("{vertex} ({})", written(columns)),
            };
            return plan_err(match spec.vertex_tables.as_slice() {
                [] => format!(
                    "{side} KEY ({key}) REFERENCES {vertex}, but the graph has no VERTEX \
                     TABLES; add VERTEX TABLES ({vertex} KEY ({})) or drop the \
                     REFERENCES clause",
                    match column {
                        [] => "…".to_string(),
                        columns => written(columns),
                    }
                ),
                [only] => format!(
                    "{side} KEY ({key}) REFERENCES {referenced}, but the vertex table is \
                     {} KEY ({}); REFERENCES must name the vertex table and its key",
                    only.table,
                    match only.key.as_slice() {
                        [] => "…".to_string(),
                        columns => written(columns),
                    }
                ),
                several => {
                    let names: Vec<&str> = several.iter().map(|v| v.name.as_str()).collect();
                    format!(
                        "{side} KEY ({key}) of edge table '{}' REFERENCES {vertex}, which is not \
                         a vertex table of the graph; its vertex tables are {}",
                        e.edge.name,
                        names.join(", ")
                    )
                }
            });
        }
        if spec.vertex_tables.len() > 1
            && (e.edge.source_vertex.is_none() || e.edge.destination_vertex.is_none())
        {
            let side = if e.edge.source_vertex.is_none() {
                "SOURCE"
            } else {
                "DESTINATION"
            };
            return plan_err(format!(
                "the {side} of edge table '{}' needs REFERENCES: graph '{}' has several vertex \
                 tables, so say which one it refers to",
                e.edge.name, spec.name
            ));
        }
    }
    Ok(())
}

/// The graph with every vertex key resolved: `KEY (column)` as written, else
/// the table's primary key, else the columns the edges' `REFERENCES` name (as
/// DuckPGQ infers it). A `REFERENCES` list must be the key. A key of several
/// columns becomes the column the graph derives from them (see
/// [`super::composite`]), an edge's in the order of the key it refers to.
fn resolve_keys(spec: &GraphSpec, providers: &[Arc<dyn TableProvider>]) -> Result<PropertyGraph> {
    let mut vertex_tables = Vec::new();
    for (v, provider) in spec.vertex_tables.iter().zip(providers) {
        // (side, endpoint columns, referenced columns) of each endpoint that
        // REFERENCES this vertex table.
        let referenced: Vec<(&str, String, &[String])> = spec
            .edge_tables
            .iter()
            .flat_map(endpoints)
            .filter_map(|(side, key, vertex, columns)| match vertex {
                Some(vertex) if vertex == &v.name && !columns.is_empty() => {
                    Some((side, key, columns))
                }
                _ => None,
            })
            .collect();
        let key: Vec<String> = if !v.key.is_empty() {
            v.key.clone()
        } else if let Some(key) = primary_key(provider.as_ref()) {
            key
        } else if let Some((_, _, columns)) = referenced.first() {
            columns.to_vec()
        } else {
            // `REFERENCES v` without a column names v's key, which must
            // then be known some other way.
            let bare =
                spec.edge_tables
                    .iter()
                    .flat_map(endpoints)
                    .find(|(_, _, vertex, columns)| {
                        vertex.is_some_and(|x| x == &v.name) && columns.is_empty()
                    });
            if let Some((side, endpoint, _, _)) = bare {
                return plan_err(format!(
                    "{side} KEY ({endpoint}) REFERENCES {} names no column, so it \
                     references the vertex table's key, and vertex table '{}' has \
                     none declared: write KEY (column) on the vertex table, declare \
                     a primary key, or name the column, as REFERENCES {} (column)",
                    v.name, v.name, v.name
                ));
            }
            return plan_err(format!(
                "vertex table '{}' needs a key: write KEY (column), declare a \
                 primary key, or have an edge table REFERENCES it",
                v.name
            ));
        };
        if let Some(repeated) = repeated(&key) {
            return plan_err(format!(
                "KEY ({}) of vertex table '{}' names the column '{repeated}' twice",
                written(&key),
                v.name
            ));
        }
        // A REFERENCES list is the key, in any order.
        let same = |columns: &[String]| {
            columns.len() == key.len() && key.iter().all(|k| columns.contains(k))
        };
        if let Some((side, endpoint, columns)) = referenced.iter().find(|(_, _, c)| !same(c)) {
            return plan_err(format!(
                "{side} KEY ({endpoint}) REFERENCES {} ({}), but the vertex table is {} \
                 KEY ({}); REFERENCES must name the vertex table and its key",
                v.name,
                written(columns),
                v.table,
                written(&key)
            ));
        }
        let (key, key_columns) = one_column(key);
        vertex_tables.push(VertexTable {
            name: v.name.clone(),
            table: v.table.clone(),
            key,
            key_columns,
            labels: v.labels.clone(),
        });
    }
    let mut edge_tables = Vec::new();
    for e in &spec.edge_tables {
        let mut edge = e.edge.clone();
        let mut ends = Vec::new();
        for (side, _, vertex, referenced) in endpoints(e) {
            let columns = match side {
                "SOURCE" => as_written(&e.edge.source, &e.edge.source_columns),
                _ => as_written(&e.edge.destination, &e.edge.destination_columns),
            };
            if let Some(repeated) = repeated(&columns) {
                return plan_err(format!(
                    "{side} KEY ({}) of edge table '{}' names the column '{repeated}' twice",
                    written(&columns),
                    e.edge.name
                ));
            }
            let vertex = vertex.and_then(|name| vertex_tables.iter().find(|v| &v.name == name));
            let columns = match vertex {
                None => columns,
                Some(v) => {
                    let key = as_written(&v.key, &v.key_columns);
                    if columns.len() != key.len() {
                        return plan_err(format!(
                            "{side} KEY ({}) of edge table '{}' has {} column{}, but the key \
                             of vertex table '{}' has {} ({}); it needs one column for each \
                             column of that key",
                            written(&columns),
                            e.edge.name,
                            columns.len(),
                            if columns.len() == 1 { "" } else { "s" },
                            v.name,
                            key.len(),
                            written(&key)
                        ));
                    }
                    // `REFERENCES v (b, a)` pairs the endpoint's columns
                    // with the key's as they are listed; without a list, in
                    // the key's order.
                    match referenced {
                        [] => columns,
                        referenced => key
                            .iter()
                            .map(|k| {
                                let at = referenced
                                    .iter()
                                    .position(|r| r == k)
                                    .expect("a REFERENCES list is the key (checked above)");
                                columns[at].clone()
                            })
                            .collect(),
                    }
                }
            };
            ends.push(one_column(columns));
        }
        let (destination, destination_columns) = ends.pop().expect("two ends");
        let (source, source_columns) = ends.pop().expect("two ends");
        if edge.source_vertex.is_none()
            && edge.destination_vertex.is_none()
            && source_columns.len() != destination_columns.len()
        {
            return plan_err(format!(
                "SOURCE KEY ({}) and DESTINATION KEY ({}) of edge table '{}' must have the same number \
                 of columns: both name a node",
                as_written(&source, &source_columns).join(", "),
                as_written(&destination, &destination_columns).join(", "),
                e.edge.name
            ));
        }
        edge.source = source;
        edge.source_columns = source_columns;
        edge.destination = destination;
        edge.destination_columns = destination_columns;
        edge_tables.push(edge);
    }
    Ok(PropertyGraph {
        name: spec.name.clone(),
        vertex_tables,
        edge_tables,
        spellings: spec.spellings.clone(),
    })
}

/// A key's columns: the list when it has several, else its one column.
fn as_written(column: &str, columns: &[String]) -> Vec<String> {
    match columns.is_empty() {
        true => vec![column.to_string()],
        false => columns.to_vec(),
    }
}

/// A key as the graph keeps it: its one column, or for several the column
/// derived from them, and the list.
fn one_column(mut columns: Vec<String>) -> (String, Vec<String>) {
    match columns.len() {
        1 => (columns.remove(0), Vec::new()),
        _ => (super::composite::column_name(&columns), columns),
    }
}

/// A column `columns` names twice, if any.
fn repeated(columns: &[String]) -> Option<&String> {
    columns
        .iter()
        .enumerate()
        .find(|(i, c)| columns[..*i].contains(c))
        .map(|(_, c)| c)
}

/// An edge table's two endpoints: (side, columns as written, referenced
/// vertex, referenced columns).
fn endpoints(e: &EdgeSpec) -> [(&'static str, String, Option<&String>, &[String]); 2] {
    [
        (
            "SOURCE",
            e.edge.source_written(),
            e.edge.source_vertex.as_ref(),
            e.source_column.as_slice(),
        ),
        (
            "DESTINATION",
            e.edge.destination_written(),
            e.edge.destination_vertex.as_ref(),
            e.destination_column.as_slice(),
        ),
    ]
}

/// The table's declared primary key, if it has one: its columns.
fn primary_key(provider: &dyn TableProvider) -> Option<Vec<String>> {
    let schema = provider.schema();
    provider.constraints()?.iter().find_map(|c| match c {
        Constraint::PrimaryKey(columns) if !columns.is_empty() => Some(
            columns
                .iter()
                .map(|i| schema.field(*i).name().clone())
                .collect(),
        ),
        _ => None,
    })
}

/// The table `table` names: a table or view in the session, or else, when it
/// looks like a file path or URL, that file opened as a listing table (added
/// to `files`).
async fn open_table(
    state: &SessionState,
    table: &TableReference,
    files: &mut Vec<FileTable>,
) -> Result<Arc<dyn TableProvider>> {
    if let Some(provider) = session_table(state, table).await? {
        return Ok(provider);
    }
    if let TableReference::Bare { table: location } = table {
        if looks_like_location(location) {
            let provider = open_file_table(state, location).await?;
            files.push(FileTable {
                table: table.clone(),
                provider: Arc::clone(&provider),
            });
            return Ok(provider);
        }
    }
    find_table(state, table).await
}

/// The table or view `table` names in the session's catalogs, not opening
/// files.
async fn session_table(
    state: &SessionState,
    table: &TableReference,
) -> Result<Option<Arc<dyn TableProvider>>> {
    let Some(catalogs) = registry(state).catalogs().cloned() else {
        return lookup_table(state, table).await;
    };
    let resolved = resolve(state, table);
    let provider = match catalogs
        .catalog(&resolved.catalog)
        .and_then(|c| c.schema(&resolved.schema))
    {
        Some(schema) => schema.table(&resolved.table).await?,
        None => None,
    };
    if let Some(provider) = &provider {
        check_available(provider.as_ref())?;
    }
    Ok(provider)
}

/// The error for a graph that does not exist, with a suggestion.
pub fn unknown_graph(name: &str, graphs: &GraphRegistry) -> DataFusionError {
    if let Some(why) = graphs.unavailable(name) {
        return DataFusionError::Plan(why);
    }
    let names = graphs.names();
    let hint = match closest_name(name, names.iter().map(String::as_str)) {
        Some(s) => format!("; did you mean '{s}'?"),
        None if names.is_empty() => {
            "; no graphs are defined (define one with CREATE PROPERTY GRAPH)".to_string()
        }
        None => format!(". The graphs are: {}", names.join(", ")),
    };
    DataFusionError::Plan(format!("graph '{name}' does not exist{hint}"))
}

/// Refuse a DDL statement, planned as `plan`, that would break a graph:
///
/// - `DROP TABLE` or `DROP VIEW` of a table a graph uses;
/// - `DROP SCHEMA` of a graph's schema, or of a schema holding a table a graph
///   uses;
/// - `CREATE OR REPLACE` of a table a graph uses, by one whose columns the
///   graph's definition no longer fits (see [`check_replace`]).
///
/// Every other plan passes.
pub async fn check_ddl(state: &SessionState, plan: &LogicalPlan) -> Result<()> {
    let LogicalPlan::Ddl(ddl) = plan else {
        return Ok(());
    };
    match ddl {
        DdlStatement::DropTable(drop) => check_drop(state, "table", &drop.name),
        DdlStatement::DropView(drop) => check_drop(state, "view", &drop.name),
        DdlStatement::DropCatalogSchema(drop) => check_drop_schema(state, &drop.name),
        DdlStatement::CreateView(create) if create.or_replace => {
            let schema = create.input.schema().as_arrow();
            check_replace(state, "view", &create.name, Some(schema)).await
        }
        DdlStatement::CreateMemoryTable(create) if create.or_replace => {
            let schema = create.input.schema().as_arrow();
            check_replace(state, "table", &create.name, Some(schema)).await
        }
        DdlStatement::CreateExternalTable(create) if create.or_replace => {
            // An empty schema is inferred from the files when the statement
            // runs, so it cannot be checked here.
            let schema = create.schema.as_arrow();
            let known = (!schema.fields().is_empty()).then_some(schema);
            check_replace(state, "table", &create.name, known).await
        }
        _ => Ok(()),
    }
}

/// Refuse to drop `table` (a `kind`: "table" or "view") while a graph uses it.
pub fn check_drop(state: &SessionState, kind: &str, table: &TableReference) -> Result<()> {
    let dropped = resolve(state, table);
    let users = graphs_using(state, |t| t == &dropped);
    if users.is_empty() {
        return Ok(());
    }
    plan_err(format!(
        "cannot drop {kind} '{table}': {}; drop {} first",
        used_by(&users),
        drop_statements(&users)
    ))
}

/// Refuse to drop the schema `schema` while it is a graph's, or holds a table
/// a graph uses.
pub fn check_drop_schema(state: &SessionState, schema: &SchemaReference) -> Result<()> {
    let options = &state.config_options().catalog;
    let (catalog, name) = match schema {
        SchemaReference::Bare { schema } => (options.default_catalog.as_str(), schema.as_ref()),
        SchemaReference::Full { schema, catalog } => (catalog.as_ref(), schema.as_ref()),
    };
    if catalog == options.default_catalog && registry(state).get(name).is_some() {
        return plan_err(format!(
            "cannot drop schema '{name}': it holds the tables of graph '{name}'; drop the \
             graph with DROP PROPERTY GRAPH {name}"
        ));
    }
    let users = graphs_using(state, |t| {
        t.catalog.as_ref() == catalog && t.schema.as_ref() == name
    });
    if users.is_empty() {
        return Ok(());
    }
    plan_err(format!(
        "cannot drop schema '{name}': {} a table in it; drop {} first",
        if users.len() == 1 {
            format!("graph '{}' uses", users[0].name)
        } else {
            used_by(&users).replace(" use it", " use")
        },
        drop_statements(&users)
    ))
}

/// Refuse to replace `table` (a `kind`) by one with the columns `schema`
/// while a graph uses it and its definition does not fit those columns.
/// `None`: the new columns are not known yet, so the replacement is refused
/// whenever a graph uses the table.
pub async fn check_replace(
    state: &SessionState,
    kind: &str,
    table: &TableReference,
    schema: Option<&Schema>,
) -> Result<()> {
    let replaced = resolve(state, table);
    let users = graphs_using(state, |t| t == &replaced);
    if users.is_empty() {
        return Ok(());
    }
    let Some(schema) = schema else {
        return plan_err(format!(
            "cannot replace {kind} '{table}' by one whose columns are not known yet: {}; \
             drop {} first",
            used_by(&users),
            drop_statements(&users)
        ));
    };
    let graphs = registry(state);
    for def in &users {
        let mut schemas: Vec<(TableReference, SchemaRef)> = Vec::new();
        // The replaced table as the graph would read it: a key of several
        // columns that it no longer has does not fit either.
        let mut unfit = None;
        for t in def.tables() {
            let schema =
                if graphs.file_table(&def.name, t).is_none() && resolve(state, t) == replaced {
                    match composite::keyed_schema(def, t, Arc::new(schema.clone())) {
                        Ok(schema) => schema,
                        Err(e) => {
                            unfit = Some(e);
                            break;
                        }
                    }
                } else {
                    graph_table(state, &def.name, t).await?.schema()
                };
            schemas.push((t.clone(), schema));
        }
        let schema_of = |t: &TableReference| {
            schemas
                .iter()
                .find(|(table, _)| table == t)
                .map(|(_, s)| Arc::clone(s))
                .expect("every table of the graph was looked up")
        };
        let fits = match unfit {
            Some(e) => Err(e),
            None => validate(def, &schema_of),
        };
        if let Err(e) = fits {
            return plan_err(format!(
                "cannot replace {kind} '{table}': graph '{}' uses it, and the new {kind} does \
                 not fit its definition ({}). Keep the columns the graph uses, or drop \
                 property graph {} first",
                def.name,
                crate::user_message(&e),
                def.name
            ));
        }
    }
    Ok(())
}

/// The graphs with a session table (not a file path) for which `uses` holds.
fn graphs_using(
    state: &SessionState,
    uses: impl Fn(&ResolvedTableReference) -> bool,
) -> Vec<Arc<PropertyGraph>> {
    let graphs = registry(state);
    graphs
        .all()
        .into_iter()
        .filter(|def| {
            def.tables()
                .any(|t| graphs.file_table(&def.name, t).is_none() && uses(&resolve(state, t)))
        })
        .collect()
}

/// "graph 'g' uses it" or "graphs 'g', 'h' use it".
fn used_by(graphs: &[Arc<PropertyGraph>]) -> String {
    let names: Vec<String> = graphs.iter().map(|g| format!("'{}'", g.name)).collect();
    if names.len() == 1 {
        format!("graph {} uses it", names[0])
    } else {
        format!("graphs {} use it", names.join(", "))
    }
}

/// "property graph g" or "property graphs g, h".
fn drop_statements(graphs: &[Arc<PropertyGraph>]) -> String {
    let names: Vec<&str> = graphs.iter().map(|g| g.name.as_str()).collect();
    if names.len() == 1 {
        format!("property graph {}", names[0])
    } else {
        format!("property graphs {}", names.join(", "))
    }
}

/// `table` with the session's default catalog and schema filled in.
fn resolve(state: &SessionState, table: &TableReference) -> ResolvedTableReference {
    let options = &state.config_options().catalog;
    table
        .clone()
        .resolve(&options.default_catalog, &options.default_schema)
}

/// Drop the graph called `name` and its schema, as `DROP PROPERTY GRAPH
/// [IF EXISTS]` does.
pub fn drop_graph(ctx: &SessionContext, name: &str, if_exists: bool) -> Result<()> {
    let state = ctx.state();
    let graphs = registry(&state);
    let removed = graphs.remove(name).is_some();
    // An unavailable graph has a schema too (see `mark_unavailable`).
    let was_unavailable = graphs.clear_unavailable(name);
    if !removed && !was_unavailable {
        if if_exists {
            return Ok(());
        }
        return Err(unknown_graph(name, &graphs));
    }
    let catalog = default_catalog_inner(&state)?;
    if catalog
        .schema(name)
        .is_some_and(|schema| schema.is::<GraphSchema>())
    {
        catalog.deregister_schema(name, true)?;
    }
    Ok(())
}

/// Mark the database's graph called `name` unavailable: it could not be
/// defined when the database was opened, and `message` says why (#381).
/// Using it fails with `message` until it is dropped or replaced: its
/// functions, `GRAPH_TABLE`, `DESCRIBE GRAPH`, and its `edges` and `nodes`
/// tables, for which it gets its schema (#401). `definition`, its stored
/// definition if it could be read, is what `SHOW GRAPHS` lists for it.
pub fn mark_unavailable(
    ctx: &SessionContext,
    name: &str,
    message: impl Into<String>,
    definition: Option<GraphSpec>,
) {
    let state = ctx.state();
    registry(&state).mark_unavailable(name, message, definition);
    if let Ok(catalog) = default_catalog_inner(&state) {
        if catalog.schema(name).is_none() {
            let schema = Arc::new(GraphSchema::new(name.to_string(), ctx.state_weak_ref()));
            // A name already taken (by a schema) keeps its schema.
            let _ = catalog.register_schema(name, schema);
        }
    }
}

/// The closest of `candidates` to `name` by edit distance, if any is close
/// enough to be a likely typo: for "did you mean" suggestions.
pub fn closest_name<'a>(
    name: &str,
    candidates: impl IntoIterator<Item = &'a str>,
) -> Option<&'a str> {
    let limit = (name.chars().count() / 3).max(2);
    candidates
        .into_iter()
        .map(|c| (levenshtein(name, c), c))
        .filter(|(d, _)| *d <= limit)
        .min_by_key(|(d, c)| (*d, *c))
        .map(|(_, c)| c)
}

/// "; did you mean 'x'?" for the closest candidate, or nothing.
fn did_you_mean<'a>(name: &str, candidates: impl IntoIterator<Item = &'a str>) -> String {
    closest_name(name, candidates)
        .map(|c| format!("; did you mean '{c}'?"))
        .unwrap_or_default()
}

/// Check `def` against its tables' columns (`schema_of`): every named column
/// and property exists, each edge table's endpoints have one node id type,
/// and each vertex key is a node id type compatible with the endpoints that
/// refer to it.
fn validate(def: &PropertyGraph, schema_of: &dyn Fn(&TableReference) -> SchemaRef) -> Result<()> {
    // Edge tables first, then what is left of the vertex tables: the order a
    // one-pair graph's checks have always run in, so its errors are unchanged.
    check_composite_keys(def, schema_of)?;
    for e in &def.edge_tables {
        let edges = schema_of(&e.table);
        let table = &e.table;
        let source = column_type(&edges, table, &e.source, "SOURCE KEY")?;
        let destination = column_type(&edges, table, &e.destination, "DESTINATION KEY")?;
        // Two integer types, or two string types, are one id type: the index
        // widens integers to Int64 (#416), as DuckDB casts them. An edge
        // between two different vertex tables may mix them (DuckPGQ's
        // airline `ticket_flights`, from a text ticket to an integer
        // flight): each end has its vertex table's type, and an algorithm
        // over it reads both as strings.
        let families = (IdFamily::of(&source), IdFamily::of(&destination));
        let (from, to) = (def.endpoint_vertex(e, true), def.endpoint_vertex(e, false));
        let between_two = matches!((from, to), (Some(f), Some(t)) if f.name != t.name);
        let one_family = matches!(families, (Some(s), Some(d)) if s == d);
        if source != destination
            && !one_family
            && !(between_two && families.0.is_some() && families.1.is_some())
        {
            return plan_err(format!(
                "the source and destination columns of edge table '{table}' must both be \
                 integers or both be strings, but {} is {source} and {} is {destination} \
                 (they may differ only between two different vertex tables)",
                e.source_written(),
                e.destination_written()
            ));
        }
        let (Some(source_family), Some(destination_family)) = families else {
            return plan_err(format!(
                "the endpoints of edge table '{table}' ({} and {}) are {source}; node ids must \
                 be integers or strings",
                e.source_written(),
                e.destination_written()
            ));
        };
        for (v, family, endpoint_type) in [
            (from, source_family, &source),
            (to, destination_family, &destination),
        ] {
            let Some(v) = v else { continue };
            let key = column_type(&schema_of(&v.table), &v.table, &v.key, "KEY")?;
            match IdFamily::of(&key) {
                None => return not_an_id_type(v, &key),
                Some(f) if f != family => {
                    return plan_err(format!(
                        "the key of vertex table '{}' ({}) is {key}, but the endpoints of edge \
                         table '{table}' are {endpoint_type}; both must be integers or both strings",
                        v.table,
                        v.key_written()
                    ))
                }
                Some(_) => {}
            }
        }
        check_properties(&e.labels, &edges, table)?;
    }
    for v in &def.vertex_tables {
        let vertices = schema_of(&v.table);
        let key = column_type(&vertices, &v.table, &v.key, "KEY")?;
        if IdFamily::of(&key).is_none() {
            return not_an_id_type(v, &key);
        }
        // Of a key of several columns, `id` is the struct of them, and they
        // are not listed again beside it: one of them may be called `id`.
        if v.key != ID
            && !v.key_columns.iter().any(|c| c == ID)
            && vertices.field_with_name(ID).is_ok()
        {
            return plan_err(format!(
                "vertex table '{}' has a column named '{ID}' that is not its key ({}); \
                 {}.nodes names the key '{ID}', so rename that column (in a view) first",
                v.table,
                v.key_written(),
                def.name
            ));
        }
        check_properties(&v.labels, &vertices, &v.table)?;
    }
    Ok(())
}

fn not_an_id_type<T>(v: &VertexTable, key: &DataType) -> Result<T> {
    plan_err(format!(
        "the key of vertex table '{}' ({}) is {key}; node ids must be integers or strings",
        v.table,
        v.key_written()
    ))
}

/// Keys of several columns (see [`super::composite`]): every column is an
/// integer or a string, and an edge's columns are of the kind (integer or
/// string) of the key columns they refer to, since `1` and `'1'` are
/// different keys.
fn check_composite_keys(
    def: &PropertyGraph,
    schema_of: &dyn Fn(&TableReference) -> SchemaRef,
) -> Result<()> {
    let kinds = |table: &TableReference, columns: &[String], clause: &str| {
        let schema = schema_of(table);
        columns
            .iter()
            .map(|c| {
                let ty = column_type(&schema, table, c, clause)?;
                match composite::is_key_type(&ty) {
                    true => Ok((c.clone(), ty.is_integer(), ty)),
                    false => plan_err(format!(
                        "the column '{c}' of {clause} ({}) of table '{table}' is {ty}; a key \
                         column must be an integer or a string",
                        written(columns)
                    )),
                }
            })
            .collect::<Result<Vec<_>>>()
    };
    for v in &def.vertex_tables {
        kinds(&v.table, &v.key_columns, "KEY")?;
    }
    for e in &def.edge_tables {
        let source = kinds(&e.table, &e.source_columns, "SOURCE KEY")?;
        let destination = kinds(&e.table, &e.destination_columns, "DESTINATION KEY")?;
        let ends = [
            (&source, def.endpoint_vertex(e, true), "SOURCE KEY"),
            (
                &destination,
                def.endpoint_vertex(e, false),
                "DESTINATION KEY",
            ),
        ];
        for (end, vertex, clause) in ends {
            let Some(v) = vertex else { continue };
            let key = kinds(&v.table, &v.key_columns, "KEY")?;
            for ((column, integer, ty), (key_column, key_integer, key_ty)) in end.iter().zip(&key) {
                if integer != key_integer {
                    return plan_err(format!(
                        "the column '{column}' of {clause} of edge table '{}' is {ty}, but the \
                         key column '{key_column}' of vertex table '{}' it refers to is \
                         {key_ty}; both must be integers or both strings",
                        e.table, v.table
                    ));
                }
            }
        }
        if e.source_vertex.is_none() && e.destination_vertex.is_none() {
            for ((s, s_integer, s_ty), (d, d_integer, d_ty)) in source.iter().zip(&destination) {
                if s_integer != d_integer {
                    return plan_err(format!(
                        "the columns '{s}' ({s_ty}) and '{d}' ({d_ty}) of the source and \
                         destination keys of edge table '{}' must both be integers or both \
                         strings",
                        e.table
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Every column a label's properties name exists in the table.
fn check_properties(labels: &[Label], schema: &Schema, table: &TableReference) -> Result<()> {
    for label in labels {
        let columns: Vec<&String> = match &label.properties {
            Properties::AllColumns { except } => except.iter().collect(),
            Properties::Columns(columns) => columns.iter().map(|(c, _)| c).collect(),
            Properties::None => Vec::new(),
        };
        for column in columns {
            column_type(
                schema,
                table,
                column,
                &format!("label {} property", label.name),
            )?;
        }
    }
    Ok(())
}

/// Node ids are integers of any width, or strings.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum IdFamily {
    Integer,
    String,
}

impl IdFamily {
    fn of(data_type: &DataType) -> Option<Self> {
        match data_type {
            t if t.is_integer() => Some(Self::Integer),
            DataType::Utf8 | DataType::LargeUtf8 | DataType::Utf8View => Some(Self::String),
            DataType::Dictionary(_, value) => match Self::of(value) {
                Some(Self::String) => Some(Self::String),
                _ => None,
            },
            _ => None,
        }
    }
}

/// The table `table` names, or an error with a suggestion.
async fn find_table(
    state: &SessionState,
    table: &TableReference,
) -> Result<Arc<dyn TableProvider>> {
    match lookup_table(state, table).await? {
        Some(provider) => {
            check_available(provider.as_ref())?;
            Ok(provider)
        }
        None => {
            let names = table_names(state).await;
            plan_err(format!(
                "table '{table}' not found{}",
                did_you_mean(&table.to_string(), names.iter().map(String::as_str))
            ))
        }
    }
}

/// Every table in the session, named as a query in the default schema would
/// name it.
async fn table_names(state: &SessionState) -> Vec<String> {
    let options = &state.config_options().catalog;
    let catalogs = state.catalog_list();
    let mut names = Vec::new();
    for catalog_name in catalogs.catalog_names() {
        let Some(catalog) = catalogs.catalog(&catalog_name) else {
            continue;
        };
        for schema_name in catalog.schema_names() {
            if schema_name == INFORMATION_SCHEMA {
                continue;
            }
            let Some(schema) = catalog.schema(&schema_name) else {
                continue;
            };
            for table in schema.table_names() {
                let reference = if catalog_name != options.default_catalog {
                    TableReference::full(catalog_name.as_str(), schema_name.as_str(), table)
                } else if schema_name != options.default_schema {
                    TableReference::partial(schema_name.as_str(), table)
                } else {
                    TableReference::bare(table)
                };
                names.push(reference.to_string());
            }
        }
    }
    names
}

fn column_type(
    schema: &Schema,
    table: &TableReference,
    column: &str,
    clause: &str,
) -> Result<DataType> {
    match schema.field_with_name(column) {
        Ok(field) => Ok(field.data_type().clone()),
        Err(_) => {
            let columns: Vec<&str> = schema.fields().iter().map(|f| f.name().as_str()).collect();
            let hint = match closest_name(column, columns.iter().copied()) {
                Some(c) => format!("did you mean '{c}'?"),
                None => format!("its columns are {}", columns.join(", ")),
            };
            plan_err(format!(
                "{clause} column '{column}' not found in table '{table}'; {hint}"
            ))
        }
    }
}

/// The default catalog, as queries see it.
fn default_catalog(state: &SessionState) -> Result<Arc<dyn CatalogProvider>> {
    let name = &state.config_options().catalog.default_catalog;
    state
        .catalog_list()
        .catalog(name)
        .ok_or_else(|| DataFusionError::Plan(format!("the default catalog '{name}' is missing")))
}

/// The default catalog without the file-table wrapper (which cannot
/// deregister a schema), when the session was built by `new_session`.
fn default_catalog_inner(state: &SessionState) -> Result<Arc<dyn CatalogProvider>> {
    let name = &state.config_options().catalog.default_catalog;
    match registry(state).catalogs() {
        Some(catalogs) => catalogs.catalog(name).ok_or_else(|| {
            DataFusionError::Plan(format!("the default catalog '{name}' is missing"))
        }),
        None => default_catalog(state),
    }
}

fn plan_err<T>(message: impl Into<String>) -> Result<T> {
    Err(DataFusionError::Plan(message.into()))
}
