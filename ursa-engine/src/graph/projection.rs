//! Which columns of its result a graph operator gives (URSA-76).
//!
//! A graph function's logical node has every column of its result. Often the
//! query reads few of them: `count(*)` reads none, `count(DISTINCT
//! component)` one, and a per-node result's `id` column, tens of millions of
//! strings on a large graph, is then built for nothing. DataFusion's
//! `ProjectionPushdown` offers the projection above an operator to it
//! (`ExecutionPlan::try_swapping_with_projection`): the logical optimizer
//! puts one above a node whose parent reads fewer columns than it has, and
//! the physical rule moves one down through a sort, a limit or a
//! repartition. A graph operator takes the offer with [`swap`]: it keeps the
//! columns the projection reads, in its own order, as [`Columns`], and builds
//! no other. What the operator computes is the same (a kernel runs whether
//! its column is read or not, so an error or a notice of its is not lost);
//! only the building of an unread column's array is skipped. The rows, their
//! order and the values of the columns kept are unchanged.

use std::fmt;
use std::sync::Arc;

use datafusion::arrow::array::{ArrayRef, UInt32Array};
use datafusion::arrow::datatypes::{DataType, Field, Schema, SchemaRef};
use datafusion::arrow::record_batch::{RecordBatch, RecordBatchOptions};
use datafusion::common::tree_node::{Transformed, TransformedResult, TreeNode};
use datafusion::error::{DataFusionError, Result};
use datafusion::physical_expr::expressions::Column;
use datafusion::physical_expr::utils::collect_columns;
use datafusion::physical_expr::PhysicalExpr;
use datafusion::physical_plan::projection::{ProjectionExec, ProjectionExpr};
use datafusion::physical_plan::ExecutionPlan;

use super::id_batches::{self, GraphRows};

/// The columns of a graph operator's result that it gives.
#[derive(Debug, Clone)]
pub(crate) struct Columns {
    /// The whole result's schema.
    full: SchemaRef,
    /// The columns given, as indexes into `full` in its order; `None` for
    /// all of them.
    kept: Option<Vec<usize>>,
    /// The schema of the columns given.
    schema: SchemaRef,
    /// Whether the `id` column, if given, is given as each node's number
    /// (its row in the whole result, `UInt32`) in place of its id, for
    /// [`super::late_ids`] to turn into ids after a limit.
    node_numbers: bool,
    /// Whether each row's number in the whole result is given too, as a
    /// last column, for [`super::tie_order`] to settle the ties of a top-k
    /// sort by.
    row_numbers: bool,
}

impl Columns {
    /// Every column of `full`.
    pub(crate) fn all(full: SchemaRef) -> Self {
        Self {
            schema: Arc::clone(&full),
            full,
            kept: None,
            node_numbers: false,
            row_numbers: false,
        }
    }

    /// Whether the `id` column (column 0 of a per-node result) is given as
    /// node numbers ([`Self::with_node_numbers`]).
    pub(crate) fn node_numbers(&self) -> bool {
        self.node_numbers
    }

    /// These columns, with column 0 of the whole result, which must be
    /// given, as node numbers: a `UInt32` column of the same name and no
    /// nulls.
    pub(crate) fn with_node_numbers(&self) -> Result<Self> {
        let mut fields: Vec<_> = self.schema.fields().iter().cloned().collect();
        let id = &fields[0];
        fields[0] = Arc::new(
            Field::new(id.name(), DataType::UInt32, false).with_metadata(id.metadata().clone()),
        );
        Ok(Self {
            schema: Arc::new(Schema::new_with_metadata(
                fields,
                self.schema.metadata().clone(),
            )),
            full: Arc::clone(&self.full),
            kept: self.kept.clone(),
            node_numbers: true,
            row_numbers: self.row_numbers,
        })
    }

    /// Whether each row's number is given as a last column
    /// ([`Self::with_row_numbers`]).
    pub(crate) fn row_numbers(&self) -> bool {
        self.row_numbers
    }

    /// These columns, then each row's number in the whole result: a
    /// `UInt32` column named [`super::tie_order::ROW`], with no nulls.
    pub(crate) fn with_row_numbers(&self) -> Self {
        let mut fields: Vec<_> = self.schema.fields().iter().cloned().collect();
        fields.push(Arc::new(super::tie_order::row_field()));
        Self {
            schema: Arc::new(Schema::new_with_metadata(
                fields,
                self.schema.metadata().clone(),
            )),
            full: Arc::clone(&self.full),
            kept: self.kept.clone(),
            node_numbers: self.node_numbers,
            row_numbers: true,
        }
    }

    /// The schema of the columns given.
    pub(crate) fn schema(&self) -> &SchemaRef {
        &self.schema
    }

