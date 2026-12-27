//! A graph operator's rows as batches whose columns of string ids fit a
//! `Utf8` column each (URSA-45).
//!
//! A `Utf8` column's offsets are `i32`, so it holds 2 GiB of strings at most.
//! A graph's distinct ids may take more, and the rows of one result, which
//! repeat ids, more still. The type of a query's `id` column does not depend
//! on its data's size, so where a column would pass 2 GiB the rows are given
//! in several batches instead, cut where they must be. Every operator that
//! gives node ids goes through one of these:
//!
//! - [`GraphRows`], for a result held whole as node numbers: a catalog
//!   function's, a traversal's, a batch of `GRAPH_TABLE` matches. Its rows are
//!   cut first (`IdMap::id_cuts`), and each batch's ids read after, a batch at
//!   a time as the stream above asks for them ([`Ready::stream`]).
//! - [`split`], for an operator that builds a batch of a range of its rows:
//!   it halves a range that does not fit.
//! - [`concat_fitting`], in place of `concat_batches`, which panics where the
//!   strings do not fit.
//!
//! `Utf8View` columns (`ursa.id_output = 'view'`) have no such limit and are
//! never cut. Nothing here costs a result that fits more than a comparison:
//! it is one batch, built as it was.

use std::ops::Range;
use std::sync::Arc;

use datafusion::arrow::array::{
    new_empty_array, Array, ArrayRef, AsArray, DictionaryArray, UInt32Array,
};
use datafusion::arrow::buffer::BooleanBuffer;
use datafusion::arrow::compute::{cast, concat, concat_batches, nullif, take};
use datafusion::arrow::datatypes::{DataType, SchemaRef, UInt32Type};
use datafusion::arrow::error::ArrowError;
use datafusion::arrow::record_batch::{RecordBatch, RecordBatchOptions};
use datafusion::common::ScalarValue;
use datafusion::error::{DataFusionError, Result};
use futures::{StreamExt, TryStreamExt};
use ursa_core::id_map::{limits, Nodes};
use ursa_core::{IdError, IdMap};

use super::index::GraphIndex;

/// One column of a result, as it is held before its rows are cut.
pub(crate) enum Column {
    /// As it is given.
    Array(ArrayRef),
    /// The ids of these nodes, by dense index; null for none.
    Nodes(UInt32Array),
    /// The id of every node of the graph, in original (first-seen) order.
    EveryNode,
    /// Rows `at` of `values`, such as the labels given to a call; null for
    /// none.
    Taken { values: ArrayRef, at: UInt32Array },
}

impl Column {
    /// The ids of `nodes`.
    pub(crate) fn nodes(nodes: Vec<u32>) -> Self {
        Column::Nodes(UInt32Array::from(nodes))
    }
}

/// Where the ids of a result are read.
#[derive(Clone, Copy)]
pub(crate) struct Ids<'a> {
    pub ids: &'a IdMap,
    /// The nodes in original order, if the index was relabelled (#172).
    pub order: Option<&'a [u32]>,
}

impl<'a> Ids<'a> {
    pub(crate) fn of(index: &'a GraphIndex) -> Self {
        Self {
            ids: &index.ids,
            order: index.topology.nodes_in_original_order(),
        }
    }

