//! A graph as a schema: `<graph>.edges` and `<graph>.nodes`.
//!
//! Each graph registers a [`GraphSchema`] in the default catalog under its
//! name. Its two tables are views ([`ViewTable`]s) whose plans are built from
//! the graph's implied pair ([`PropertyGraph::default_pair`]: its edge table
//! and the vertex table that edge table refers to) every time a query names
//! them, so they always read the current contents of the tables (and files)
//! the graph is defined over. A graph with several vertex or edge tables has no
//! implied pair, and so no `nodes` or `edges` table: its element tables are
//! session tables already, and `MATCH` reads across them.
//!
//! - `edges` is the edge table: every row and column, unchanged.
//! - `nodes` is one row per node, the node id in a column named `id`:
//!   - without a vertex table, the distinct endpoints (`source` and
//!     `destination` values) of the edges whose source and destination are
//!     both non-null: an edge with a NULL end is not part of the graph (#336);
//!   - with one, every row of the vertex table (its key renamed to `id`,
//!     followed by its other columns), and nothing else: the vertex table
//!     defines the node set, as in SQL/PGQ and DuckPGQ, and an edge whose
//!     source or destination is not one of its keys is dropped by the
//!     algorithms (#311). When the key and the endpoints have different types
//!     (`Int32` and `Int64`, `Utf8` and a dictionary), `id` has their common
//!     type, a dictionary as its values.
//!
//! The plan builders ([`edges_plan`], [`nodes_plan`] and their `_from`
//! variants, which take table sources already resolved) are public so the graph
//! algorithms can reuse them.
//!
//! A graph of the database that could not be defined when it was opened
//! (#381) keeps its schema: its `edges` and `nodes` fail with why (#401).
//!
//! When a table under the graph cannot be read (it was deregistered through
//! the DataFusion API, say), `edges` and `nodes` are still listed, with the
//! columns they last had, and fail with the reason when a query reads them.
//! Session listings (`SHOW TABLES`, `information_schema`) look every table up,
//! so an error here would break them for the whole session.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};

use async_trait::async_trait;
use datafusion::arrow::datatypes::{DataType, Schema, SchemaRef};
use datafusion::catalog::default_table_source::source_as_provider;
use datafusion::catalog::{SchemaProvider, Session, TableProvider};
use datafusion::common::{Column, TableReference};
use datafusion::datasource::{provider_as_source, TableType, ViewTable};
use datafusion::error::{DataFusionError, Result};
use datafusion::execution::context::SessionState;
use datafusion::logical_expr::expr_fn::cast;
use datafusion::logical_expr::type_coercion::binary::comparison_coercion;
use datafusion::logical_expr::{Expr, LogicalPlan, LogicalPlanBuilder, TableSource};
use datafusion::physical_plan::ExecutionPlan;
use parking_lot::RwLock;

use super::{registry, GraphDef, PropertyGraph};
use crate::database::UnavailableTable;

/// The name of a graph's edge table in its schema.
pub const EDGES: &str = "edges";
/// The name of a graph's node table in its schema.
pub const NODES: &str = "nodes";
/// The node id column of `<graph>.nodes`.
pub const ID: &str = "id";

/// The schema of one graph: its `edges` and `nodes` tables.
#[derive(Debug)]
pub struct GraphSchema {
    graph: String,
    session: Weak<RwLock<SessionState>>,
    /// The columns `edges` and `nodes` had when last planned.
    last_columns: Mutex<HashMap<&'static str, SchemaRef>>,
}

impl GraphSchema {
    pub(crate) fn new(graph: String, session: Weak<RwLock<SessionState>>) -> Self {
        Self {
            graph,
            session,
            last_columns: Mutex::default(),
        }
    }

    /// The graph, if the session and the graph still exist.
    fn graph(&self) -> Option<(SessionState, std::sync::Arc<PropertyGraph>)> {
        let state = self.session.upgrade()?.read().clone();
        let graph = registry(&state).get(&self.graph)?;
        Some((state, graph))
    }

    /// Whether the graph has `nodes` and `edges` tables (an implied pair).
    fn has_tables(&self) -> bool {
        self.graph()
            .is_some_and(|(_, graph)| graph.default_pair().is_some())
    }

    /// Why the graph is unavailable, if it is: the database's graph that
    /// could not be defined when it was opened (#381).
    fn unavailable(&self) -> Option<String> {
        let state = self.session.upgrade()?.read().clone();
        registry(&state).unavailable(&self.graph)
    }
}