    /// The whole result's schema.
    pub(crate) fn full(&self) -> &SchemaRef {
        &self.full
    }

    /// Whether column `column` of the whole result is given.
    pub(crate) fn has(&self, column: usize) -> bool {
        match &self.kept {
            None => column < self.full.fields().len(),
            Some(kept) => kept.binary_search(&column).is_ok(),
        }
    }

    /// Where each of these columns is among `other`'s, columns of the same
    /// result; `None` if one is not.
    pub(crate) fn within(&self, other: &Self) -> Option<Vec<usize>> {
        self.indices()
            .map(|c| other.indices().position(|o| o == c))
            .collect()
    }

    /// These columns and `other`'s, of the same result.
    pub(crate) fn union(&self, other: &Self) -> Result<Self> {
        let all: Vec<usize> = (0..self.full.fields().len())
            .filter(|&c| self.has(c) || other.has(c))
            .collect();
        Self::all(Arc::clone(&self.full)).narrowed(&all)
    }

    /// The columns given, as indexes into the whole result.
    pub(crate) fn indices(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.full.fields().len()).filter(|&c| self.has(c))
    }

    /// These columns, without those not in `used` (indexes into
    /// [`Self::schema`], ascending and distinct).
    pub(crate) fn narrowed(&self, used: &[usize]) -> Result<Self> {
        let kept: Vec<usize> = match &self.kept {
            None => used.to_vec(),
            Some(kept) => used.iter().map(|&i| kept[i]).collect(),
        };
        Ok(Self {
            schema: Arc::new(self.full.project(&kept)?),
            full: Arc::clone(&self.full),
            kept: Some(kept),
            node_numbers: false,
            row_numbers: false,
        })
    }

    /// Each of `rows` rows' number, if these columns have it.
    fn numbers(&self, rows: usize) -> Result<Option<ArrayRef>> {
        if !self.row_numbers {
            return Ok(None);
        }
        let n = u32::try_from(rows)
            .map_err(|_| DataFusionError::Internal("more rows than u32 numbers".into()))?;
        Ok(Some(Arc::new(UInt32Array::from_iter_values(0..n))))
    }

    /// `rows` rows of the columns given, to be given out in as many batches
    /// as their node ids take (URSA-45): `column(i)` is column `i` of the
    /// whole result, asked for as [`Self::batch`] asks.
    pub(crate) fn rows(
        &self,
        rows: usize,
        column: impl FnMut(usize) -> Result<id_batches::Column>,
    ) -> Result<GraphRows> {
        let mut columns = self.indices().map(column).collect::<Result<Vec<_>>>()?;
        columns.extend(self.numbers(rows)?.map(id_batches::Column::Array));
        Ok(GraphRows::new(Arc::clone(&self.schema), rows, columns))
    }

    /// A batch of `rows` rows of the columns given: `column(i)` builds
    /// column `i` of the whole result, and is asked for the given ones only,
    /// in order; then the row numbers, if given.
    pub(crate) fn batch(
        &self,
        rows: usize,
        column: impl FnMut(usize) -> Result<ArrayRef>,
    ) -> Result<RecordBatch> {
        let mut columns = self.indices().map(column).collect::<Result<Vec<_>>>()?;
        columns.extend(self.numbers(rows)?);
        // A batch of no column still has its rows (`count(*)`).
        let options = RecordBatchOptions::new().with_row_count(Some(rows));
        Ok(RecordBatch::try_new_with_options(
            Arc::clone(&self.schema),
            columns,
            &options,
        )?)
    }
}

/// `, projection=[a, b]` for an operator's `EXPLAIN` line when it does not
/// give every column; nothing when it does.
///
/// Then `, node_numbers=[id]` when the `id` column is given as node numbers,
/// and `, row_numbers=[__ursa_row]` when each row's number is given too.
impl fmt::Display for Columns {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if self.kept.is_some() {
            // The result's columns: not the row numbers, said after.
            let given = self.schema.fields().len() - usize::from(self.row_numbers);
            let names: Vec<&str> = self.schema.fields()[..given]
                .iter()
                .map(|field| field.name().as_str())
                .collect();
            write!(f, ", projection=[{}]", names.join(", "))?;
        }
        if self.node_numbers {
            write!(f, ", node_numbers=[{}]", self.schema.field(0).name())?;
        }
        if self.row_numbers {
            write!(f, ", row_numbers=[{}]", super::tie_order::ROW)?;
        }
        Ok(())
    }
}

