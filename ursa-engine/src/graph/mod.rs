//! Graphs in a session: their definitions and where they are kept.
//!
//! A graph is defined by `CREATE PROPERTY GRAPH` (SQL/PGQ) over tables or views
//! already in the session: one edge table with a source and a destination
//! column, and optionally one vertex table keyed by an id column. Without a
//! vertex table, the nodes are the endpoints of the edges.
//!
//! This module is the contract between the graph DDL (which creates and drops
//! [`GraphDef`]s) and everything that reads graphs: the `<graph>.nodes` and
//! `<graph>.edges` tables and the algorithm table functions. Definitions are
//! held per session in a [`GraphRegistry`], stored as a session config
//! extension so any code holding the session state can reach it.
//!
//! A definition names tables; it does not copy or pin their rows. Every query
//! plans the edge table afresh, so a graph over a view of a file sees the
//! file's current contents.
//!
//! An edge or vertex table may also be a file path or URL, as in `FROM`
//! (`EDGE TABLES ('edges.csv' SOURCE KEY (src) DESTINATION KEY (dst))`). It is
//! opened once, when the graph is created, as a listing table that the
//! registry keeps for that graph ([`GraphRegistry::file_table`]); it is not
//! registered under any name, so it never shows in a listing. Like a view over
//! the file, it fixes the file's columns at that point and reads the file's
//! current rows on every query.
//!
//! Tables a graph uses cannot be dropped, or replaced by ones the graph's
//! definition no longer fits, while the graph exists ([`check_drop`],
//! [`check_replace`]). If one disappears anyway (through the DataFusion API),
//! `<graph>.nodes` and `<graph>.edges` fail when queried, and session listings
//! keep working.
//!
//! Algorithms over a graph are table functions, `FROM pagerank(g)`, planned
//! as a [`GraphAlgorithmNode`] whose child is the edge table ([`functions`],
//! `relation`, `node`, `exec`), with the built index cached per session
//! ([`IndexCache`]).
//!
//! Traversals (`hop`, `shortest_path`, `random_walk`) are table functions
//! too, planned as a [`GraphTraversalNode`] over the same edge plan, with one
//! more child per node-id argument (a list, or a subquery that runs when the
//! node runs); see [`traversal`].

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock, RwLock};

use datafusion::catalog::{CatalogProviderList, TableProvider};
use datafusion::common::TableReference;
use datafusion::execution::context::SessionState;
use datafusion::prelude::{SessionConfig, SessionContext};

pub mod composite;
mod define;
mod describe;
mod edge_rows;
pub mod schema;

pub use define::{
    check_ddl, check_drop, check_drop_schema, check_replace, closest_name, create_graph,
    drop_graph, mark_unavailable, unknown_graph, EdgeSpec, GraphSpec, VertexSpec,
};
pub use describe::{describe_graph, show_graphs};
pub use schema::{edges_plan, edges_plan_from, nodes_plan, nodes_plan_from, GraphSchema};

pub mod apply;
mod apply_at_once;
mod catalog_table;
mod exclude;
mod exec;
mod factorized;
pub mod functions;
mod gather;
pub mod generator;
mod id_batches;
mod id_output;
mod in_order;
mod index;
mod kernels;
mod late_ids;
mod match_count;
mod node;
mod partition;
mod partition_split;
pub mod path_search;
pub mod pattern;
mod pattern_expand;
mod pattern_fuse;
mod planned;
mod predicates;
mod projection;
pub mod provenance;
mod relation;
mod result_cache;
mod schema_metadata;
mod session;
mod shared_search;
mod sides;
mod subgraph;
mod tie_order;
mod times;
pub mod traversal;
mod triangles;
mod vertex_keys;
mod vertex_rows;
pub mod view;
mod walk_count;

pub(crate) use apply::{holds_graph_node, GraphApplyNode};
pub use catalog_table::UrsaFunctions;
pub(crate) use exec::index_under;
pub use exec::{
    GraphAlgorithmExec, GraphPlanner, GraphTraversalExec, KeepEdgeOrder, UrsaQueryPlanner,
};
pub use index::{
    index_builds, index_loads, obey_result_cache_settings, result_cache_stats, BuildInfo,
    BuildSize, FileIdentity, GraphIndex, IndexCache, IndexHeld, ResultCacheStats, Weights,
};
pub use node::{GraphAlgorithmNode, GraphTraversalNode, Output};
pub(crate) use session::{
    apply_rule, collapse_held_rule, edge_order_rule, factorized_count_rule, id_output_rule,
    late_ids_rule, match_count_rule, pattern_fuse_rule, query_planner, register_functions,
    tie_order_rule, with_algorithms,
};
pub use sides::{Side, Sides, TwoTables};
pub(crate) use tie_order::{in_own_order, row_field};
pub use vertex_keys::vertex_key_counts;

