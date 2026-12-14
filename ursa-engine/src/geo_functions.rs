//! Geographic scalar functions (URSA-134).
//!
//! `haversine(lat1, lon1, lat2, lon2)`: the great-circle distance between two
//! points on the Earth, in kilometres, a `DOUBLE`.
//!
//! - **Arguments** are degrees, latitude first, as DuckDB's spatial extension
//!   orders a point for `ST_Distance_Sphere`. Any number is taken; integers
//!   and decimals are cast to `DOUBLE`.
//! - **The Earth** is a sphere of radius 6371.0088 km, the IUGG mean radius
//!   (R1). DuckDB's `ST_Distance_Sphere(p1, p2)` uses the same radius but
//!   answers in metres: `haversine(…) * 1000` is its value.
//! - **NULL** in any argument gives NULL.
//! - **A latitude beyond ±90** is an error, not a distance: it is most often
//!   a latitude and a longitude given in the wrong order. A longitude may be
//!   any number (190 is -170). NaN gives NaN.
//!
//! The formula is the haversine, `2R·asin(√h)`, with `h` clamped to 1 so that
//! rounding near the antipode cannot ask `asin` for a value above 1.

use std::sync::Arc;

use datafusion::arrow::array::{Array, ArrayRef, Float64Array};
use datafusion::arrow::compute::cast;
use datafusion::arrow::datatypes::DataType;
use datafusion::common::{exec_err, plan_err, Result, ScalarValue};
use datafusion::logical_expr::{
    ColumnarValue, ScalarFunctionArgs, ScalarUDF, ScalarUDFImpl, Signature, Volatility,
};
use datafusion::prelude::SessionContext;

/// The IUGG mean Earth radius, R1, in kilometres.
const EARTH_RADIUS_KM: f64 = 6371.0088;

/// Register the geographic functions on `ctx`.
pub(crate) fn register(ctx: &SessionContext) {
    ctx.register_udf(ScalarUDF::from(Haversine::new()));
}

/// The great-circle distance in kilometres between (`lat1`, `lon1`) and
/// (`lat2`, `lon2`), in degrees, on a sphere of radius [`EARTH_RADIUS_KM`].
/// `Err` names the latitude when one is beyond ±90.
fn haversine_km(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> Result<f64, f64> {
    for lat in [lat1, lat2] {
        if lat.abs() > 90.0 {
            return Err(lat);
        }
    }
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let dp = (lat2 - lat1).to_radians();
    let dl = (lon2 - lon1).to_radians();
    let h = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    Ok(2.0 * EARTH_RADIUS_KM * h.min(1.0).sqrt().asin())
}

#[derive(Debug, PartialEq, Eq, Hash)]
struct Haversine {
    signature: Signature,
}

impl Haversine {
    fn new() -> Self {
        Self {
            signature: Signature::user_defined(Volatility::Immutable),
        }
    }
}

const USAGE: &str = "haversine takes four numbers, in degrees: \
                     haversine(lat1, lon1, lat2, lon2)";

impl ScalarUDFImpl for Haversine {
    fn name(&self) -> &str {
        "haversine"
    }

    fn signature(&self) -> &Signature {
        &self.signature
    }

    fn return_type(&self, _arg_types: &[DataType]) -> Result<DataType> {
        Ok(DataType::Float64)
    }

    fn coerce_types(&self, arg_types: &[DataType]) -> Result<Vec<DataType>> {
        if arg_types.len() != 4 {
            return plan_err!("{USAGE}; got {} arguments", arg_types.len());
        }
        match arg_types
            .iter()
            .find(|ty| !(ty.is_numeric() || ty.is_null()))
        {
            Some(ty) => plan_err!("{USAGE}; got {ty}"),
            None => Ok(vec![DataType::Float64; 4]),
        }
    }

    fn invoke_with_args(&self, args: ScalarFunctionArgs) -> Result<ColumnarValue> {
        if args.args.len() != 4 {
            return exec_err!("{USAGE}");
        }
        let scalar = args
            .args
            .iter()
            .all(|a| matches!(a, ColumnarValue::Scalar(_)));
        let arrays = ColumnarValue::values_to_arrays(&args.args)?;
        let cols = arrays
            .iter()
            .map(|a| {
                let a = cast(a, &DataType::Float64)?;
                Ok(a.as_any()
                    .downcast_ref::<Float64Array>()
                    .expect("cast to Float64 gives a Float64Array")
                    .clone())
            })
            .collect::<Result<Vec<_>>>()?;
        let [lat1, lon1, lat2, lon2] = cols.as_slice() else {
            unreachable!("four arguments, checked above");
        };
        let mut out = Vec::with_capacity(lat1.len());
        for i in 0..lat1.len() {
            if [lat1, lon1, lat2, lon2].iter().any(|c| c.is_null(i)) {
                out.push(None);
                continue;
            }
            match haversine_km(lat1.value(i), lon1.value(i), lat2.value(i), lon2.value(i)) {
                Ok(d) => out.push(Some(d)),
                Err(lat) => {
                    return exec_err!(
                        "haversine: latitude {lat} is beyond ±90 degrees; \
                         the arguments are haversine(lat1, lon1, lat2, lon2), \
                         latitude first"
                    )
                }
            }
        }
        let result: ArrayRef = Arc::new(Float64Array::from(out));
        Ok(if scalar {
            ColumnarValue::Scalar(ScalarValue::try_from_array(&result, 0)?)
        } else {
            ColumnarValue::Array(result)
        })
    }
}
