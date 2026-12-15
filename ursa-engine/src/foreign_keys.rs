//! The foreign keys a session's `CREATE TABLE` statements declared
//! (URSA-142). DataFusion refuses foreign key constraints, so Ursa takes them
//! out of the statement and keeps them here, by table. They are not enforced;
//! DuckPGQ's `CREATE PROPERTY GRAPH … EDGE TABLES (e SOURCE v DESTINATION w)`
//! reads its keys from them.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use datafusion::common::{ResolvedTableReference, TableReference};
use datafusion::prelude::SessionConfig;

/// `columns REFERENCES table (referred)`, its names normalized.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignKey {
    /// The referencing table's columns.
    pub columns: Vec<String>,
    /// The referenced table, as written (normalized).
    pub table: TableReference,
    /// The referenced table's columns; empty when left out, which means its
    /// primary key.
    pub referred: Vec<String>,
}

/// The session's foreign keys, by the referencing table (a session config
/// extension).
#[derive(Debug, Default)]
pub struct ForeignKeys {
    tables: RwLock<HashMap<ResolvedTableReference, Vec<ForeignKey>>>,
}

impl ForeignKeys {
    /// The foreign keys of `table`, replacing any it had (an empty list
    /// forgets them): a table created again has only the keys it declares.
    pub fn set(&self, table: ResolvedTableReference, keys: Vec<ForeignKey>) {
        let mut tables = self.tables.write().unwrap_or_else(|e| e.into_inner());
        if keys.is_empty() {
            tables.remove(&table);
        } else {
            tables.insert(table, keys);
        }
    }

    /// The foreign keys `table` declared, if any.
    pub fn of(&self, table: &ResolvedTableReference) -> Vec<ForeignKey> {
        let tables = self.tables.read().unwrap_or_else(|e| e.into_inner());
        tables.get(table).cloned().unwrap_or_default()
    }
}

/// Install an empty set of foreign keys on `config` (done by `new_session`).
pub(crate) fn with_foreign_keys(config: SessionConfig) -> SessionConfig {
    config.with_extension(Arc::new(ForeignKeys::default()))
}

/// The foreign keys of the session `config` belongs to, if it keeps them.
pub fn foreign_keys(config: &SessionConfig) -> Option<Arc<ForeignKeys>> {
    config.get_extension::<ForeignKeys>()
}