/// One graph, as `CREATE PROPERTY GRAPH` defined it: its vertex and edge
/// tables (SQL/PGQ's element tables), with their keys resolved (#295).
///
/// `MATCH` spans every table. An algorithm runs on one vertex table and one
/// edge table, a [`GraphDef`], as in DuckPGQ: see [`PropertyGraph::pair`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PropertyGraph {
    /// The graph's name: also the name of the schema holding its `nodes` and
    /// `edges` tables (when it has one implied pair; see [`Self::pair`]).
    pub name: String,
    pub vertex_tables: Vec<VertexTable>,
    pub edge_tables: Vec<EdgeTable>,
    /// Element names as written, case kept (`Person` for `person`), where
    /// they differ: DuckPGQ's `SUMMARIZE PROPERTY GRAPH` names its tables so.
    pub spellings: std::collections::BTreeMap<String, String>,
}

impl PropertyGraph {
    /// The element table `name` as written.
    pub fn spelled<'a>(&'a self, name: &'a str) -> &'a str {
        self.spellings.get(name).map(String::as_str).unwrap_or(name)
    }
}

/// A graph as an algorithm sees it: one edge table, and the vertex table its
/// endpoints refer to, if any. A whole graph before #295; now one pair of a
/// [`PropertyGraph`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphDef {
    /// The graph's name.
    pub name: String,
    pub edges: EdgeTable,
    /// The vertex table, if the pair has one.
    pub vertices: Option<VertexTable>,
}

/// An edge table: each row is an edge from `source` to `destination`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdgeTable {
    /// Its element name: the `AS` name, or else the table's name.
    pub name: String,
    pub table: TableReference,
    /// `SOURCE KEY (column)`; for a key of several columns, the column the
    /// graph derives from them (see [`composite`]).
    pub source: String,
    /// `DESTINATION KEY (column)`, as `source`.
    pub destination: String,
    /// `SOURCE KEY (x, y)`: its columns, in the order of the key they
    /// refer to; empty for a key of one column.
    pub source_columns: Vec<String>,
    /// `DESTINATION KEY (x, y)`, as `source_columns`.
    pub destination_columns: Vec<String>,
    /// The vertex table (element name) `SOURCE … REFERENCES`, if any.
    pub source_vertex: Option<String>,
    /// The vertex table (element name) `DESTINATION … REFERENCES`, if any.
    pub destination_vertex: Option<String>,
    pub labels: Vec<Label>,
}

/// A vertex table: each row is a node, keyed by `key`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VertexTable {
    /// Its element name: the `AS` name, or else the table's name.
    pub name: String,
    pub table: TableReference,
    /// `KEY (column)`, or the key inferred when `KEY` was left out; for a
    /// key of several columns, the column the graph derives from them (see
    /// [`composite`]).
    pub key: String,
    /// `KEY (a, b)`: its columns; empty for a key of one column.
    pub key_columns: Vec<String>,
    pub labels: Vec<Label>,
}

/// A label of an element table, and the properties it exposes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Label {
    pub name: String,
    pub properties: Properties,
}

/// The properties a label exposes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Properties {
    /// Every column but `except`: no properties clause, or `PROPERTIES ARE
    /// ALL COLUMNS [EXCEPT (…)]`.
    AllColumns { except: Vec<String> },
    /// `PROPERTIES (column [AS name], …)`: (column, property name) pairs.
    Columns(Vec<(String, String)>),
    /// `NO PROPERTIES`.
    None,
}

impl Label {
    /// The default label of an element table: its name, with every column.
    pub fn default_for(element: &str) -> Self {
        Label {
            name: element.to_string(),
            properties: Properties::AllColumns { except: Vec::new() },
        }
    }
}

