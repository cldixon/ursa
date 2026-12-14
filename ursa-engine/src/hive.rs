//! Hive-style partition columns for a list of files (URSA-155).
//!
//! DataFusion turns `key=value` directories into columns only when it lists
//! a directory or glob: the directories under the listed root become columns.
//! A list of files, `read_parquet(['…/year=2026/month=08/data.parquet', …])`,
//! has no root, so the columns were missing; and over HTTPS, which cannot list
//! a directory, a list is the only way to read a partitioned dataset.
//!
//! As DuckDB does, the columns now come from each file's own path: when every
//! file of a list (or a single file) has the same `key=value` directories,
//! in the same order, each key is a column. The values are strings, typed as
//! a directory read types them (`Dictionary(UInt16, Utf8)`), so a list and a
//! directory over the same files give the same table. `hive_partitioning =>
//! false` turns this off (for a directory too), and `hive_partitioning =>
//! true` makes a list without consistent `key=value` directories an error.
//!
//! A file column with a partition's name wins, as in DuckDB: the partition is
//! dropped. [`HiveFileTable`] is the table: one listing table per set of
//! partition values, each scan's rows given the values as literal columns,
//! and a filter on the partition columns alone skips the files it rules out
//! before any is read.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use datafusion::arrow::array::{Array, ArrayRef, BooleanArray, DictionaryArray, StringArray};
use datafusion::arrow::datatypes::{DataType, Field, Schema, SchemaRef, UInt16Type};
use datafusion::arrow::record_batch::RecordBatch;
use datafusion::catalog::{Session, TableProvider};
use datafusion::common::tree_node::{Transformed, TreeNode};
use datafusion::common::{Column, DFSchema, ScalarValue};
use datafusion::datasource::listing::{
    ListingOptions, ListingTable, ListingTableConfig, ListingTableUrl,
};
use datafusion::error::{DataFusionError, Result};
use datafusion::logical_expr::{Expr, TableProviderFilterPushDown, TableType};
use datafusion::physical_expr::expressions::{Column as ColumnExpr, Literal};
use datafusion::physical_expr::PhysicalExpr;
use datafusion::physical_plan::empty::EmptyExec;
use datafusion::physical_plan::projection::ProjectionExec;
use datafusion::physical_plan::union::UnionExec;
use datafusion::physical_plan::ExecutionPlan;

/// The type of a partition column, as DataFusion types a directory read's.
pub fn partition_type() -> DataType {
    DataType::Dictionary(Box::new(DataType::UInt16), Box::new(DataType::Utf8))
}

/// The `key=value` directories of the file at `path` (a URL's path, or an
/// object path), in order, decoded. The file name itself is not one.
pub fn hive_segments(path: &str) -> Vec<(String, String)> {
    let mut parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    parts.pop();
    parts
        .into_iter()
        .filter_map(|part| {
            let (key, value) = part.split_once('=')?;
            if key.is_empty() {
                return None;
            }
            let decode = |s: &str| {
                percent_encoding::percent_decode_str(s)
                    .decode_utf8_lossy()
                    .into_owned()
            };
            Some((decode(key), decode(value)))
        })
        .collect()
}

/// The partition keys shared by `paths`, and each path's values: `None`
/// unless every path has `key=value` directories with the same keys in the
/// same order.
pub fn shared_partitions(paths: &[&str]) -> Option<(Vec<String>, Vec<Vec<String>>)> {
    let mut keys: Option<Vec<String>> = None;
    let mut values = Vec::with_capacity(paths.len());
    for path in paths {
        let segments = hive_segments(path);
        if segments.is_empty() {
            return None;
        }
        let (k, v): (Vec<String>, Vec<String>) = segments.into_iter().unzip();
        match &keys {
            Some(keys) if *keys != k => return None,
            Some(_) => {}
            None => keys = Some(k),
        }
        values.push(v);
    }
    let keys = keys?;
    // A key twice in one path (`a=1/a=2/`) has no one value.
    let mut seen = keys.clone();
    seen.sort();
    seen.dedup();
    (seen.len() == keys.len()).then_some((keys, values))
}

/// Files read as one table, with partition columns from their paths (see the
/// module docs).
#[derive(Debug)]
pub struct HiveFileTable {
    /// The file columns, then the partition columns.
    schema: SchemaRef,
    /// How many of the columns are the files'.
    file_columns: usize,
    /// The files, grouped by their partition values, in the order first seen.
    groups: Vec<(Vec<String>, Arc<ListingTable>)>,
}