#[async_trait]
impl SchemaProvider for GraphSchema {
    fn table_names(&self) -> Vec<String> {
        if self.has_tables() {
            vec![EDGES.to_string(), NODES.to_string()]
        } else {
            Vec::new()
        }
    }

    async fn table(&self, name: &str) -> Result<Option<Arc<dyn TableProvider>>> {
        let name = match name {
            EDGES => EDGES,
            NODES => NODES,
            _ => return Ok(None),
        };
        let state = self
            .session
            .upgrade()
            .map(|state| state.read().clone())
            .ok_or_else(|| DataFusionError::Internal("the session has been dropped".into()))?;
        let graphs = registry(&state);
        let Some(def) = graphs
            .get(&self.graph)
            .and_then(|graph| graph.default_pair())
        else {
            // An unavailable graph's tables fail with why, as its functions
            // do (#401); they are not listed, since its definition is not
            // known.
            return Ok(graphs.unavailable(&self.graph).map(|why| {
                Arc::new(UnavailableTable::new(why, TableType::View)) as Arc<dyn TableProvider>
            }));
        };
        let plan = if name == EDGES {
            // The columns derived from keys of several columns are the
            // graph's own, not the table's.
            match edges_plan(&state, &def).await {
                Ok(plan) => super::composite::without_derived(plan),
                Err(e) => Err(e),
            }
        } else {
            nodes_plan(&state, &def).await
        };
        let mut last_columns = self.last_columns.lock().unwrap_or_else(|e| e.into_inner());
        match plan {
            Ok(plan) => {
                let view = ViewTable::new(plan, None);
                last_columns.insert(name, view.schema());
                Ok(Some(Arc::new(view)))
            }
            Err(e) => Ok(Some(Arc::new(UnreadableTable {
                schema: last_columns
                    .get(name)
                    .cloned()
                    .unwrap_or_else(|| Arc::new(Schema::empty())),
                message: format!(
                    "cannot read {}.{name}: {}",
                    def.name,
                    crate::user_message(&e)
                ),
            }))),
        }
    }

    fn table_exist(&self, name: &str) -> bool {
        (name == EDGES || name == NODES) && (self.has_tables() || self.unavailable().is_some())
    }
}

/// A graph table whose plan cannot be built: listed with the columns it last
/// had, and failing with `message` when a query reads it.
#[derive(Debug)]
struct UnreadableTable {
    schema: SchemaRef,
    message: String,
}

#[async_trait]
impl TableProvider for UnreadableTable {
    fn schema(&self) -> SchemaRef {
        Arc::clone(&self.schema)
    }

    fn table_type(&self) -> TableType {
        TableType::View
    }

    async fn scan(
        &self,
        _state: &dyn Session,
        _projection: Option<&Vec<usize>>,
        _filters: &[Expr],
        _limit: Option<usize>,
    ) -> Result<Arc<dyn ExecutionPlan>> {
        Err(DataFusionError::Plan(self.message.clone()))
    }
}

/// The table `table` names for the graph called `graph`: one the graph opened
/// from a file path when it was created, or else the table or view in `state`.
pub async fn graph_table(
    state: &SessionState,
    graph: &str,
    table: &TableReference,
) -> Result<Arc<dyn TableProvider>> {
    let graphs = registry(state);
    let provider = match graphs.file_table(graph, table) {
        Some(provider) => provider,
        None => resolve_table(state, table).await?,
    };
    // With the columns the graph derives from its keys of several columns.
    match graphs.get(graph) {
        Some(def) => super::composite::keyed_provider(&def, table, provider),
        None => Ok(provider),
    }
}

/// The table provider `table` names in `state`, or an error saying it does not
/// exist.
pub async fn resolve_table(
    state: &SessionState,
    table: &TableReference,
) -> Result<Arc<dyn TableProvider>> {
    lookup_table(state, table)
        .await?
        .ok_or_else(|| DataFusionError::Plan(format!("table '{table}' not found")))
}

/// The table provider `table` names in `state`, if there is one.
pub async fn lookup_table(
    state: &SessionState,
    table: &TableReference,
) -> Result<Option<Arc<dyn TableProvider>>> {
    match state.schema_for_ref(table.clone()) {
        Ok(schema) => schema.table(table.table()).await,
        Err(_) => Ok(None),
    }
}

/// The plan of `<graph>.edges`: a scan of the edge table, as it is now.
pub async fn edges_plan(state: &SessionState, def: &GraphDef) -> Result<LogicalPlan> {
    let edges = graph_table(state, &def.name, &def.edges.table).await?;
    edges_plan_from(def, provider_as_source(edges))
}

