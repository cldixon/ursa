//! DuckDB's names for functions DataFusion has under another name (#417).
//!
//! | DuckDB | Ursa runs |
//! |---|---|
//! | `list_value(a, b, …)` | `make_array(a, b, …)` |
//! | `strftime(value, format)` | `to_char(value, format)`; `strftime(format, value)` too |
//! | `epoch_ms(n)` | the timestamp `n` milliseconds after the epoch (`to_timestamp_millis(n)`) |
//! | `epoch_ms(t)` | the milliseconds from the epoch to `t`, a `BIGINT` |
//! | `arg_max(x, y)` | `first_value(x ORDER BY y DESC) FILTER (WHERE x IS NOT NULL AND y IS NOT NULL)` |
//! | `arg_min(x, y)` | `first_value(x ORDER BY y ASC) FILTER (WHERE x IS NOT NULL AND y IS NOT NULL)` |
//! | `year(t)`, `month(t)`, `day(t)`, … ([`DATE_PARTS`]) | `date_part('year', t)`, …, a `BIGINT` |
//! | `epoch(t)` | the seconds from the epoch to `t`, a `DOUBLE` |
//! | `monthname(t)`, `dayname(t)` | `December`, `Monday` |
//! | `a // b` | `a / b` ([`IntegerDivision`]) |
//!
//! Each is a thin layer over a DataFusion function: `list_value` is
//! `make_array`'s alias, `strftime` calls `to_char`, `epoch_ms` is a cast,
//! and `arg_max`/`arg_min` are rewritten into `first_value` when the query is
//! simplified. `arg_max` and `arg_min` are aggregates only, not window
//! functions. DuckDB's lambdas (`list_transform(l, x -> x + 1)`) and reuse
//! of a column alias in the same `SELECT` are not here: they are features
//! of the planner, not functions.

use std::sync::Arc;

use datafusion::arrow::array::{Array, ArrayRef, AsArray, Int64Array, StringArray};
use datafusion::arrow::compute::{binary, cast, date_part, DatePart};
use datafusion::arrow::datatypes::{
    DataType, Field, FieldRef, Float64Type, Int32Type, Int64Type, TimeUnit,
};
use datafusion::common::{exec_err, not_impl_err, plan_err, DFSchema, Result, ScalarValue};
use datafusion::execution::FunctionRegistry;
use datafusion::logical_expr::expr::{AggregateFunction, AggregateFunctionParams};
use datafusion::logical_expr::function::{AccumulatorArgs, AggregateFunctionSimplification};
use datafusion::logical_expr::planner::{ExprPlanner, PlannerResult, RawBinaryExpr};
use datafusion::logical_expr::{
    binary_expr, cast as logical_cast, Accumulator, AggregateUDF, AggregateUDFImpl, ColumnarValue,
    Expr, ExprSchemable, Operator, ScalarFunctionArgs, ScalarUDF, ScalarUDFImpl, Signature,
    SortExpr, Volatility,
};
use datafusion::prelude::SessionContext;
use datafusion::sql::sqlparser::ast::BinaryOperator;

/// Register DuckDB's names on `ctx`.
pub(crate) fn register(ctx: &SessionContext) {
    crate::graph::composite::register(ctx);
    let make_array = datafusion::functions_nested::make_array::make_array_udf();
    ctx.register_udf(make_array.as_ref().clone().with_aliases(["list_value"]));
    ctx.register_udf(ScalarUDF::from(Strftime::new()));
    ctx.register_udf(ScalarUDF::from(EpochMs::new()));
    for (name, value) in DATE_PARTS {
        ctx.register_udf(ScalarUDF::from(DateFunction::new(name, *value)));
    }
    ctx.state_ref()
        .write()
        .register_expr_planner(Arc::new(IntegerDivision))
        .expect("registering an expression planner cannot fail");
    ctx.register_udaf(AggregateUDF::from(ArgBest::new(true)));
    ctx.register_udaf(AggregateUDF::from(ArgBest::new(false)));
}

/// Whether `ty` is a type `to_char` formats.
fn is_temporal(ty: &DataType) -> bool {
    matches!(
        ty,
        DataType::Date32
            | DataType::Date64
            | DataType::Time32(_)
            | DataType::Time64(_)
            | DataType::Timestamp(..)
            | DataType::Duration(_)
    )
}

