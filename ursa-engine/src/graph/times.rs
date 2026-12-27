//! The times of `temporal_reach` and `earliest_arrival` (URSA-197): the edge
//! columns that hold them, the constants they are compared with, and their
//! way through the engine and back.
//!
//! A time is a number, a date, a timestamp or a time of day. Inside the
//! engine each is an `i64` **tick** that orders as the times do: an integer's
//! own value, a date's or a timestamp's number of days, seconds, ...,
//! nanoseconds, and a float's bits put in order ([`tick_of_float`]). Every
//! tick is exact, where a nanosecond timestamp as an `f64` would not be.
//!
//! An edge column of ticks travels the way a weight column does (read with
//! the edge rows, kept on the index, stored with it on disk), whose values
//! are `f64`s: a tick is carried as the `f64` of its bits ([`carried`]) and
//! read back with [`tick`]. The columns are named apart
//! ([`super::node::time_column`]), so one expression used as a weight and as
//! a time is two columns, never one read both ways.

use std::sync::Arc;

use datafusion::arrow::array::{Array, ArrayRef, AsArray, Float64Array, Int64Array};
use datafusion::arrow::compute::{cast, cast_with_options, CastOptions};
use datafusion::arrow::datatypes::{DataType, Float64Type, Int64Type, TimeUnit};
use datafusion::common::ScalarValue;
use datafusion::error::{DataFusionError, Result};
use datafusion::logical_expr::type_coercion::binary::comparison_coercion;

use super::functions::plan;

/// The kinds of time, which do not mix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Number,
    /// A date or a timestamp.
    Calendar,
    TimeOfDay,
}

fn kind(t: &DataType) -> Option<Kind> {
    match t {
        t if t.is_numeric() => Some(Kind::Number),
        DataType::Date32 | DataType::Date64 | DataType::Timestamp(..) => Some(Kind::Calendar),
        DataType::Time32(_) | DataType::Time64(_) => Some(Kind::TimeOfDay),
        _ => None,
    }
}

/// The type an expression of type `t` is read as when it is a time: its own,
/// `Float64` for a decimal, or `Time64` for a `Time32`, which Arrow does not
/// cast to `Int64`. `None` for a type that is no time.
pub(super) fn read_as(t: &DataType) -> Option<DataType> {
    kind(t).map(|_| match t {
        t if t.is_decimal() || *t == DataType::Float16 => DataType::Float64,
        DataType::Time32(_) => DataType::Time64(TimeUnit::Microsecond),
        t => t.clone(),
    })
}

/// The one type the times of types `a` and `b` ([`read_as`]) are read as, so
/// that one is compared with the other; `None` if they do not compare.
pub(super) fn common(a: &DataType, b: &DataType) -> Option<DataType> {
    match (kind(a)?, kind(b)?) {
        (x, y) if x != y => None,
        _ if a == b => Some(a.clone()),
        (Kind::Number, _) if a.is_integer() && b.is_integer() => Some(DataType::Int64),
        (Kind::Number, _) => Some(DataType::Float64),
        (Kind::Calendar, _) => comparison_coercion(a, b),
        (Kind::TimeOfDay, _) => Some(DataType::Time64(TimeUnit::Nanosecond)),
    }
}

/// A finite float as a tick: ticks order as their floats do, and 0.0 and -0.0
/// are one.
fn tick_of_float(x: f64) -> i64 {
    flip((x + 0.0).to_bits() as i64)
}

fn float_of_tick(t: i64) -> f64 {
    f64::from_bits(flip(t) as u64)
}

/// The step of `f64::total_cmp`, its own inverse: a negative float's bits
/// other than the sign are reversed.
fn flip(bits: i64) -> i64 {
    bits ^ (((bits >> 63) as u64) >> 1) as i64
}

fn carried(tick: i64) -> f64 {
    f64::from_bits(tick as u64)
}

/// The tick an edge column of times carries.
pub(super) fn tick(carried: f64) -> i64 {
    carried.to_bits() as i64
}

/// Append one chunk of a time expression's values to `out`, as ticks: no
/// nulls, as for a weight, and no NaN or infinity.
pub(super) fn extend_ticks(column: &ArrayRef, out: &mut Vec<f64>) -> Result<()> {
    if column.null_count() > 0 {
        return Err(DataFusionError::Execution(
            "time expression produced a null value; times must be non-null".into(),
        ));
    }
    if column.data_type().is_floating() {
        let column = cast(column, &DataType::Float64)?;
        for &x in column.as_primitive::<Float64Type>().values() {
            if !x.is_finite() {
                return Err(DataFusionError::Execution(format!(
                    "time expression produced {x}; times must be finite numbers"
                )));
            }
            out.push(carried(tick_of_float(x)));
        }
        return Ok(());
    }
    // A UInt64 past Int64 is an error, not a null.
    let options = CastOptions {
        safe: false,
        ..CastOptions::default()
    };
    let column = cast_with_options(column, &DataType::Int64, &options)?;
    let ticks = column.as_primitive::<Int64Type>().values();
    out.extend(ticks.iter().map(|&t| carried(t)));
    Ok(())
}