/// [`edges_plan`], with the edge table's source already resolved.
pub fn edges_plan_from(def: &GraphDef, edges: Arc<dyn TableSource>) -> Result<LogicalPlan> {
    LogicalPlanBuilder::scan(def.edges.table.clone(), edges, None)?.build()
}

/// The plan of `<graph>.nodes` (see the module docs).
pub async fn nodes_plan(state: &SessionState, def: &GraphDef) -> Result<LogicalPlan> {
    let edges = provider_as_source(graph_table(state, &def.name, &def.edges.table).await?);
    let vertices = match &def.vertices {
        Some(v) => Some(provider_as_source(
            graph_table(state, &def.name, &v.table).await?,
        )),
        None => None,
    };
    nodes_plan_from(def, edges, vertices)
}

/// [`nodes_plan`], with the tables' sources already resolved. `vertices` must
/// be given when the graph has a vertex table.
pub fn nodes_plan_from(
    def: &GraphDef,
    edges: Arc<dyn TableSource>,
    vertices: Option<Arc<dyn TableSource>>,
) -> Result<LogicalPlan> {
    let endpoint_type = column_type(&edges.schema(), &def.edges.table, &def.edges.source)?;
    let (vertex_def, vertices) = match (&def.vertices, vertices) {
        (None, _) => {
            let ids = endpoints(def, &edges)?;
            // Keys of several columns: `id` is the key, as a struct.
            return match def.id_columns() {
                None => ids.build(),
                Some((table, columns)) => {
                    let key = super::composite::key_fields(table, &edges.schema(), columns)?;
                    let id = Expr::Column(Column::new_unqualified(ID));
                    ids.project(vec![super::composite::decode(id, key).alias(ID)])?
                        .build()
                }
            };
        }
        (Some(v), Some(source)) => (v, source),
        (Some(v), None) => {
            return Err(DataFusionError::Internal(format!(
                "nodes_plan_from: graph {} has vertex table {} but no source was given for it",
                def.name, v.table
            )))
        }
    };

    let vertex_schema = vertices.schema();
    let key_type = column_type(&vertex_schema, &vertex_def.table, &vertex_def.key)?;
    let id_type = comparison_coercion(&key_type, &endpoint_type).ok_or_else(|| {
        DataFusionError::Plan(format!(
            "the key of vertex table '{}' is {key_type} and the edge endpoints are \
             {endpoint_type}; they cannot be compared",
            vertex_def.table
        ))
    })?;
    // The key and the endpoints differ (say Int32 and Int64): `id` takes their
    // common type, a dictionary as its values.
    let id_type = match (key_type == endpoint_type, id_type) {
        (true, _) => key_type.clone(),
        (false, DataType::Dictionary(_, values)) => *values,
        (false, other) => other,
    };

    // The vertex table: `key AS id`, then its other columns. A key of
    // several columns is `id` as a struct of them, and the table's columns
    // follow as they are (but one named `id`, which the struct holds).
    let others: Vec<_> = vertex_schema
        .fields()
        .iter()
        .filter(|f| f.name() != &vertex_def.key)
        .filter(|f| vertex_def.key_columns.is_empty() || f.name() != ID)
        .cloned()
        .collect();
    let key = cast_to(
        Expr::Column(Column::new(Some(vertex_def.table.clone()), &vertex_def.key)),
        &key_type,
        &id_type,
    );
    let key = match vertex_def.key_columns.as_slice() {
        [] => key,
        columns => super::composite::decode(
            key,
            super::composite::key_fields(&vertex_def.table, &vertex_schema, columns)?,
        ),
    };
    let mut vertex_exprs = vec![key.alias(ID)];
    vertex_exprs.extend(
        others
            .iter()
            .map(|f| Expr::Column(Column::new(Some(vertex_def.table.clone()), f.name()))),
    );
    // Only the vertex table's rows: an endpoint that is not one of its keys
    // is no node, and its edges are dropped (#311). Each row is one node: a
    // key that repeats or is NULL is refused, as an index build refuses it
    // (#411).
    let vertices = match source_as_provider(&vertices) {
        Ok(provider) => provider_as_source(super::vertex_keys::unique_keys(
            &def.name,
            &vertex_def.name,
            &vertex_def.table,
            &vertex_def.key,
            provider,
        )),
        Err(_) => vertices,
    };
    LogicalPlanBuilder::scan(vertex_def.table.clone(), vertices, None)?
        .project(vertex_exprs)?
        .build()
}