/// An element table's labels, or its default label when none were written.
fn labels_or_default<'a>(labels: &'a [Label], name: &str) -> std::borrow::Cow<'a, [Label]> {
    if labels.is_empty() {
        std::borrow::Cow::Owned(vec![Label::default_for(name)])
    } else {
        std::borrow::Cow::Borrowed(labels)
    }
}

impl VertexTable {
    /// A vertex table named after its table, with its default label.
    pub fn new(table: impl Into<TableReference>, key: impl Into<String>) -> Self {
        let table = table.into();
        VertexTable {
            name: table.table().to_string(),
            table,
            key: key.into(),
            key_columns: Vec::new(),
            labels: Vec::new(),
        }
    }

    /// Its key as it is written: `id`, or `a, b`.
    pub fn key_written(&self) -> String {
        match self.key_columns.is_empty() {
            true => self.key.clone(),
            false => composite::written(&self.key_columns),
        }
    }

    /// Its labels, the default one if none were written.
    pub fn labels(&self) -> std::borrow::Cow<'_, [Label]> {
        labels_or_default(&self.labels, &self.name)
    }

    /// Whether `label` names this table: its element name or one of its labels.
    pub fn answers_to(&self, label: &str) -> bool {
        self.name.eq_ignore_ascii_case(label)
            || self
                .labels
                .iter()
                .any(|l| l.name.eq_ignore_ascii_case(label))
    }
}

impl EdgeTable {
    /// An edge table named after its table, with its default label and no
    /// `REFERENCES`.
    pub fn new(
        table: impl Into<TableReference>,
        source: impl Into<String>,
        destination: impl Into<String>,
    ) -> Self {
        let table = table.into();
        EdgeTable {
            name: table.table().to_string(),
            table,
            source: source.into(),
            destination: destination.into(),
            source_columns: Vec::new(),
            destination_columns: Vec::new(),
            source_vertex: None,
            destination_vertex: None,
            labels: Vec::new(),
        }
    }

    /// Its source key as it is written: `src`, or `x, y`.
    pub fn source_written(&self) -> String {
        match self.source_columns.is_empty() {
            true => self.source.clone(),
            false => composite::written(&self.source_columns),
        }
    }

    /// Its destination key as it is written.
    pub fn destination_written(&self) -> String {
        match self.destination_columns.is_empty() {
            true => self.destination.clone(),
            false => composite::written(&self.destination_columns),
        }
    }

    /// Its labels, the default one if none were written.
    pub fn labels(&self) -> std::borrow::Cow<'_, [Label]> {
        labels_or_default(&self.labels, &self.name)
    }

    /// Whether `label` names this table: its element name or one of its labels.
    pub fn answers_to(&self, label: &str) -> bool {
        self.name.eq_ignore_ascii_case(label)
            || self
                .labels
                .iter()
                .any(|l| l.name.eq_ignore_ascii_case(label))
    }
}

/// A graph of one pair: what every graph was before #295.
impl From<GraphDef> for PropertyGraph {
    fn from(def: GraphDef) -> Self {
        PropertyGraph {
            name: def.name,
            vertex_tables: def.vertices.into_iter().collect(),
            edge_tables: vec![def.edges],
            spellings: Default::default(),
        }
    }
}

impl PropertyGraph {
    /// Every table the graph reads, vertex tables first.
    pub fn tables(&self) -> impl Iterator<Item = &TableReference> {
        self.vertex_tables
            .iter()
            .map(|v| &v.table)
            .chain(self.edge_tables.iter().map(|e| &e.table))
    }

    /// The vertex table called (or labelled) `label`.
    pub fn vertex_table(&self, label: &str) -> Option<&VertexTable> {
        self.vertex_tables
            .iter()
            .find(|v| v.name.eq_ignore_ascii_case(label))
            .or_else(|| self.vertex_tables.iter().find(|v| v.answers_to(label)))
    }