    /// Rows `rows` of the ids of every node.
    fn every(&self, rows: Range<usize>) -> Nodes<'a> {
        match self.order {
            Some(order) => Nodes::List(&order[rows]),
            None => Nodes::All(rows),
        }
    }

    /// The ids of `nodes`, of type `to`: an id type (`Int64`, `Utf8`), or
    /// what `ursa.id_output` makes of `Utf8`. An error ([`overflows`]) if they
    /// do not fit.
    pub(crate) fn column(&self, nodes: Nodes<'_>, to: &DataType) -> Result<ArrayRef> {
        let ids = match to {
            DataType::Utf8View => match self.ids.view_ids(nodes.clone()) {
                Some(views) => return Ok(Arc::new(views)),
                None => self.ids.user_ids(nodes),
            },
            // Each row its own value: a node is one row of a result that
            // gives a dictionary.
            DataType::Dictionary(..) if self.ids.user_type() == DataType::Utf8 => {
                let n = number(nodes.len())?;
                let values = self.ids.user_ids(nodes).map_err(id_error)?;
                let keys = UInt32Array::from_iter_values(0..n);
                return Ok(Arc::new(DictionaryArray::<UInt32Type>::try_new(
                    keys, values,
                )?));
            }
            _ => self.ids.user_ids(nodes),
        };
        as_type(ids.map_err(id_error)?, to)
    }

    /// The id of every node, of type `to`, where they fit one column: under
    /// `Dictionary` the index's own ids, with each row's node number as its
    /// key (URSA-78).
    fn every_whole(&self, rows: usize, to: &DataType) -> Result<ArrayRef> {
        let ids = self.ids.user_id_array();
        match (to, self.order) {
            (DataType::Dictionary(..), order) if ids.data_type() == &DataType::Utf8 => {
                let keys = match order {
                    Some(order) => UInt32Array::from(order.to_vec()),
                    None => UInt32Array::from_iter_values(0..number(rows)?),
                };
                Ok(Arc::new(DictionaryArray::<UInt32Type>::try_new(keys, ids)?))
            }
            (DataType::Utf8 | DataType::Int64, Some(order)) if ids.data_type() == to => {
                super::gather::column(&ids, order)
            }
            _ => self.column(self.every(0..rows), to),
        }
    }
}

fn number(n: usize) -> Result<u32> {
    u32::try_from(n).map_err(|_| DataFusionError::Internal("more nodes than u32 numbers".into()))
}

/// `array` as `data_type`: a string column may be given as another type of
/// string.
pub(crate) fn as_type(array: ArrayRef, data_type: &DataType) -> Result<ArrayRef> {
    match array.data_type() == data_type {
        true => Ok(array),
        false => Ok(cast(&array, data_type)?),
    }
}

/// A result, whose rows can be given in several batches.
pub(crate) struct GraphRows {
    schema: SchemaRef,
    rows: usize,
    columns: Vec<Column>,
}

/// Rows whose sizes are summed as their ids are read, rather than before.
const FEW_ROWS: usize = 1 << 15;

impl GraphRows {
    /// `rows` rows of `columns`, one per field of `schema`.
    pub(crate) fn new(schema: SchemaRef, rows: usize, columns: Vec<Column>) -> Self {
        Self {
            schema,
            rows,
            columns,
        }
    }

    /// The rows of each batch, in order: one of all of them, unless a column
    /// of strings does not fit it.
    fn cuts(&self, ids: Ids<'_>) -> Vec<Range<usize>> {
        let bounded = |i: usize| {
            let to = self.schema.field(i).data_type();
            matches!(to, DataType::Utf8 | DataType::Dictionary(..))
        };
        let given = || {
            let columns = self.columns.iter().enumerate();
            columns.filter(|(i, _)| bounded(*i)).map(|(_, c)| c)
        };
        let nodes: Vec<Nodes<'_>> = given()
            .filter_map(|c| match c {
                Column::Nodes(nodes) => Some(Nodes::List(nodes.values())),
                Column::EveryNode => Some(ids.every(0..self.rows)),
                Column::Array(_) | Column::Taken { .. } => None,
            })
            .collect();
        let mut cuts = ids.ids.id_cuts(self.rows, &nodes);
        for column in given() {
            if let Column::Taken { values, at } = column {
                if let Some(length) = lengths(values) {
                    let row = |r: usize| match at.is_null(r) {
                        true => 0,
                        false => length(at.value(r) as usize),
                    };
                    cuts = cuts.into_iter().flat_map(|c| cut(c, &row)).collect();
                }
            }
        }
        cuts
    }

    /// Rows `rows` as a batch.
    fn batch(&self, rows: Range<usize>, ids: Ids<'_>) -> Result<RecordBatch> {
        let columns = self
            .columns
            .iter()
            .enumerate()
            .map(|(i, c)| c.build(rows.clone(), self.schema.field(i).data_type(), ids))
            .collect::<Result<Vec<_>>>()?;
        batch_of(&self.schema, rows.len(), columns)
    }

    /// Every row as one batch, which they fit. What a column was held as is
    /// dropped once it is built.
    fn whole(self, ids: Ids<'_>) -> Result<RecordBatch> {
        let columns = self
            .columns
            .into_iter()
            .enumerate()
            .map(|(i, c)| {
                let to = self.schema.field(i).data_type();
                match c {
                    Column::Array(array) => Ok(array),
                    Column::EveryNode => ids.every_whole(self.rows, to),
                    c => c.build(0..self.rows, to, ids),
                }
            })
            .collect::<Result<Vec<_>>>()?;
        batch_of(&self.schema, self.rows, columns)
    }

