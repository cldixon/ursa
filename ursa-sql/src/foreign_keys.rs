//! Foreign keys, as DuckPGQ's property graph docs use them (URSA-142).
//!
//! DataFusion refuses `REFERENCES` in `CREATE TABLE`. Ursa takes the foreign
//! keys out of the statement before it is planned ([`take`]) and keeps them
//! for the session ([`ursa_engine::foreign_keys`]) once it runs
//! ([`Pending::keep`]). They are not enforced, as DuckDB does not enforce
//! them either beyond its own tables.
//!
//! DuckPGQ's `EDGE TABLES (e SOURCE v DESTINATION w)`, with no `KEY`, takes
//! each endpoint's columns from `e`'s one foreign key to `v` (or `w`).
//! [`resolve`] writes them in before the graph is defined, so a database
//! stores the graph with its keys, as if they had been written.

use datafusion::common::ResolvedTableReference;
use datafusion::error::{DataFusionError, Result};
use datafusion::prelude::SessionContext;
use datafusion::sql::parser::Statement as DFStatement;
use datafusion::sql::planner::{object_name_to_table_reference, IdentNormalizer};
use datafusion::sql::sqlparser::ast::{
    ColumnOption, ForeignKeyConstraint, Ident, ObjectName, ObjectType, Statement as SqlStatement,
    TableConstraint,
};
use ursa_engine::foreign_keys::{foreign_keys, ForeignKey};

use crate::graph_ddl::normalizes;
use crate::parser::CreatePropertyGraph;
use crate::property_graph::{EndpointDef, References};

/// What a statement does to the session's foreign keys, once it has run.
pub(crate) enum Pending {
    /// A table created, with the keys it declares (perhaps none).
    Set(ResolvedTableReference, Vec<ForeignKey>),
    /// Tables dropped.
    Drop(Vec<ResolvedTableReference>),
}

impl Pending {
    /// Keep (or forget) the keys: call once the statement has run.
    pub(crate) fn keep(self, ctx: &SessionContext) {
        let Some(keys) = foreign_keys(ctx.state().config()) else {
            return;
        };
        match self {
            Pending::Set(table, list) => keys.set(table, list),
            Pending::Drop(tables) => {
                for table in tables {
                    keys.set(table, Vec::new());
                }
            }
        }
    }
}

/// Take the foreign keys out of a `CREATE TABLE`, which DataFusion would
/// refuse, and say what the statement does to the session's keys.
pub(crate) fn take(ctx: &SessionContext, statement: &mut DFStatement) -> Result<Option<Pending>> {
    let DFStatement::Statement(inner) = statement else {
        return Ok(None);
    };
    let normalize = normalizes(ctx);
    let normalizer = IdentNormalizer::new(normalize);
    match inner.as_mut() {
        SqlStatement::CreateTable(create) => {
            let mut keys = Vec::new();
            for column in &mut create.columns {
                let name = column.name.clone();
                let mut kept = Vec::new();
                for option in std::mem::take(&mut column.options) {
                    match option.option {
                        ColumnOption::ForeignKey(fk) => {
                            keys.push(foreign_key(fk, Some(&name), &normalizer, normalize)?)
                        }
                        _ => kept.push(option),
                    }
                }
                column.options = kept;
            }
            let mut kept = Vec::new();
            for constraint in std::mem::take(&mut create.constraints) {
                match constraint {
                    TableConstraint::ForeignKey(fk) => {
                        keys.push(foreign_key(fk, None, &normalizer, normalize)?)
                    }
                    other => kept.push(other),
                }
            }
            create.constraints = kept;
            let table = resolved(ctx, create.name.clone())?;
            // `IF NOT EXISTS` over a table that exists changes nothing.
            if create.if_not_exists && ctx.table_exist(table.clone()).unwrap_or(false) {
                return Ok(None);
            }
            Ok(Some(Pending::Set(table, keys)))
        }
        SqlStatement::Drop {
            object_type: ObjectType::Table,
            names,
            ..
        } => {
            let tables = names
                .iter()
                .map(|n| resolved(ctx, n.clone()))
                .collect::<Result<_>>()?;
            Ok(Some(Pending::Drop(tables)))
        }
        _ => Ok(None),
    }
}