    /// The edge table called (or labelled) `label`.
    pub fn edge_table(&self, label: &str) -> Option<&EdgeTable> {
        self.edge_tables
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(label))
            .or_else(|| self.edge_tables.iter().find(|e| e.answers_to(label)))
    }

    /// The vertex table an endpoint of `edge` refers to: its `REFERENCES`, or
    /// without one, the graph's only vertex table (`None` if it has none).
    pub fn endpoint_vertex(&self, edge: &EdgeTable, source: bool) -> Option<&VertexTable> {
        let named = if source {
            &edge.source_vertex
        } else {
            &edge.destination_vertex
        };
        match named {
            Some(name) => self.vertex_tables.iter().find(|v| &v.name == name),
            None if self.vertex_tables.len() == 1 => self.vertex_tables.first(),
            None => None,
        }
    }

    /// The pair an algorithm runs on: an edge table, and the vertex table both
    /// its endpoints refer to (if any), as DuckPGQ's `pagerank(g, vertex,
    /// edge)`. With no labels the pair is implied when the graph has one edge
    /// table: every graph before #295 has one.
    pub fn pair(
        &self,
        vertex: Option<&str>,
        edge: Option<&str>,
    ) -> datafusion::error::Result<GraphDef> {
        use datafusion::error::DataFusionError;
        let plan_err = |m: String| Err(DataFusionError::Plan(m));
        let edges = self.edge_table_to_run_on(edge)?;
        let source = self.endpoint_vertex(edges, true);
        let destination = self.endpoint_vertex(edges, false);
        if let (Some(s), Some(d)) = (source, destination) {
            if s.name != d.name {
                return plan_err(format!(
                    "edge table '{}' of graph '{}' goes from vertex table '{}' to '{}'; an \
                     algorithm runs on edges between one vertex table. The functions of two-mode \
                     graphs ({}) run on this one; for any other, define a graph over '{}' without \
                     vertex tables, where an id that is in both tables is one node",
                    edges.name,
                    self.name,
                    s.name,
                    d.name,
                    traversal::TWO_MODE.join(", "),
                    edges.table
                ));
            }
        }
        let vertices = source.or(destination);
        if let Some(label) = vertex {
            let asked = self.vertex_table_to_run_on(label)?;
            if vertices.is_some_and(|v| v.name != asked.name) {
                return plan_err(format!(
                    "edge table '{}' of graph '{}' connects vertex table '{}', not '{}'",
                    edges.name,
                    self.name,
                    vertices.map(|v| v.name.as_str()).unwrap_or_default(),
                    asked.name
                ));
            }
            return Ok(GraphDef {
                name: self.name.clone(),
                edges: edges.clone(),
                vertices: Some(asked.clone()),
            });
        }
        Ok(GraphDef {
            name: self.name.clone(),
            edges: edges.clone(),
            vertices: vertices.cloned(),
        })
    }

    /// The pair a function of two-mode graphs ([`traversal::TWO_MODE`]) runs
    /// on when its edge table goes between two vertex tables, named as in
    /// [`Self::pair`]: `vertex` is either of the two. `None` when the edge
    /// table's ends are not two vertex tables, for [`Self::pair`] to answer.
    pub fn two_tables(
        &self,
        vertex: Option<&str>,
        edge: Option<&str>,
    ) -> datafusion::error::Result<Option<TwoTables>> {
        let edges = self.edge_table_to_run_on(edge)?;
        let (Some(source), Some(destination)) = (
            self.endpoint_vertex(edges, true),
            self.endpoint_vertex(edges, false),
        ) else {
            return Ok(None);
        };
        if source.name == destination.name {
            return Ok(None);
        }
        let named = match vertex {
            None => None,
            Some(label) => {
                let ends = [source, destination];
                let is = |f: &dyn Fn(&VertexTable) -> bool| match ends.map(f) {
                    [true, false] => Some(0),
                    [false, true] => Some(1),
                    _ => None,
                };
                // A label of both tables names neither side.
                let shared = ends.iter().all(|v| v.answers_to(label));
                let named = is(&|v| v.name.eq_ignore_ascii_case(label))
                    .or_else(|| is(&|v| v.answers_to(label)));
                if named.is_none() && !shared {
                    let asked = self.vertex_table_to_run_on(label)?;
                    return Err(datafusion::error::DataFusionError::Plan(format!(
                        "edge table '{}' of graph '{}' connects vertex tables '{}' and '{}', not \
                         '{}'",
                        edges.name, self.name, source.name, destination.name, asked.name
                    )));
                }
                named
            }
        };
        Ok(Some(TwoTables {
            def: GraphDef {
                name: self.name.clone(),
                edges: edges.clone(),
                vertices: None,
            },
            source: source.clone(),
            destination: destination.clone(),
            named,
        }))
    }

    /// The edge table an algorithm runs on: the one called `edge`, or the
    /// graph's only one.
    fn edge_table_to_run_on(&self, edge: Option<&str>) -> datafusion::error::Result<&EdgeTable> {
        use datafusion::error::DataFusionError;
        let plan_err = |m: String| Err(DataFusionError::Plan(m));
        Ok(match edge {
            Some(label) => match self.edge_table(label) {
                Some(e) => e,
                None => {
                    let names: Vec<&str> =
                        self.edge_tables.iter().map(|e| e.name.as_str()).collect();
                    return plan_err(format!(
                        "graph '{}' has no edge table '{label}'; its edge tables are {}",
                        self.name,
                        if names.is_empty() {
                            "none".to_string()
                        } else {
                            names.join(", ")
                        }
                    ));
                }
            },
            None => match self.edge_tables.as_slice() {
                [only] => only,
                [] => {
                    return plan_err(format!(
                        "graph '{}' has no edge tables, so there is nothing for an algorithm to \
                         run on",
                        self.name
                    ))
                }
                several => {
                    let names: Vec<&str> = several.iter().map(|e| e.name.as_str()).collect();
                    return plan_err(format!(
                        "graph '{}' has {} edge tables ({}); name the vertex and edge table to \
                         run on, as in pagerank({}, <vertex table>, <edge table>)",
                        self.name,
                        several.len(),
                        names.join(", "),
                        self.name
                    ));
                }
            },
        })
    }

    /// The vertex table a call names by `label`, or an error that lists them.
    fn vertex_table_to_run_on(&self, label: &str) -> datafusion::error::Result<&VertexTable> {
        self.vertex_table(label).ok_or_else(|| {
            let names: Vec<&str> = self.vertex_tables.iter().map(|v| v.name.as_str()).collect();
            datafusion::error::DataFusionError::Plan(format!(
                "graph '{}' has no vertex table '{label}'; its vertex tables are {}",
                self.name,
                if names.is_empty() {
                    "none".to_string()
                } else {
                    names.join(", ")
                }
            ))
        })
    }

    /// The implied pair, when there is one: the graph's `nodes` and `edges`
    /// tables are this pair's.
    pub fn default_pair(&self) -> Option<GraphDef> {
        if self.vertex_tables.len() > 1 {
            return None;
        }
        self.pair(None, None).ok()
    }
}