    /// The result's batches, the first of them built: called where the work
    /// may block, with the index the rows are of.
    pub(crate) fn ready(self, index: &Arc<GraphIndex>) -> Result<Ready> {
        let cuts = self.cuts(Ids::of(index));
        Ok(match cuts.len() {
            1 => Ready::Whole(self.whole(Ids::of(index))?),
            _ => Ready::Cut {
                rows: Arc::new(self),
                cuts,
                index: Arc::clone(index),
            },
        })
    }

    /// The result's batches, all built: for a result of few rows, such as one
    /// batch of an operator's matches.
    pub(crate) fn batches(&self, ids: Ids<'_>) -> Result<Vec<RecordBatch>> {
        if self.rows <= FEW_ROWS && !self.takes_too_much() {
            match self.batch(0..self.rows, ids) {
                Err(e) if overflows(&e) => {}
                batch => return Ok(vec![batch?]),
            }
        }
        let cuts = self.cuts(ids);
        cuts.into_iter().map(|c| self.batch(c, ids)).collect()
    }

    /// Whether a [`Column::Taken`] of strings does not fit: `take` knows the
    /// limit of the offsets only.
    fn takes_too_much(&self) -> bool {
        self.columns.iter().any(|c| match c {
            Column::Taken { values, at } => lengths(values).is_some_and(|length| {
                let rows = at.iter().flatten();
                rows.map(|r| length(r as usize)).sum::<usize>() > limits::batch()
            }),
            _ => false,
        })
    }

    /// Every row as one batch: for a caller that has no use for several.
    pub(crate) fn one(self, ids: Ids<'_>) -> Result<RecordBatch> {
        match self.cuts(ids).len() {
            1 => self.whole(ids),
            _ => Err(id_error(IdError::IdBytesOverflow)),
        }
    }
}

impl Column {
    /// Rows `rows`, of type `to`.
    fn build(&self, rows: Range<usize>, to: &DataType, ids: Ids<'_>) -> Result<ArrayRef> {
        match self {
            Column::Array(array) => Ok(array.slice(rows.start, rows.len())),
            Column::EveryNode => ids.column(ids.every(rows), to),
            Column::Nodes(nodes) => {
                let column = ids.column(Nodes::List(&nodes.values()[rows.clone()]), to)?;
                Ok(match nodes.nulls().filter(|n| n.null_count() > 0) {
                    None => column,
                    Some(nulls) => {
                        let nulls = nulls.slice(rows.start, rows.len());
                        let is_null: BooleanBuffer = !nulls.inner();
                        nullif(&column, &is_null.into())?
                    }
                })
            }
            Column::Taken { values, at } => as_type(
                take(values.as_ref(), &at.slice(rows.start, rows.len()), None)?,
                to,
            ),
        }
    }
}

fn batch_of(schema: &SchemaRef, rows: usize, columns: Vec<ArrayRef>) -> Result<RecordBatch> {
    // A batch of no column still has its rows (`count(*)`).
    let options = RecordBatchOptions::new().with_row_count(Some(rows));
    Ok(RecordBatch::try_new_with_options(
        Arc::clone(schema),
        columns,
        &options,
    )?)
}

/// A result ready to be given.
pub(crate) enum Ready {
    /// One batch: every result whose ids fit.
    Whole(RecordBatch),
    /// Several, each built when it is asked for, so that one is held at a
    /// time.
    Cut {
        rows: Arc<GraphRows>,
        cuts: Vec<Range<usize>>,
        index: Arc<GraphIndex>,
    },
}

impl Ready {
    /// The batches, sliced to `rows` rows at most ([`super::exec::sliced`]).
    pub(crate) fn stream(
        self,
        rows: usize,
    ) -> impl futures::Stream<Item = Result<RecordBatch>> + Send {
        use futures::future::Either;
        let (held, cuts, index) = match self {
            Ready::Whole(batch) => return Either::Left(super::exec::sliced(batch, rows)),
            Ready::Cut { rows, cuts, index } => (rows, cuts, index),
        };
        Either::Right(
            futures::stream::iter(cuts)
                .then(move |cut| {
                    let (held, index) = (Arc::clone(&held), Arc::clone(&index));
                    async move {
                        crate::run_blocking(move || held.batch(cut, Ids::of(&index)))
                            .await
                            .map_err(|e| {
                                DataFusionError::Execution(format!(
                                    "reading a graph result's ids failed: {e}"
                                ))
                            })?
                    }
                })
                .map_ok(move |batch| super::exec::sliced(batch, rows))
                .try_flatten(),
        )
    }
}