fn foreign_key(
    fk: ForeignKeyConstraint,
    column: Option<&Ident>,
    normalizer: &IdentNormalizer,
    normalize: bool,
) -> Result<ForeignKey> {
    // A column's own `REFERENCES t (c)` names no columns of its own.
    let columns = match (fk.columns.is_empty(), column) {
        (true, Some(column)) => vec![normalizer.normalize(column.clone())],
        _ => fk
            .columns
            .into_iter()
            .map(|c| normalizer.normalize(c))
            .collect(),
    };
    Ok(ForeignKey {
        columns,
        table: object_name_to_table_reference(fk.foreign_table, normalize)?,
        referred: fk
            .referred_columns
            .into_iter()
            .map(|c| normalizer.normalize(c))
            .collect(),
    })
}

/// `name` resolved against the session's default catalog and schema.
fn resolved(ctx: &SessionContext, name: ObjectName) -> Result<ResolvedTableReference> {
    let state = ctx.state();
    let catalog = &state.config().options().catalog;
    Ok(object_name_to_table_reference(name, normalizes(ctx))?
        .resolve(&catalog.default_catalog, &catalog.default_schema))
}

/// Write in the key of each `SOURCE v` or `DESTINATION v` that has none,
/// from the edge table's foreign key to `v`'s table.
pub(crate) fn resolve(ctx: &SessionContext, graph: &mut CreatePropertyGraph) -> Result<()> {
    if !graph
        .edges
        .iter()
        .any(|e| e.source.key.is_none() || e.destination.key.is_none())
    {
        return Ok(());
    }
    let keys = foreign_keys(ctx.state().config());
    let normalizer = IdentNormalizer::new(normalizes(ctx));
    for edge in &mut graph.edges {
        let edge_table = resolved(ctx, edge.table.clone())?;
        let declared = keys.as_ref().map(|k| k.of(&edge_table)).unwrap_or_default();
        for endpoint in [&mut edge.source, &mut edge.destination] {
            let EndpointDef {
                key: None,
                references: Some(References { table: vertex, .. }),
            } = endpoint
            else {
                continue;
            };
            // The vertex table by its element name (`AS`), else by its name.
            let named = normalizer.normalize(
                vertex
                    .0
                    .last()
                    .and_then(|p| p.as_ident())
                    .cloned()
                    .unwrap_or_else(|| Ident::new(vertex.to_string())),
            );
            let vertex_table = graph
                .vertices
                .iter()
                .find(|v| {
                    v.alias
                        .as_ref()
                        .is_some_and(|a| normalizer.normalize(a.clone()) == named)
                })
                .map(|v| v.table.clone())
                .unwrap_or_else(|| vertex.clone());
            let vertex_table = resolved(ctx, vertex_table)?;
            let state = ctx.state();
            let catalog = &state.config().options().catalog;
            let found: Vec<&ForeignKey> = declared
                .iter()
                .filter(|k| {
                    k.table
                        .clone()
                        .resolve(&catalog.default_catalog, &catalog.default_schema)
                        == vertex_table
                })
                .collect();
            let fk = match found.as_slice() {
                [one] => *one,
                [] => {
                    return Err(DataFusionError::Plan(format!(
                        "{} has no foreign key to {}, so its key cannot be inferred; name it \
                         with SOURCE KEY (column) REFERENCES {} (key)",
                        edge.table, vertex, vertex
                    )))
                }
                _ => {
                    return Err(DataFusionError::Plan(format!(
                        "Multiple primary key - foreign key relationships detected between {} \
                         and {}. Name the columns with SOURCE KEY (column) REFERENCES {} (key) \
                         and DESTINATION KEY (column) REFERENCES {} (key)",
                        edge.table, vertex, vertex, vertex
                    )))
                }
            };
            let [column] = fk.columns.as_slice() else {
                return Err(DataFusionError::NotImplemented(format!(
                    "the foreign key from {} to {} has {} columns, and multi-column keys are \
                     not supported yet",
                    edge.table,
                    vertex,
                    fk.columns.len()
                )));
            };
            let referred = match fk.referred.as_slice() {
                [] => None,
                [one] => Some(Ident::with_quote('"', one)),
                more => {
                    return Err(DataFusionError::NotImplemented(format!(
                        "the foreign key from {} to {} references {} columns, and multi-column \
                         keys are not supported yet",
                        edge.table,
                        vertex,
                        more.len()
                    )))
                }
            };
            *endpoint = EndpointDef {
                key: Some(Ident::with_quote('"', column)),
                references: Some(References {
                    table: vertex.clone(),
                    column: referred,
                }),
            };
        }
    }
    Ok(())
}