fn is_text(ty: &DataType) -> bool {
    matches!(
        ty,
        DataType::Utf8 | DataType::Utf8View | DataType::LargeUtf8 | DataType::Null
    )
}

/// `strftime(value, format)`, DuckDB's name for `to_char`. SQLite's order,
/// `strftime(format, value)`, works too: whichever argument is a date, a time,
/// a timestamp or a duration is the value.
#[derive(Debug, PartialEq, Eq, Hash)]
struct Strftime {
    signature: Signature,
    to_char: Arc<ScalarUDF>,
}

impl Strftime {
    fn new() -> Self {
        Self {
            signature: Signature::user_defined(Volatility::Immutable),
            to_char: datafusion::functions::datetime::to_char(),
        }
    }
}

impl ScalarUDFImpl for Strftime {
    fn name(&self) -> &str {
        "strftime"
    }

    fn signature(&self) -> &Signature {
        &self.signature
    }

    fn return_type(&self, _arg_types: &[DataType]) -> Result<DataType> {
        Ok(DataType::Utf8)
    }

    fn coerce_types(&self, arg_types: &[DataType]) -> Result<Vec<DataType>> {
        let [a, b] = arg_types else {
            return plan_err!(
                "strftime takes two arguments, a date or timestamp and a format: \
                 strftime(t, '%Y-%m-%d')"
            );
        };
        let value = |ty: &DataType| {
            if is_temporal(ty) {
                ty.clone()
            } else {
                DataType::Timestamp(TimeUnit::Nanosecond, None)
            }
        };
        match (is_temporal(a), is_temporal(b)) {
            (_, false) if is_text(b) && (is_temporal(a) || is_text(a)) => {
                Ok(vec![value(a), DataType::Utf8])
            }
            (false, true) if is_text(a) => Ok(vec![DataType::Utf8, b.clone()]),
            _ => plan_err!(
                "strftime takes a date or timestamp and a format string, as in \
                 strftime(t, '%Y-%m-%d'); got {a} and {b}"
            ),
        }
    }

    fn invoke_with_args(&self, mut args: ScalarFunctionArgs) -> Result<ColumnarValue> {
        // After coercion the format is Utf8 and the value is not.
        if args.arg_fields.first().map(|f| f.data_type()) == Some(&DataType::Utf8)
            && args
                .arg_fields
                .get(1)
                .is_some_and(|f| is_temporal(f.data_type()))
        {
            args.args.swap(0, 1);
            args.arg_fields.swap(0, 1);
        }
        self.to_char.invoke_with_args(args)
    }
}

/// `epoch_ms(n)`: the timestamp `n` milliseconds after 1970-01-01 00:00:00;
/// `epoch_ms(t)`: the milliseconds from then to `t`.
#[derive(Debug, PartialEq, Eq, Hash)]
struct EpochMs {
    signature: Signature,
}

impl EpochMs {
    fn new() -> Self {
        Self {
            signature: Signature::user_defined(Volatility::Immutable),
        }
    }
}

const MILLIS: DataType = DataType::Timestamp(TimeUnit::Millisecond, None);

impl ScalarUDFImpl for EpochMs {
    fn name(&self) -> &str {
        "epoch_ms"
    }

    fn signature(&self) -> &Signature {
        &self.signature
    }

    fn return_type(&self, arg_types: &[DataType]) -> Result<DataType> {
        match arg_types {
            [DataType::Int64] => Ok(MILLIS),
            _ => Ok(DataType::Int64),
        }
    }

    fn coerce_types(&self, arg_types: &[DataType]) -> Result<Vec<DataType>> {
        match arg_types {
            [ty] if ty.is_integer() || ty.is_null() => Ok(vec![DataType::Int64]),
            [DataType::Timestamp(_, tz)] => {
                Ok(vec![DataType::Timestamp(TimeUnit::Millisecond, tz.clone())])
            }
            [DataType::Date32 | DataType::Date64] => Ok(vec![MILLIS]),
            [ty] => plan_err!(
                "epoch_ms takes milliseconds (an integer) or a date or timestamp; got {ty}"
            ),
            _ => plan_err!("epoch_ms takes one argument"),
        }
    }

