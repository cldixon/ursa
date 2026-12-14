//! The rule that decides which source columns hold node ids, shared by the
//! SQL engine's index build and its vertex tables: which column types hold
//! node ids, and the one type each canonicalizes to ([`canonical_id_type`]).

use arrow::datatypes::DataType;

/// The canonical Arrow type for a node-id column of type `dt`, or `None` if it
/// cannot hold node ids.
///
/// Any integer type collapses to `Int64` (the fast path), and `Utf8`,
/// `LargeUtf8` and `Utf8View` to `Utf8` (string ids, covering UUID-as-string).
/// A dictionary column (a categorical, or a Parquet file written from one)
/// canonicalizes by its value type.
pub fn canonical_id_type(dt: &DataType) -> Option<DataType> {
    use DataType::*;
    match dt {
        Int8 | Int16 | Int32 | Int64 | UInt8 | UInt16 | UInt32 | UInt64 => Some(Int64),
        Utf8 | LargeUtf8 | Utf8View => Some(Utf8),
        Dictionary(_, value) => canonical_id_type(value),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_types_canonicalize_by_family() {
        let dict = DataType::Dictionary(Box::new(DataType::Int32), Box::new(DataType::LargeUtf8));
        assert_eq!(canonical_id_type(&DataType::UInt8), Some(DataType::Int64));
        assert_eq!(canonical_id_type(&DataType::Utf8View), Some(DataType::Utf8));
        assert_eq!(canonical_id_type(&dict), Some(DataType::Utf8));
        assert_eq!(canonical_id_type(&DataType::Float64), None);
    }
}