impl HiveFileTable {
    /// The table of `urls`, each a file whose partition values are the same
    /// position of `values`, for the partition columns `keys`. The files'
    /// columns are `file_schema`; a partition named as one of them is left
    /// out.
    pub fn try_new(
        urls: Vec<ListingTableUrl>,
        options: &ListingOptions,
        file_schema: SchemaRef,
        keys: &[String],
        values: Vec<Vec<String>>,
    ) -> Result<Self> {
        let kept: Vec<usize> = (0..keys.len())
            .filter(|&i| file_schema.field_with_name(&keys[i]).is_err())
            .collect();
        let mut fields: Vec<Arc<Field>> = file_schema.fields().iter().cloned().collect();
        for &i in &kept {
            fields.push(Arc::new(Field::new(&keys[i], partition_type(), false)));
        }
        let schema = Arc::new(Schema::new_with_metadata(
            fields,
            file_schema.metadata().clone(),
        ));
        let mut order: Vec<Vec<String>> = Vec::new();
        let mut by_values: HashMap<Vec<String>, Vec<ListingTableUrl>> = HashMap::new();
        for (url, values) in urls.into_iter().zip(values) {
            let values: Vec<String> = kept.iter().map(|&i| values[i].clone()).collect();
            if !by_values.contains_key(&values) {
                order.push(values.clone());
            }
            by_values.entry(values).or_default().push(url);
        }
        let groups = order
            .into_iter()
            .map(|values| {
                let urls = by_values.remove(&values).unwrap_or_default();
                let config = ListingTableConfig::new_with_multi_paths(urls)
                    .with_listing_options(options.clone())
                    .with_schema(Arc::clone(&file_schema));
                Ok((values, Arc::new(ListingTable::try_new(config)?)))
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            schema,
            file_columns: file_schema.fields().len(),
            groups,
        })
    }

    /// The listing tables, each with its partition values.
    pub fn groups(&self) -> &[(Vec<String>, Arc<ListingTable>)] {
        &self.groups
    }

    /// The names of the partition columns.
    pub fn partition_names(&self) -> Vec<&str> {
        self.schema.fields()[self.file_columns..]
            .iter()
            .map(|f| f.name().as_str())
            .collect()
    }

    /// Whether the partition values `values` can pass every one of
    /// `filters` (those on the partition columns alone). A filter that
    /// cannot be evaluated keeps the files.
    fn passes(&self, state: &dyn Session, filters: &[Expr], values: &[String]) -> bool {
        if filters.is_empty() {
            return true;
        }
        let partition_fields: Vec<Arc<Field>> = self.schema.fields()[self.file_columns..].to_vec();
        let schema = Arc::new(Schema::new(partition_fields));
        let columns: Vec<ArrayRef> = values
            .iter()
            .map(|v| {
                let keys = datafusion::arrow::array::UInt16Array::from(vec![0u16]);
                let dict = DictionaryArray::<UInt16Type>::try_new(
                    keys,
                    Arc::new(StringArray::from(vec![v.as_str()])),
                );
                dict.map(|d| Arc::new(d) as ArrayRef)
            })
            .collect::<std::result::Result<_, _>>()
            .unwrap_or_default();
        let Ok(batch) = RecordBatch::try_new(Arc::clone(&schema), columns) else {
            return true;
        };
        let Ok(df_schema) = DFSchema::try_from(Arc::clone(&schema)) else {
            return true;
        };
        filters.iter().all(|filter| {
            let unqualified = filter
                .clone()
                .transform(|e| {
                    Ok(match e {
                        Expr::Column(c) => {
                            Transformed::yes(Expr::Column(Column::new_unqualified(c.name)))
                        }
                        other => Transformed::no(other),
                    })
                })
                .map(|t| t.data);
            let Ok(expr) = unqualified else { return true };
            let Ok(physical) = state.create_physical_expr(expr, &df_schema) else {
                return true;
            };
            let Ok(result) = physical.evaluate(&batch) else {
                return true;
            };
            let Ok(array) = result.into_array(1) else {
                return true;
            };
            match array.as_any().downcast_ref::<BooleanArray>() {
                Some(b) => b.is_valid(0) && b.value(0),
                None => true,
            }
        })
    }
}