/// `ExecutionPlan::try_swapping_with_projection` for a graph operator that
/// gives `columns`: if `projection`, which is above it, reads fewer, the
/// operator giving only those (`narrow` makes it), under the projection
/// written over them, or alone if the projection then only names the
/// operator's columns in order. `None` if the projection reads every column.
pub(crate) fn swap(
    projection: &ProjectionExec,
    columns: &Columns,
    narrow: impl FnOnce(Columns) -> Arc<dyn ExecutionPlan>,
) -> Result<Option<Arc<dyn ExecutionPlan>>> {
    let width = columns.schema().fields().len();
    let mut used: Vec<usize> = projection
        .expr()
        .iter()
        .flat_map(|e| collect_columns(&e.expr))
        .map(|c| c.index())
        .collect();
    used.sort_unstable();
    used.dedup();
    if used.len() >= width || used.last().is_some_and(|&i| i >= width) {
        return Ok(None);
    }
    let operator = narrow(columns.narrowed(&used)?);
    let exprs = projection
        .expr()
        .iter()
        .map(|e| {
            let expr = Arc::clone(&e.expr)
                .transform(|expr| {
                    let Some(column) = expr.downcast_ref::<Column>() else {
                        return Ok(Transformed::no(expr));
                    };
                    let at = used
                        .binary_search(&column.index())
                        .expect("collected above");
                    let moved: Arc<dyn PhysicalExpr> = Arc::new(Column::new(column.name(), at));
                    Ok(Transformed::yes(moved))
                })
                .data()?;
            Ok(ProjectionExpr {
                expr,
                alias: e.alias.clone(),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let above = ProjectionExec::try_new(exprs, Arc::clone(&operator))?;
    // The plan above was made for the projection's schema.
    if above.schema() != projection.schema() {
        return Ok(None);
    }
    let in_order = above.expr().iter().enumerate().all(|(i, e)| {
        e.expr
            .downcast_ref::<Column>()
            .is_some_and(|c| c.index() == i && c.name() == e.alias)
    });
    Ok(Some(
        if in_order && above.expr().len() == used.len() && above.schema() == operator.schema() {
            operator
        } else {
            Arc::new(above)
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use datafusion::arrow::array::{Array, Int64Array};
    use datafusion::arrow::datatypes::{DataType, Field, Schema};

    /// Narrowing twice keeps the columns of the whole result both name, a
    /// batch builds those alone, in the result's order, and one of no column
    /// keeps its rows.
    #[test]
    fn columns_narrow_to_the_columns_of_the_whole_result() {
        let field = |name: &str| Field::new(name, DataType::Int64, false);
        let full = Arc::new(Schema::new(vec![
            field("a"),
            field("b"),
            field("c"),
            field("d"),
        ]));
        let all = Columns::all(Arc::clone(&full));
        assert_eq!(all.to_string(), "");
        assert!(all.has(3) && !all.has(4));
        // b, c, d; then c and d of those.
        let some = all.narrowed(&[1, 2, 3]).unwrap().narrowed(&[1, 2]).unwrap();
        assert_eq!(some.to_string(), ", projection=[c, d]");
        assert_eq!(some.full(), &full);
        assert_eq!(
            (0..5).map(|i| some.has(i)).collect::<Vec<_>>(),
            [false, false, true, true, false]
        );
        let mut asked = Vec::new();
        let batch = some
            .batch(2, |i| {
                asked.push(i);
                Ok(Arc::new(Int64Array::from(vec![i as i64; 2])))
            })
            .unwrap();
        assert_eq!(asked, [2, 3]);
        assert_eq!(batch.schema(), *some.schema());
        assert_eq!(batch.column(1).len(), 2);
        let none = some.narrowed(&[]).unwrap();
        assert_eq!(none.to_string(), ", projection=[]");
        let batch = none.batch(7, |_| unreachable!("no column")).unwrap();
        assert_eq!((batch.num_columns(), batch.num_rows()), (0, 7));
    }

    /// Row numbers come last, numbered from 0, and are not among the
    /// columns `EXPLAIN` lists as the result's (URSA-108).
    #[test]
    fn row_numbers_are_a_last_column() {
        let full = Arc::new(Schema::new(vec![
            Field::new("a", DataType::Int64, false),
            Field::new("b", DataType::Int64, false),
        ]));
        let numbered = Columns::all(Arc::clone(&full))
            .narrowed(&[1])
            .unwrap()
            .with_row_numbers();
        assert!(numbered.row_numbers());
        assert_eq!(
            numbered.to_string(),
            ", projection=[b], row_numbers=[__ursa_row]"
        );
        let batch = numbered
            .batch(3, |_| Ok(Arc::new(Int64Array::from(vec![7; 3]))))
            .unwrap();
        assert_eq!(batch.schema(), *numbered.schema());
        let rows = batch.column(1).as_any().downcast_ref::<UInt32Array>();
        assert_eq!(rows.unwrap().values(), &[0, 1, 2]);
    }
}