/// A table a graph opened from a file path or URL when it was created.
#[derive(Debug, Clone)]
pub struct FileTable {
    /// The table reference the definition names: the path, as written.
    pub table: TableReference,
    pub provider: Arc<dyn TableProvider>,
}

/// The graphs defined in one session, by name. Names are compared as given
/// (the DDL normalizes identifiers the way DataFusion does for tables).
#[derive(Debug, Default)]
pub struct GraphRegistry {
    graphs: RwLock<BTreeMap<String, Arc<PropertyGraph>>>,
    /// Per graph, the tables it opened from file paths (see the module docs).
    files: RwLock<BTreeMap<String, Vec<FileTable>>>,
    /// The session's catalogs before the file-table wrapper: graph schemas are
    /// registered and dropped there (the wrapper cannot drop a schema).
    catalogs: OnceLock<Arc<dyn CatalogProviderList>>,
    /// Graphs of the session's database that could not be defined when it
    /// was opened, by name, with why (see [`crate::database::unavailable`]).
    unavailable: RwLock<BTreeMap<String, UnavailableGraph>>,
}

/// A graph of the session's database that could not be defined when it was
/// opened (see [`GraphRegistry::mark_unavailable`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnavailableGraph {
    /// Its name.
    pub name: String,
    /// Why, and how to repair it: `graph g is unavailable: …`.
    pub message: String,
    /// Its definition as stored, if the statement could be read: what
    /// `SHOW GRAPHS` lists for it. Vertex keys left out are not known.
    pub definition: Option<GraphSpec>,
}

impl GraphRegistry {
    /// The graph called `name`.
    pub fn get(&self, name: &str) -> Option<Arc<PropertyGraph>> {
        self.graphs
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(name)
            .cloned()
    }

    /// Every graph, sorted by name.
    pub fn all(&self) -> Vec<Arc<PropertyGraph>> {
        self.graphs
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect()
    }