    fn invoke_with_args(&self, args: ScalarFunctionArgs) -> Result<ColumnarValue> {
        let [arg] = args.args.as_slice() else {
            return exec_err!("epoch_ms takes one argument");
        };
        let to = args.return_field.data_type();
        Ok(match arg {
            ColumnarValue::Array(a) => ColumnarValue::Array(cast(a, to)?),
            ColumnarValue::Scalar(s) => ColumnarValue::Scalar(s.cast_to(to)?),
        })
    }
}

/// DuckDB's functions of a date, a time, a timestamp or an interval, and
/// what each gives.
const DATE_PARTS: &[(&str, DateValue)] = &[
    ("year", DateValue::Part(DatePart::Year)),
    ("quarter", DateValue::Part(DatePart::Quarter)),
    ("month", DateValue::Part(DatePart::Month)),
    ("week", DateValue::Part(DatePart::WeekISO)),
    ("weekofyear", DateValue::Part(DatePart::WeekISO)),
    ("day", DateValue::Part(DatePart::Day)),
    ("dayofmonth", DateValue::Part(DatePart::Day)),
    ("dayofweek", DateValue::Part(DatePart::DayOfWeekSunday0)),
    ("weekday", DateValue::Part(DatePart::DayOfWeekSunday0)),
    ("isodow", DateValue::Part(DatePart::DayOfWeekMonday1)),
    ("dayofyear", DateValue::Part(DatePart::DayOfYear)),
    ("isoyear", DateValue::Part(DatePart::YearISO)),
    ("yearweek", DateValue::YearWeek),
    ("hour", DateValue::Part(DatePart::Hour)),
    ("minute", DateValue::Part(DatePart::Minute)),
    ("second", DateValue::Part(DatePart::Second)),
    ("millisecond", DateValue::SecondsIn(1_000)),
    ("microsecond", DateValue::SecondsIn(1_000_000)),
    ("epoch", DateValue::Epoch),
    ("monthname", DateValue::MonthName),
    ("dayname", DateValue::DayName),
];

/// What a [`DateFunction`] gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DateValue {
    /// One part, as `date_part` gives it.
    Part(DatePart),
    /// The ISO year and week as one number: `202501`.
    YearWeek,
    /// The seconds of the minute with their fraction, in units of which a
    /// second has this many: `millisecond` of `…:56.789` is 56789.
    SecondsIn(i64),
    /// The seconds from 1970-01-01 00:00:00 UTC; for a time, from midnight.
    Epoch,
    MonthName,
    DayName,
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

/// `year(t)` and the others of [`DATE_PARTS`]. Text is read as a timestamp,
/// as `strftime` reads it.
#[derive(Debug, PartialEq, Eq)]
struct DateFunction {
    name: &'static str,
    value: DateValue,
    signature: Signature,
}

impl std::hash::Hash for DateFunction {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        // The name decides the rest.
        self.name.hash(state);
    }
}

impl DateFunction {
    fn new(name: &'static str, value: DateValue) -> Self {
        Self {
            name,
            value,
            signature: Signature::user_defined(Volatility::Immutable),
        }
    }

    /// Whether the function takes a time of day, which has no date.
    fn takes_a_time(&self) -> bool {
        matches!(
            self.value,
            DateValue::Part(DatePart::Hour | DatePart::Minute | DatePart::Second)
                | DateValue::SecondsIn(_)
                | DateValue::Epoch
        )
    }

    /// Whether the function takes an interval: DuckDB's do for the parts
    /// an interval is made of.
    fn takes_an_interval(&self) -> bool {
        matches!(
            self.value,
            DateValue::Part(
                DatePart::Year
                    | DatePart::Month
                    | DatePart::Day
                    | DatePart::Hour
                    | DatePart::Minute
                    | DatePart::Second
            )
        )
    }

