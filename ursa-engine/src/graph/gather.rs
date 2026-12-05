//! Reading a per-node column in another node order: row `i` of the result is
//! row `order[i]` of the column.
//!
//! A relabelled index (#172) computes its columns in its own node order and
//! gives them in the original one, so every per-node result is gathered once.
//! Over tens of millions of nodes Arrow's `take` does that on one core, and
//! needs the order as an Arrow array, a copy of it (URSA-76). The columns a
//! kernel gives (numbers without nulls) and the id column (numbers or
//! strings) are gathered here in chunks, on rayon's threads where there are
//! any, straight from the order; anything else goes to `take`. The rows are
//! the same either way.

use std::sync::Arc;

use datafusion::arrow::array::{
    Array, ArrayRef, ArrowPrimitiveType, AsArray, PrimitiveArray, StringArray, UInt32Array,
};
use datafusion::arrow::buffer::{Buffer, OffsetBuffer, ScalarBuffer};
use datafusion::arrow::compute::take;
use datafusion::arrow::datatypes::{
    DataType, Float32Type, Float64Type, Int32Type, Int64Type, UInt32Type, UInt64Type,
};
use datafusion::error::Result;
#[cfg(not(target_arch = "wasm32"))]
use rayon::prelude::*;

/// The rows gathered by one task: large enough that a task's start costs
/// nothing beside it, small enough that every core has work on a column of a
/// few hundred thousand rows.
const CHUNK: usize = 1 << 16;

/// `column` read in `order`: row `i` is `column`'s row `order[i]`. Every
/// index must be a row of `column` (an index's node order is a permutation
/// of its nodes).
pub(crate) fn column(column: &ArrayRef, order: &[u32]) -> Result<ArrayRef> {
    let gathered = match column.data_type() {
        _ if column.null_count() > 0 => None,
        DataType::Float64 => Some(primitive::<Float64Type>(column, order)),
        DataType::Float32 => Some(primitive::<Float32Type>(column, order)),
        DataType::UInt32 => Some(primitive::<UInt32Type>(column, order)),
        DataType::UInt64 => Some(primitive::<UInt64Type>(column, order)),
        DataType::Int64 => Some(primitive::<Int64Type>(column, order)),
        DataType::Int32 => Some(primitive::<Int32Type>(column, order)),
        DataType::Utf8 => strings(column.as_string::<i32>(), order),
        _ => None,
    };
    match gathered {
        Some(gathered) => Ok(gathered),
        None => Ok(take(
            column.as_ref(),
            &UInt32Array::from(order.to_vec()),
            None,
        )?),
    }
}

/// A column of numbers without nulls, in `order`.
fn primitive<T: ArrowPrimitiveType>(column: &ArrayRef, order: &[u32]) -> ArrayRef {
    let values = column.as_primitive::<T>().values();
    let mut out = vec![T::Native::default(); order.len()];
    let fill = |(out, order): (&mut [T::Native], &[u32])| {
        for (o, &at) in out.iter_mut().zip(order) {
            *o = values[at as usize];
        }
    };
    #[cfg(not(target_arch = "wasm32"))]
    out.par_chunks_mut(CHUNK)
        .zip(order.par_chunks(CHUNK))
        .for_each(fill);
    #[cfg(target_arch = "wasm32")]
    out.chunks_mut(CHUNK)
        .zip(order.chunks(CHUNK))
        .for_each(fill);
    Arc::new(PrimitiveArray::<T>::new(ScalarBuffer::from(out), None))
}