/// Ticks as a column of the type `ty` they were read from; `None` is null.
pub(super) fn column(ticks: impl Iterator<Item = Option<i64>>, ty: &DataType) -> Result<ArrayRef> {
    let values: ArrayRef = match ty.is_floating() {
        true => Arc::new(Float64Array::from_iter(ticks.map(|t| t.map(float_of_tick)))),
        false => Arc::new(Int64Array::from_iter(ticks)),
    };
    Ok(cast(&values, ty)?)
}

/// The first time to depart after an arrival at `tick`, `wait` later
/// ([`wait_ticks`]).
pub(super) fn after(tick: i64, wait: i64, ty: &DataType) -> i64 {
    match ty.is_floating() {
        true if wait == 0 => tick,
        true => tick_of_float(float_of_tick(tick) + f64::from_bits(wait as u64)),
        false => tick.saturating_add(wait),
    }
}

/// Which end of the window a constant bounds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum End {
    First,
    Last,
}

/// Refuses a bound of type `given` over times of type `ty` that it cannot be
/// compared with; a string is read as one of them. Whether it is a string.
pub(super) fn check_bound(argument: &str, given: &DataType, ty: &DataType) -> Result<bool> {
    let text = given.is_string();
    let wanted = kind(ty).expect("a time type");
    if given.is_null() || kind(given) == Some(wanted) || (text && wanted != Kind::Number) {
        return Ok(text);
    }
    Err(plan(format!(
        "{argument} must be {}, as the edges' times are of type {ty}; got a value of type {given}",
        match wanted {
            Kind::Number => "a number",
            Kind::Calendar => "a date or a timestamp, such as TIMESTAMP '2024-01-31 09:00:00'",
            Kind::TimeOfDay => "a time of day, such as TIME '09:00:00'",
        }
    )))
}

/// The tick of the constant `value`, the `end` of a window over times of type
/// `ty`; `None` for NULL, no bound. `argument` is how messages name it:
/// `temporal_reach(start => 'x')`.
///
/// A bound between two times of the type (a time of day, over dates; 1.5,
/// over integers) is the nearer one inside the window.
pub(super) fn bound(
    argument: &str,
    value: &ScalarValue,
    ty: &DataType,
    end: End,
) -> Result<Option<i64>> {
    if value.is_null() {
        return Ok(None);
    }
    let given = value.data_type();
    let text = check_bound(argument, &given, ty)?;
    let failed = |e: DataFusionError| {
        plan(format!(
            "{argument} is not a time of the edges' type, {ty}: {}",
            crate::user_message(&e).replace('\n', " ")
        ))
    };
    let cast = value.cast_to(ty).map_err(failed)?;
    if ty.is_floating() {
        return match cast.cast_to(&DataType::Float64).map_err(failed)? {
            ScalarValue::Float64(Some(x)) if x.is_finite() => Ok(Some(tick_of_float(x))),
            _ => Err(plan(format!("{argument} must be a finite number"))),
        };
    }
    let ScalarValue::Int64(Some(tick)) = cast.cast_to(&DataType::Int64).map_err(failed)? else {
        return Err(plan(format!(
            "{argument} is not a time of the edges' type, {ty}"
        )));
    };
    if text {
        return Ok(Some(tick));
    }
    use std::cmp::Ordering::{Greater, Less};
    let back = cast.cast_to(&given).map_err(failed)?;
    Ok(Some(match (back.partial_cmp(value), end) {
        (Some(Less), End::First) => tick.saturating_add(1),
        (Some(Greater), End::Last) => tick.saturating_sub(1),
        _ => tick,
    }))
}

/// How many nanoseconds a tick of the type `ty` is.
fn nanoseconds(ty: &DataType) -> i128 {
    match ty {
        DataType::Date32 => 86_400_000_000_000,
        DataType::Date64 => 1_000_000,
        DataType::Timestamp(unit, _) | DataType::Time64(unit) => match unit {
            TimeUnit::Second => 1_000_000_000,
            TimeUnit::Millisecond => 1_000_000,
            TimeUnit::Microsecond => 1_000,
            TimeUnit::Nanosecond => 1,
        },
        _ => 1,
    }
}