/// The length of each row of a column of strings, `None` for another type.
fn lengths(values: &ArrayRef) -> Option<Box<dyn Fn(usize) -> usize + '_>> {
    Some(match values.data_type() {
        DataType::Utf8 => {
            let values = values.as_string::<i32>();
            Box::new(|r| values.value_length(r) as usize)
        }
        DataType::LargeUtf8 => {
            let values = values.as_string::<i64>();
            Box::new(|r| values.value_length(r) as usize)
        }
        DataType::Utf8View => {
            // The length is the low half of a view's first word.
            let views = values.as_string_view().views();
            Box::new(|r| views[r] as u32 as usize)
        }
        _ => return None,
    })
}

/// `rows` cut so that no part's lengths are more than fits one column.
fn cut(rows: Range<usize>, length: &dyn Fn(usize) -> usize) -> Vec<Range<usize>> {
    let most = limits::batch();
    let (mut cuts, mut start, mut held) = (Vec::new(), rows.start, 0usize);
    for row in rows.clone() {
        let more = length(row);
        if row > start && held + more > most {
            cuts.push(start..row);
            (start, held) = (row, 0);
        }
        held += more;
    }
    cuts.push(start..rows.end);
    cuts
}

/// `e` as an error of the engine's, which [`overflows`] knows.
pub(crate) fn id_error(e: IdError) -> DataFusionError {
    DataFusionError::External(Box::new(e))
}

/// Whether `e` says that a column of strings does not fit its offsets.
fn overflows(e: &DataFusionError) -> bool {
    match e {
        DataFusionError::External(e) => {
            matches!(e.downcast_ref(), Some(IdError::IdBytesOverflow))
        }
        DataFusionError::ArrowError(e, _) => matches!(**e, ArrowError::OffsetOverflowError(_)),
        _ => false,
    }
}

/// `build` of `rows`, as batches appended to `out`: one, or where its strings
/// do not fit, one of each half, and so on. A row that does not fit alone is
/// an error.
pub(crate) fn split(
    rows: Range<usize>,
    build: &mut dyn FnMut(Range<usize>) -> Result<RecordBatch>,
    out: &mut Vec<RecordBatch>,
) -> Result<()> {
    match build(rows.clone()) {
        Ok(batch) => out.push(batch),
        Err(e) if overflows(&e) => {
            if rows.len() <= 1 {
                return Err(DataFusionError::Execution(
                    "in GRAPH_TABLE: one row's node ids are more than 2 GiB".into(),
                ));
            }
            let middle = rows.start + rows.len() / 2;
            split(rows.start..middle, build, out)?;
            split(middle..rows.end, build, out)?;
        }
        Err(e) => return Err(e),
    }
    Ok(())
}

/// `batches`, of `schema`, joined into as few as their strings fit.
pub(crate) fn concat_fitting(
    schema: &SchemaRef,
    batches: Vec<RecordBatch>,
) -> Result<Vec<RecordBatch>> {
    let mut out = Vec::new();
    let mut group: Vec<RecordBatch> = Vec::new();
    let mut held: Vec<usize> = Vec::new();
    let mut close = |group: &mut Vec<RecordBatch>| -> Result<()> {
        match group.len() {
            0 | 1 => out.append(group),
            _ => out.push(concat_batches(schema, group.iter())?),
        }
        group.clear();
        Ok(())
    };
    for batch in batches {
        let mut sizes = Vec::new();
        batch
            .columns()
            .iter()
            .for_each(|c| string_bytes(c.as_ref(), &mut sizes));
        let fits = held
            .iter()
            .zip(&sizes)
            .all(|(h, s)| h + s <= limits::batch());
        if group.is_empty() || !fits {
            close(&mut group)?;
            held = sizes;
        } else {
            held.iter_mut().zip(sizes).for_each(|(h, s)| *h += s);
        }
        group.push(batch);
    }
    close(&mut group)?;
    Ok(out)
}