    /// Add or replace `def`; returns the definition it replaced.
    pub fn put(&self, def: impl Into<PropertyGraph>) -> Option<Arc<PropertyGraph>> {
        self.put_with_files(def.into(), Vec::new())
    }

    /// Add or replace `def`, with the tables it opened from file paths.
    pub fn put_with_files(
        &self,
        def: PropertyGraph,
        files: Vec<FileTable>,
    ) -> Option<Arc<PropertyGraph>> {
        let mut graphs = self.graphs.write().unwrap_or_else(|e| e.into_inner());
        let mut all_files = self.files.write().unwrap_or_else(|e| e.into_inner());
        if files.is_empty() {
            all_files.remove(&def.name);
        } else {
            all_files.insert(def.name.clone(), files);
        }
        graphs.insert(def.name.clone(), Arc::new(def))
    }

    /// Remove the graph called `name`; returns it if it existed.
    pub fn remove(&self, name: &str) -> Option<Arc<PropertyGraph>> {
        let mut graphs = self.graphs.write().unwrap_or_else(|e| e.into_inner());
        self.files
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(name);
        graphs.remove(name)
    }

    /// The table graph `graph` opened from the file path `table`, if `table`
    /// is one of its file tables.
    pub fn file_table(
        &self,
        graph: &str,
        table: &TableReference,
    ) -> Option<Arc<dyn TableProvider>> {
        self.files
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(graph)?
            .iter()
            .find(|f| &f.table == table)
            .map(|f| Arc::clone(&f.provider))
    }

    /// Record the session's unwrapped catalog list (done by `new_session`).
    pub(crate) fn set_catalogs(&self, catalogs: Arc<dyn CatalogProviderList>) {
        let _ = self.catalogs.set(catalogs);
    }

    pub(crate) fn catalogs(&self) -> Option<&Arc<dyn CatalogProviderList>> {
        self.catalogs.get()
    }

    /// Mark the graph called `name` unavailable: it could not be defined when
    /// the database was opened, and `message` says why. Using it fails with
    /// `message` until it is dropped or replaced. `definition` is its stored
    /// definition, if known, which `SHOW GRAPHS` lists.
    pub fn mark_unavailable(
        &self,
        name: &str,
        message: impl Into<String>,
        definition: Option<GraphSpec>,
    ) {
        self.unavailable
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                name.to_string(),
                UnavailableGraph {
                    name: name.to_string(),
                    message: message.into(),
                    definition,
                },
            );
    }

    /// Why the graph called `name` is unavailable, if it is.
    pub fn unavailable(&self, name: &str) -> Option<String> {
        self.unavailable
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(name)
            .map(|g| g.message.clone())
    }

    /// Every unavailable graph, sorted by name.
    pub fn all_unavailable(&self) -> Vec<UnavailableGraph> {
        self.unavailable
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect()
    }

    /// Forget that the graph called `name` is unavailable (it was dropped or
    /// replaced); whether it was.
    pub fn clear_unavailable(&self, name: &str) -> bool {
        self.unavailable
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(name)
            .is_some()
    }

    /// The names of all graphs, sorted: for "did you mean" suggestions.
    pub fn names(&self) -> Vec<String> {
        self.graphs
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .keys()
            .cloned()
            .collect()
    }
}

/// Install an empty registry on `config` (done by `new_session`).
pub(crate) fn with_registry(config: SessionConfig) -> SessionConfig {
    config.with_extension(Arc::new(GraphRegistry::default()))
}

/// The session's graph registry.
pub fn registry(state: &SessionState) -> Arc<GraphRegistry> {
    state
        .config()
        .get_extension::<GraphRegistry>()
        .expect("an Ursa session has a graph registry (built by ursa_engine::new_session)")
}

/// The graph registry of `ctx`.
pub fn registry_of(ctx: &SessionContext) -> Arc<GraphRegistry> {
    registry(&ctx.state())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_has_an_empty_registry() {
        let ctx = crate::new_session();
        let graphs = registry_of(&ctx);
        assert!(graphs.all().is_empty());
        graphs.put(PropertyGraph {
            name: "g".into(),
            vertex_tables: Vec::new(),
            edge_tables: vec![EdgeTable::new(TableReference::bare("e"), "a", "b")],
            spellings: Default::default(),
        });
        // The registry is shared by every handle on the session.
        assert_eq!(registry_of(&ctx).names(), vec!["g".to_string()]);
    }
}