    fn of(&self, array: &ArrayRef) -> Result<ArrayRef> {
        let part = |part| -> Result<Int64Array> {
            let part = date_part(array, part)?;
            Ok(part.as_primitive::<Int32Type>().unary(i64::from))
        };
        let name = |n: Int64Array, names: &[&'static str], first: i64| -> ArrayRef {
            Arc::new(
                n.iter()
                    .map(|n| n.map(|n| names[(n - first) as usize]))
                    .collect::<StringArray>(),
            )
        };
        Ok(match self.value {
            DateValue::Part(p) => Arc::new(part(p)?),
            DateValue::YearWeek => Arc::new(binary::<_, _, _, Int64Type>(
                &part(DatePart::YearISO)?,
                &part(DatePart::WeekISO)?,
                |year, week| year * 100 + week,
            )?),
            // Arrow's Nanosecond is that of the second.
            DateValue::SecondsIn(units) => Arc::new(binary::<_, _, _, Int64Type>(
                &part(DatePart::Second)?,
                &part(DatePart::Nanosecond)?,
                |second, nanos| second * units + nanos / (1_000_000_000 / units),
            )?),
            DateValue::Epoch => {
                let micros = match array.data_type() {
                    DataType::Time64(_) => cast(array, &DataType::Time64(TimeUnit::Microsecond))?,
                    DataType::Timestamp(_, tz) => cast(
                        array,
                        &DataType::Timestamp(TimeUnit::Microsecond, tz.clone()),
                    )?,
                    ty => return exec_err!("epoch: {ty} was not coerced"),
                };
                let micros = cast(&micros, &DataType::Int64)?;
                Arc::new(
                    micros
                        .as_primitive::<Int64Type>()
                        .unary::<_, Float64Type>(|us| us as f64 / 1e6),
                )
            }
            DateValue::MonthName => name(part(DatePart::Month)?, &MONTHS, 1),
            DateValue::DayName => name(part(DatePart::DayOfWeekSunday0)?, &DAYS, 0),
        })
    }
}

impl ScalarUDFImpl for DateFunction {
    fn name(&self) -> &str {
        self.name
    }

    fn signature(&self) -> &Signature {
        &self.signature
    }

    fn return_type(&self, _arg_types: &[DataType]) -> Result<DataType> {
        Ok(match self.value {
            DateValue::Epoch => DataType::Float64,
            DateValue::MonthName | DateValue::DayName => DataType::Utf8,
            _ => DataType::Int64,
        })
    }

    fn coerce_types(&self, arg_types: &[DataType]) -> Result<Vec<DataType>> {
        let name = self.name;
        let [ty] = arg_types else {
            return plan_err!("{name} takes one argument, a date or timestamp: {name}(t)");
        };
        Ok(vec![match ty {
            DataType::Timestamp(..) => ty.clone(),
            DataType::Date32 | DataType::Date64 if self.value == DateValue::Epoch => {
                DataType::Timestamp(TimeUnit::Microsecond, None)
            }
            DataType::Date32 => DataType::Date32,
            DataType::Date64 => MILLIS,
            DataType::Time32(_) if self.takes_a_time() => DataType::Time64(TimeUnit::Microsecond),
            DataType::Time64(_) if self.takes_a_time() => ty.clone(),
            DataType::Interval(_) if self.takes_an_interval() => ty.clone(),
            ty if is_text(ty) => DataType::Timestamp(TimeUnit::Microsecond, None),
            DataType::Duration(_) => {
                return plan_err!(
                    "{name} does not take the difference of two timestamps ({ty}); \
                     epoch(b) - epoch(a) is the seconds from a to b"
                )
            }
            ty => return plan_err!("{name} takes a date or timestamp; got {ty}"),
        }])
    }

    fn invoke_with_args(&self, args: ScalarFunctionArgs) -> Result<ColumnarValue> {
        let [arg] = args.args.as_slice() else {
            return exec_err!("{} takes one argument", self.name);
        };
        Ok(match arg {
            ColumnarValue::Array(a) => ColumnarValue::Array(self.of(a)?),
            ColumnarValue::Scalar(s) => ColumnarValue::Scalar(ScalarValue::try_from_array(
                &self.of(&s.to_array_of_size(1)?)?,
                0,
            )?),
        })
    }
}

/// DuckDB's `a // b` (URSA-216). Of whole numbers it is their quotient
/// truncated toward zero, and of others the same as `a / b`; both are what
/// DataFusion's `/` gives. DataFusion plans `//` as an operator it cannot
/// run.
#[derive(Debug)]
struct IntegerDivision;