/// The constant `value`, a length of time, over times of type `ty`: a number
/// of ticks, or for floats the bits of the number. NULL is 0. A length between
/// two numbers of ticks is the larger: over whole ticks, waiting at least
/// either is the same.
pub(super) fn wait_ticks(argument: &str, value: &ScalarValue, ty: &DataType) -> Result<i64> {
    if value.is_null() {
        return Ok(0);
    }
    let given = value.data_type();
    let number = match given.is_numeric() {
        true => match value.cast_to(&DataType::Float64)? {
            ScalarValue::Float64(Some(x)) if x.is_finite() => Some(x),
            _ => return Err(plan(format!("{argument} must be a finite number"))),
        },
        false => None,
    };
    let negative = || plan(format!("{argument} must be at least 0"));
    if kind(ty) == Some(Kind::Number) {
        return match number {
            Some(x) if x < 0.0 => Err(negative()),
            Some(x) if ty.is_floating() => Ok((x + 0.0).to_bits() as i64),
            Some(x) => Ok(match value.cast_to(&DataType::Int64) {
                Ok(ScalarValue::Int64(Some(n))) if given.is_integer() => n,
                _ => x.ceil() as i64,
            }),
            None => Err(plan(format!(
                "{argument} must be a number, as the edges' times are of type {ty}; got a value \
                 of type {given}"
            ))),
        };
    }
    let (day, of) = (86_400_000_000_000i128, |n: i64, unit: i128| {
        i128::from(n) * unit
    });
    let length = match value {
        ScalarValue::IntervalMonthDayNano(Some(i)) if i.months == 0 => {
            i128::from(i.days) * day + i128::from(i.nanoseconds)
        }
        ScalarValue::IntervalDayTime(Some(i)) => {
            i128::from(i.days) * day + i128::from(i.milliseconds) * 1_000_000
        }
        ScalarValue::DurationSecond(Some(n)) => of(*n, 1_000_000_000),
        ScalarValue::DurationMillisecond(Some(n)) => of(*n, 1_000_000),
        ScalarValue::DurationMicrosecond(Some(n)) => of(*n, 1_000),
        ScalarValue::DurationNanosecond(Some(n)) => of(*n, 1),
        ScalarValue::IntervalMonthDayNano(_) | ScalarValue::IntervalYearMonth(_) => {
            return Err(plan(format!(
                "{argument} must be a fixed length of time, and months differ in length; write \
                 it in days"
            )))
        }
        _ if number == Some(0.0) => 0,
        _ => {
            return Err(plan(format!(
                "{argument} must be an interval, such as INTERVAL '30 minutes', as the edges' \
                 times are of type {ty}; got a value of type {given}"
            )))
        }
    };
    if length < 0 {
        return Err(negative());
    }
    let tick = nanoseconds(ty);
    Ok(i64::try_from((length + tick - 1) / tick).unwrap_or(i64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use datafusion::arrow::array::{Date32Array, TimestampNanosecondArray, UInt64Array};
    use datafusion::arrow::datatypes::IntervalMonthDayNano;

    fn message<T: std::fmt::Debug>(r: Result<T>) -> String {
        crate::user_message(&r.unwrap_err())
    }

    #[test]
    fn floats_order_as_their_ticks_and_come_back() {
        let xs = [f64::MIN, -2.5, -1e-300, 0.0, 1e-300, 1.0, 2.5, f64::MAX];
        for pair in xs.windows(2) {
            assert!(tick_of_float(pair[0]) < tick_of_float(pair[1]), "{pair:?}");
        }
        for x in xs {
            assert_eq!(float_of_tick(tick_of_float(x)), x);
        }
        assert_eq!(tick_of_float(-0.0), tick_of_float(0.0));
    }

    #[test]
    fn times_of_every_type_come_back() {
        let types = [
            DataType::Int8,
            DataType::UInt32,
            DataType::UInt64,
            DataType::Float32,
            DataType::Float64,
            DataType::Date32,
            DataType::Date64,
            DataType::Time64(TimeUnit::Microsecond),
            DataType::Timestamp(TimeUnit::Second, None),
            DataType::Timestamp(TimeUnit::Nanosecond, Some("+02:00".into())),
        ];
        for ty in types {
            let values: ArrayRef = match &ty {
                DataType::Date64 => Arc::new(Int64Array::from(vec![86_400_000, 0])),
                _ => Arc::new(Int64Array::from(vec![7, 0])),
            };
            let values = cast(&values, &ty).unwrap();
            let mut out = Vec::new();
            extend_ticks(&values, &mut out).unwrap();
            let back = column(out.iter().map(|&t| Some(tick(t))), &ty).unwrap();
            assert_eq!(&back, &values, "{ty}");
        }
        // Past the integers an f64 holds.
        let ns = 1_704_067_200_000_000_001;
        let values: ArrayRef = Arc::new(TimestampNanosecondArray::from(vec![ns, -1]));
        let mut out = Vec::new();
        extend_ticks(&values, &mut out).unwrap();
        assert_eq!((tick(out[0]), tick(out[1])), (ns, -1));
    }

    #[test]
    fn bad_times_are_refused() {
        let nulls: ArrayRef = Arc::new(Date32Array::from(vec![Some(1), None]));
        assert_eq!(
            message(extend_ticks(&nulls, &mut Vec::new())),
            "time expression produced a null value; times must be non-null"
        );
        let nan: ArrayRef = Arc::new(Float64Array::from(vec![f64::NAN]));
        assert_eq!(
            message(extend_ticks(&nan, &mut Vec::new())),
            "time expression produced NaN; times must be finite numbers"
        );
        let large: ArrayRef = Arc::new(UInt64Array::from(vec![u64::MAX]));
        assert!(extend_ticks(&large, &mut Vec::new()).is_err());
    }

    #[test]
    fn a_bound_between_two_times_is_the_one_inside() {
        let at = |v: ScalarValue, ty: &DataType, end| bound("f(x)", &v, ty, end).unwrap();
        let noon = ScalarValue::TimestampSecond(Some(10 * 86_400 + 43_200), None);
        assert_eq!(at(noon.clone(), &DataType::Date32, End::First), Some(11));
        assert_eq!(at(noon, &DataType::Date32, End::Last), Some(10));
        let day = ScalarValue::Date32(Some(10));
        assert_eq!(at(day.clone(), &DataType::Date32, End::First), Some(10));
        let seconds = DataType::Timestamp(TimeUnit::Second, None);
        assert_eq!(at(day, &seconds, End::Last), Some(864_000));
        for (x, first, last) in [(1.5, 2, 1), (-1.5, -1, -2), (3.0, 3, 3)] {
            let x = ScalarValue::Float64(Some(x));
            assert_eq!(at(x.clone(), &DataType::Int32, End::First), Some(first));
            assert_eq!(at(x, &DataType::Int32, End::Last), Some(last));
        }
        assert_eq!(at(ScalarValue::Null, &DataType::Int64, End::Last), None);
    }

    #[test]
    fn waits_are_whole_ticks_rounded_up() {
        let hours = |h: i64| {
            ScalarValue::IntervalMonthDayNano(Some(IntervalMonthDayNano::new(
                0,
                0,
                h * 3_600_000_000_000,
            )))
        };
        let of = |v: ScalarValue, ty: &DataType| wait_ticks("f(x)", &v, ty);
        assert_eq!(of(hours(25), &DataType::Date32).unwrap(), 2);
        let ms = DataType::Timestamp(TimeUnit::Millisecond, None);
        assert_eq!(of(hours(1), &ms).unwrap(), 3_600_000);
        assert_eq!(of(ScalarValue::Int64(Some(0)), &ms).unwrap(), 0);
        assert!(message(of(ScalarValue::Int64(Some(5)), &ms)).contains("INTERVAL '30 minutes'"));
        assert_eq!(message(of(hours(-1), &ms)), "f(x) must be at least 0");
        let x = ScalarValue::Float64(Some(1.5));
        assert_eq!(of(x.clone(), &DataType::Int64).unwrap(), 2);
        let wait = of(x, &DataType::Float64).unwrap();
        let later = after(tick_of_float(-1.0), wait, &DataType::Float64);
        assert_eq!(float_of_tick(later), 0.5);
        let month = ScalarValue::IntervalYearMonth(Some(1));
        assert!(message(of(month, &ms)).contains("write it in days"));
    }

    #[test]
    fn times_of_two_types_are_read_as_one() {
        let s = DataType::Timestamp(TimeUnit::Second, None);
        let ns = DataType::Timestamp(TimeUnit::Nanosecond, None);
        assert_eq!(common(&s, &ns), Some(ns));
        assert_eq!(
            common(&DataType::Int32, &DataType::UInt64),
            Some(DataType::Int64)
        );
        assert_eq!(
            common(&DataType::Int32, &DataType::Float32),
            Some(DataType::Float64)
        );
        assert_eq!(common(&DataType::Int32, &s), None);
        assert!(common(&DataType::Date32, &s).is_some());
    }
}