/// `batch` with its columns as `schema` has them: in several batches where
/// strings held as views or under `i64` offsets do not fit a `Utf8` column.
pub(crate) fn batches_as(schema: &SchemaRef, batch: &RecordBatch) -> Result<Vec<RecordBatch>> {
    let mut cuts: Vec<Range<usize>> = std::iter::once(0..batch.num_rows()).collect();
    for (column, field) in batch.columns().iter().zip(schema.fields()) {
        let to = field.data_type();
        if to != &DataType::Utf8 || column.data_type() == to {
            continue;
        }
        if let Some(length) = lengths(column) {
            // A null's length may be anything within its bytes.
            let row = |r: usize| match column.is_null(r) {
                true => 0,
                false => length(r),
            };
            cuts = cuts.into_iter().flat_map(|c| cut(c, &row)).collect();
        }
    }
    let part = |rows: Range<usize>| {
        let columns = batch.columns().iter().zip(schema.fields());
        let columns = columns
            .map(|(c, field)| as_type(c.slice(rows.start, rows.len()), field.data_type()))
            .collect::<Result<Vec<_>>>()?;
        batch_of(schema, rows.len(), columns)
    };
    cuts.into_iter().map(part).collect()
}

/// How many rows that each hold `row`'s strings fit a batch: one at least.
pub(crate) fn rows_fitting(row: &RecordBatch) -> usize {
    let mut sizes = Vec::new();
    row.columns()
        .iter()
        .for_each(|c| string_bytes(c.as_ref(), &mut sizes));
    let longest = sizes.into_iter().max().unwrap_or(0).max(1);
    (limits::batch() / longest).max(1)
}

/// The bytes of each array of strings (or bytes) under `i32` offsets in
/// `array`, itself or in its lists and structs, in a fixed order.
fn string_bytes(array: &dyn Array, out: &mut Vec<usize>) {
    let span = |offsets: &[i32]| (offsets[offsets.len() - 1] - offsets[0]) as usize;
    match array.data_type() {
        DataType::Utf8 => out.push(span(array.as_string::<i32>().value_offsets())),
        DataType::Binary => out.push(span(array.as_binary::<i32>().value_offsets())),
        DataType::List(_) => {
            let list = array.as_list::<i32>();
            let first = list.value_offsets()[0] as usize;
            let values = list.values().slice(first, span(list.value_offsets()));
            string_bytes(values.as_ref(), out);
        }
        DataType::Struct(_) => {
            let children = array.as_struct().columns();
            children.iter().for_each(|c| string_bytes(c.as_ref(), out));
        }
        DataType::Dictionary(..) => {
            string_bytes(array.as_any_dictionary().values().as_ref(), out);
        }
        _ => {}
    }
}

/// `columns`, all of type `to`, as one column: of `LargeUtf8` where they are
/// `Utf8` and more than one `Utf8` column holds. For ids (or labels) an
/// operator reads and does not give out as they are.
pub(crate) fn concat_wide(columns: &[ArrayRef], to: &DataType) -> Result<ArrayRef> {
    if columns.is_empty() {
        return Ok(new_empty_array(to));
    }
    let mut sizes = Vec::new();
    columns
        .iter()
        .for_each(|c| string_bytes(c.as_ref(), &mut sizes));
    let wide: Vec<ArrayRef>;
    let columns = match sizes.iter().sum::<usize>() > limits::batch() && to == &DataType::Utf8 {
        true => {
            wide = columns
                .iter()
                .map(|c| cast(c, &DataType::LargeUtf8))
                .collect::<std::result::Result<_, _>>()?;
            &wide
        }
        false => columns,
    };
    let refs: Vec<&dyn Array> = columns.iter().map(|c| c.as_ref()).collect();
    Ok(concat(&refs)?)
}

/// The key at `row` of `keys`, the same value whether they are `Utf8` or, from
/// [`concat_wide`], `LargeUtf8`.
pub(crate) fn key_at(keys: &ArrayRef, row: usize) -> Result<ScalarValue> {
    Ok(match ScalarValue::try_from_array(keys.as_ref(), row)? {
        ScalarValue::LargeUtf8(key) => ScalarValue::Utf8(key),
        key => key,
    })
}