/// A column of strings without nulls, in `order`; `None` if their bytes do
/// not fit a `Utf8` column (they do when `order` is a permutation).
fn strings(column: &StringArray, order: &[u32]) -> Option<ArrayRef> {
    let (offsets, bytes) = (column.value_offsets(), column.value_data());
    let span = |at: u32| (offsets[at as usize] as usize)..(offsets[at as usize + 1] as usize);
    // Where each chunk's bytes go: the sum of the chunks before it.
    let size = |order: &[u32]| order.iter().map(|&at| span(at).len()).sum::<usize>();
    #[cfg(not(target_arch = "wasm32"))]
    let sizes: Vec<usize> = order.par_chunks(CHUNK).map(size).collect();
    #[cfg(target_arch = "wasm32")]
    let sizes: Vec<usize> = order.chunks(CHUNK).map(size).collect();
    let total: usize = sizes.iter().sum();
    i32::try_from(total).ok()?;
    let mut out_offsets = vec![0i32; order.len() + 1];
    let mut out_bytes = vec![0u8; total];
    let mut parts = Vec::with_capacity(sizes.len());
    let (mut rest, mut start) = (&mut out_bytes[..], 0usize);
    for &size in &sizes {
        let (part, after) = rest.split_at_mut(size);
        parts.push((start, part));
        (rest, start) = (after, start + size);
    }
    // One chunk: its values' bytes into `part`, which starts at byte `start`
    // of the column's, and where each value ends.
    let fill = |ends: &mut [i32], order: &[u32], (start, part): (usize, &mut [u8])| {
        let mut at = 0;
        for (end, &row) in ends.iter_mut().zip(order) {
            let value = &bytes[span(row)];
            part[at..at + value.len()].copy_from_slice(value);
            at += value.len();
            *end = (start + at) as i32;
        }
    };
    #[cfg(not(target_arch = "wasm32"))]
    out_offsets[1..]
        .par_chunks_mut(CHUNK)
        .zip(order.par_chunks(CHUNK))
        .zip(parts)
        .for_each(|((ends, order), part)| fill(ends, order, part));
    #[cfg(target_arch = "wasm32")]
    out_offsets[1..]
        .chunks_mut(CHUNK)
        .zip(order.chunks(CHUNK))
        .zip(parts)
        .for_each(|((ends, order), part)| fill(ends, order, part));
    let offsets = OffsetBuffer::new(ScalarBuffer::from(out_offsets));
    // SAFETY: the offsets start at 0, never decrease (`OffsetBuffer::new`
    // checks both) and end at the bytes' length, and each value between two
    // of them is a whole value of `column`, which is valid UTF-8.
    Some(Arc::new(unsafe {
        StringArray::new_unchecked(offsets, Buffer::from_vec(out_bytes), None)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use datafusion::arrow::array::{Float64Array, Int64Array, LargeStringArray};

    /// A permutation of `0..n` that is far from the identity.
    fn order(n: u32) -> Vec<u32> {
        let mut order: Vec<u32> = (0..n).collect();
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        for i in (1..order.len()).rev() {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            order.swap(i, (state % (i as u64 + 1)) as usize);
        }
        order
    }

    fn taken(column: &ArrayRef, order: &[u32]) -> ArrayRef {
        take(column.as_ref(), &UInt32Array::from(order.to_vec()), None).unwrap()
    }

    /// Every kind of column gathers to what `take` gives, over more rows
    /// than one chunk and over none.
    #[test]
    fn a_gathered_column_is_what_take_gives() {
        for n in [0u32, 1, 5, CHUNK as u32, 3 * CHUNK as u32 + 17] {
            let order = order(n);
            let columns: Vec<ArrayRef> = vec![
                Arc::new(Float64Array::from_iter_values(
                    (0..n).map(|i| f64::from(i) * 0.5),
                )),
                Arc::new(UInt32Array::from_iter_values((0..n).map(|i| i ^ 0x55))),
                Arc::new(Int64Array::from_iter_values(
                    (0..n).map(|i| i64::from(i) * 7 - 3),
                )),
                // Strings of every length from none, some of several bytes
                // a character.
                Arc::new(StringArray::from_iter_values(
                    (0..n).map(|i| format!("n{i}é").repeat(i as usize % 4)),
                )),
                // A column with nulls, and a type with no path of its own.
                Arc::new(Float64Array::from_iter(
                    (0..n).map(|i| (i % 3 != 0).then_some(f64::from(i))),
                )),
                Arc::new(LargeStringArray::from_iter_values(
                    (0..n).map(|i| i.to_string()),
                )),
            ];
            for c in &columns {
                let gathered = column(c, &order).unwrap();
                assert_eq!(gathered.as_ref(), taken(c, &order).as_ref(), "{n} rows");
                assert_eq!(gathered.data_type(), c.data_type());
                gathered.to_data().validate_full().unwrap();
            }
        }
    }

    /// A slice of a column is read from its own first row.
    #[test]
    fn a_sliced_column_gathers_from_its_own_rows() {
        let strings: ArrayRef = Arc::new(StringArray::from_iter_values(
            (0..100).map(|i| format!("id-{i}")),
        ));
        let numbers: ArrayRef = Arc::new(Int64Array::from_iter_values(0..100));
        let order = order(40);
        for c in [strings.slice(30, 40), numbers.slice(30, 40)] {
            let gathered = column(&c, &order).unwrap();
            assert_eq!(gathered.as_ref(), taken(&c, &order).as_ref());
        }
    }
}