#[async_trait]
impl TableProvider for HiveFileTable {
    fn schema(&self) -> SchemaRef {
        Arc::clone(&self.schema)
    }

    fn table_type(&self) -> TableType {
        TableType::Base
    }

    fn supports_filters_pushdown(
        &self,
        filters: &[&Expr],
    ) -> Result<Vec<TableProviderFilterPushDown>> {
        // Each filter is still applied to the rows: the partition filters
        // only skip files, and the file filters are the listing tables'.
        Ok(vec![TableProviderFilterPushDown::Inexact; filters.len()])
    }

    async fn scan(
        &self,
        state: &dyn Session,
        projection: Option<&Vec<usize>>,
        filters: &[Expr],
        limit: Option<usize>,
    ) -> Result<Arc<dyn ExecutionPlan>> {
        let all: Vec<usize> = (0..self.schema.fields().len()).collect();
        let projection = projection.unwrap_or(&all);
        let partitions = self.partition_names();
        let is_partition = |name: &str| partitions.contains(&name);
        let mut partition_filters = Vec::new();
        let mut file_filters = Vec::new();
        for filter in filters {
            let refs = filter.column_refs();
            if refs.is_empty() {
                continue;
            }
            if refs.iter().all(|c| is_partition(&c.name)) {
                partition_filters.push(filter.clone());
            } else if refs.iter().all(|c| !is_partition(&c.name)) {
                file_filters.push(filter.clone());
            }
        }
        // The file columns to read, in the order asked.
        let file_projection: Vec<usize> = projection
            .iter()
            .copied()
            .filter(|&i| i < self.file_columns)
            .collect();
        let projected = Arc::new(self.schema.project(projection)?);
        let mut scans = Vec::new();
        let mut kept = Vec::new();
        for (values, table) in &self.groups {
            if self.passes(state, &partition_filters, values) {
                scans.push(table.scan(state, Some(&file_projection), &file_filters, limit));
                kept.push(values);
            }
        }
        let scans = futures::future::try_join_all(scans).await?;
        let mut inputs: Vec<Arc<dyn ExecutionPlan>> = Vec::with_capacity(scans.len());
        for (scan, values) in scans.into_iter().zip(kept) {
            let mut exprs: Vec<(Arc<dyn PhysicalExpr>, String)> =
                Vec::with_capacity(projection.len());
            for &i in projection {
                let name = self.schema.field(i).name().clone();
                if i < self.file_columns {
                    let at = file_projection
                        .iter()
                        .position(|&f| f == i)
                        .ok_or_else(|| DataFusionError::Internal("lost a file column".into()))?;
                    exprs.push((Arc::new(ColumnExpr::new(&name, at)), name));
                } else {
                    let value = ScalarValue::Dictionary(
                        Box::new(DataType::UInt16),
                        Box::new(ScalarValue::Utf8(Some(
                            values[i - self.file_columns].clone(),
                        ))),
                    );
                    exprs.push((Arc::new(Literal::new(value)), name));
                }
            }
            inputs.push(Arc::new(ProjectionExec::try_new(exprs, scan)?));
        }
        if inputs.is_empty() {
            return Ok(Arc::new(EmptyExec::new(projected)));
        }
        UnionExec::try_new(inputs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partitions_come_from_key_value_directories() {
        let a = "/data/t100/segment/year=2026/month=08/data.parquet";
        let b = "/data/t100/segment/year=2026/month=09/data.parquet";
        assert_eq!(
            hive_segments(a),
            vec![
                ("year".to_string(), "2026".to_string()),
                ("month".to_string(), "08".to_string())
            ]
        );
        let (keys, values) = shared_partitions(&[a, b]).unwrap();
        assert_eq!(keys, ["year", "month"]);
        assert_eq!(values[1], ["2026", "09"]);
        // A value is decoded, and a file name with '=' is not a partition.
        assert_eq!(
            hive_segments("/t/city=New%20York/a=b.parquet"),
            vec![("city".to_string(), "New York".to_string())]
        );
        // Different keys, or none, or a key twice: no shared partitions.
        assert!(shared_partitions(&[a, "/data/year=2026/data.parquet"]).is_none());
        assert!(shared_partitions(&[a, "/data/plain.parquet"]).is_none());
        assert!(shared_partitions(&["/a=1/a=2/x.parquet"]).is_none());
        assert!(shared_partitions(&["/=1/x.parquet"]).is_none());
    }
}