/// The distinct endpoints of the edges whose source and destination are both
/// non-null, as one column `id`: an edge with a NULL end is not part of the
/// graph, so neither of its ends is a node by it (#336), as the index build
/// drops it (`exec::edge_interner`).
fn endpoints(def: &GraphDef, edges: &Arc<dyn TableSource>) -> Result<LogicalPlanBuilder> {
    let end = |column: &str| Expr::Column(Column::new(Some(def.edges.table.clone()), column));
    let both = end(&def.edges.source)
        .is_not_null()
        .and(end(&def.edges.destination).is_not_null());
    let side = |column: &str| -> Result<LogicalPlan> {
        LogicalPlanBuilder::scan(def.edges.table.clone(), Arc::clone(edges), None)?
            .filter(both.clone())?
            .project(vec![Expr::Column(Column::new(
                Some(def.edges.table.clone()),
                column,
            ))
            .alias(ID)])?
            .build()
    };
    LogicalPlanBuilder::from(side(&def.edges.source)?).union_distinct(side(&def.edges.destination)?)
}

fn cast_to(expr: Expr, from: &DataType, to: &DataType) -> Expr {
    if from == to {
        expr
    } else {
        cast(expr, to.clone())
    }
}

fn column_type(schema: &Schema, table: &TableReference, column: &str) -> Result<DataType> {
    schema
        .field_with_name(column)
        .map(|f| f.data_type().clone())
        .map_err(|_| {
            DataFusionError::Plan(format!("column '{column}' not found in table '{table}'"))
        })
}

#[cfg(test)]
mod tests {
    use datafusion::arrow::array::{DictionaryArray, Int64Array, RecordBatch, StringArray};
    use datafusion::arrow::datatypes::Int32Type;
    use datafusion::datasource::MemTable;

    use super::*;
    use crate::graph::{create_graph, drop_graph, EdgeTable, VertexTable};

    fn table(batch: RecordBatch) -> Arc<MemTable> {
        Arc::new(MemTable::try_new(batch.schema(), vec![vec![batch]]).unwrap())
    }

    #[tokio::test]
    async fn dictionary_ids_and_a_vertex_table_without_every_node() {
        let ctx = crate::new_session();
        let ids = |values: Vec<&str>| -> Arc<dyn datafusion::arrow::array::Array> {
            Arc::new(values.into_iter().collect::<DictionaryArray<Int32Type>>())
        };
        let edges = RecordBatch::try_from_iter(vec![
            ("a", ids(vec!["x", "y", "z", "z"])),
            ("b", ids(vec!["y", "z", "x", "w"])),
        ])
        .unwrap();
        let people = RecordBatch::try_from_iter(vec![
            (
                "name",
                Arc::new(StringArray::from(vec!["x", "y", "z"])) as _,
            ),
            ("age", Arc::new(Int64Array::from(vec![30, 40, 50])) as _),
        ])
        .unwrap();
        ctx.register_table("follows", table(edges)).unwrap();
        ctx.register_table("people", table(people)).unwrap();

        let def = GraphDef {
            name: "social".into(),
            edges: EdgeTable::new(TableReference::bare("follows"), "a", "b"),
            vertices: Some(VertexTable::new(TableReference::bare("people"), "name")),
        };
        create_graph(&ctx, def.clone(), false, false).await.unwrap();

        // The plans the algorithms can reuse.
        let state = ctx.state();
        let edges = edges_plan(&state, &def).await.unwrap();
        assert_eq!(edges.schema().fields().len(), 2);
        let nodes = nodes_plan(&state, &def).await.unwrap();
        let columns: Vec<_> = nodes
            .schema()
            .fields()
            .iter()
            .map(|f| (f.name().clone(), f.data_type().clone()))
            .collect();
        assert_eq!(
            columns,
            [
                (ID.to_string(), DataType::Utf8),
                ("age".to_string(), DataType::Int64)
            ]
        );

        // The vertex table's rows only: 'w', an endpoint that is not a key,
        // is no node (#311).
        let batches = ctx
            .sql("SELECT id, age FROM social.nodes ORDER BY id")
            .await
            .unwrap()
            .collect()
            .await
            .unwrap();
        let formatted = datafusion::arrow::util::pretty::pretty_format_batches(&batches)
            .unwrap()
            .to_string();
        assert_eq!(
            formatted,
            "\
+----+-----+
| id | age |
+----+-----+
| x  | 30  |
| y  | 40  |
| z  | 50  |
+----+-----+"
        );

        drop_graph(&ctx, "social", false).unwrap();
        assert!(ctx.sql("SELECT * FROM social.nodes").await.is_err());
    }
}