impl ExprPlanner for IntegerDivision {
    fn plan_binary_op(
        &self,
        expr: RawBinaryExpr,
        schema: &DFSchema,
    ) -> Result<PlannerResult<RawBinaryExpr>> {
        if expr.op != BinaryOperator::DuckIntegerDivide {
            return Ok(PlannerResult::Original(expr));
        }
        let RawBinaryExpr { left, right, .. } = expr;
        let types = (left.get_type(schema), right.get_type(schema));
        // A UInt64 (`cardinality(l)`) with a signed number would be divided
        // as decimals, with a fraction.
        let whole = |e: Expr, ty: &DataType, other: &DataType| {
            if *ty == DataType::UInt64 && other.is_signed_integer() {
                logical_cast(e, DataType::Int64)
            } else {
                e
            }
        };
        let (left, right) = match &types {
            (Ok(l), Ok(r)) => (whole(left, l, r), whole(right, r, l)),
            _ => (left, right),
        };
        Ok(PlannerResult::Planned(binary_expr(
            left,
            Operator::Divide,
            right,
        )))
    }
}

/// `arg_max(x, y)` (`arg_min`): the `x` of the row with the largest
/// (smallest) `y`, skipping rows where `x` or `y` is NULL. Rewritten into
/// `first_value(x ORDER BY y …) FILTER (WHERE x IS NOT NULL AND y IS NOT
/// NULL)`.
#[derive(Debug, PartialEq, Eq, Hash)]
struct ArgBest {
    max: bool,
    signature: Signature,
}

impl ArgBest {
    fn new(max: bool) -> Self {
        Self {
            max,
            signature: Signature::any(2, Volatility::Immutable),
        }
    }
}

impl AggregateUDFImpl for ArgBest {
    fn name(&self) -> &str {
        if self.max {
            "arg_max"
        } else {
            "arg_min"
        }
    }

    fn aliases(&self) -> &[String] {
        &[]
    }

    fn signature(&self) -> &Signature {
        &self.signature
    }

    fn return_type(&self, arg_types: &[DataType]) -> Result<DataType> {
        Ok(arg_types[0].clone())
    }

    fn state_fields(
        &self,
        args: datafusion::logical_expr::function::StateFieldsArgs,
    ) -> Result<Vec<FieldRef>> {
        Ok(vec![Arc::new(Field::new(
            args.name,
            args.return_field.data_type().clone(),
            true,
        ))])
    }

    fn accumulator(&self, _args: AccumulatorArgs) -> Result<Box<dyn Accumulator>> {
        // Reached only where the query is not simplified: as a window function.
        let order = if self.max { "DESC" } else { "ASC" };
        not_impl_err!(
            "{}(x, y) is an aggregate, not a window function; over a window, use \
             first_value(x ORDER BY y {order})",
            self.name()
        )
    }

    fn simplify(&self) -> Option<AggregateFunctionSimplification> {
        let max = self.max;
        let name = self.name().to_string();
        Some(Box::new(move |function: AggregateFunction, _| {
            let AggregateFunctionParams {
                args,
                filter,
                order_by,
                null_treatment,
                ..
            } = function.params;
            if !order_by.is_empty() {
                return plan_err!("{name}(x, y) takes no ORDER BY: y is what it orders by");
            }
            let [x, y] = <[Expr; 2]>::try_from(args).map_err(|_| {
                datafusion::error::DataFusionError::Plan(format!(
                    "{name} takes two arguments, as in {name}(x, y)"
                ))
            })?;
            // As DuckDB's arg_max: rows where either is NULL are skipped.
            let present = x.clone().is_not_null().and(y.clone().is_not_null());
            let filter = match filter {
                Some(f) => (*f).and(present),
                None => present,
            };
            Ok(Expr::AggregateFunction(AggregateFunction::new_udf(
                datafusion::functions_aggregate::first_last::first_value_udaf(),
                vec![x],
                false,
                Some(Box::new(filter)),
                vec![SortExpr::new(y, !max, false)],
                null_treatment,
            )))
        }))
    }
}
