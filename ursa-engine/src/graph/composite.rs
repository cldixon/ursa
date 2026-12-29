//! Keys of several columns (URSA-143): `KEY (a, b)`, and `SOURCE KEY (x, y)
//! REFERENCES t (a, b)`.
//!
//! A graph keeps one key column per vertex table and one column per end of
//! an edge table ([`super::VertexTable::key`], [`super::EdgeTable::source`]):
//! the index, the pattern planner and every algorithm read one node id. A key
//! of several columns is therefore one *derived* column, which the graph adds
//! to the table as it reads it ([`keyed_source`]): `__ursa_key_…`, the text
//! `[1,"x"]` of the key's values in the key's order ([`encode`]). Two rows
//! have the same text exactly when their keys are equal, so a join on it, the
//! index built from it and the vertex-key checks work as they do for a string
//! key. The table in the catalog is not changed, and the derived column is
//! not a property: nothing a query names.
//!
//! Where a node id leaves the graph (an algorithm's `id`, `<graph>.nodes`,
//! `element_id()` of a node, a path's vertices) the text becomes the key
//! again, as one struct with a field per key column ([`decode`]).

use std::sync::Arc;

use datafusion::arrow::array::{
    new_null_array, Array, ArrayRef, AsArray, Int64Array, Int64Builder, ListArray, StringArray,
    StringBuilder, StructArray,
};
use datafusion::arrow::buffer::NullBuffer;
use datafusion::arrow::compute::cast;
use datafusion::arrow::datatypes::{DataType, Field, Fields, Schema, SchemaRef};
use datafusion::catalog::TableProvider;
use datafusion::common::{exec_err, plan_err, Column, Result, ScalarValue, TableReference};
use datafusion::datasource::{provider_as_source, ViewTable};
use datafusion::logical_expr::{
    ColumnarValue, Expr, LogicalPlan, LogicalPlanBuilder, ScalarFunctionArgs, ScalarUDF,
    ScalarUDFImpl, Signature, TableSource, Volatility,
};

use super::{GraphDef, PropertyGraph};

/// What every derived key column's name starts with.
pub const PREFIX: &str = "__ursa_key_";

/// The name of the column derived from `columns`, in that order. Each column
/// is written with its length, so two lists never share a name.
pub fn column_name(columns: &[String]) -> String {
    let mut name = String::from(PREFIX);
    for c in columns {
        name.push_str(&format!("{}_{c}_", c.len()));
    }
    name
}

/// Whether `name` is a column this module derives: not a column of the
/// user's table, so not a property and not listed.
pub fn is_derived(name: &str) -> bool {
    name.starts_with(PREFIX)
}

/// `columns` as a key is written: `a, b`.
pub fn written(columns: &[String]) -> String {
    columns.join(", ")
}

/// The key lists of several columns that `tables` gives for `table`, each
/// once.
fn lists<'a>(
    table: &TableReference,
    tables: impl Iterator<Item = (&'a TableReference, &'a [String])>,
) -> Vec<&'a [String]> {
    let mut found: Vec<&[String]> = Vec::new();
    for (t, columns) in tables {
        if t == table && !columns.is_empty() && !found.contains(&columns) {
            found.push(columns);
        }
    }
    found
}

impl PropertyGraph {
    /// The keys of several columns the graph reads from `table`.
    pub fn composite_keys(&self, table: &TableReference) -> Vec<&[String]> {
        let vertices = self
            .vertex_tables
            .iter()
            .map(|v| (&v.table, v.key_columns.as_slice()));
        let edges = self.edge_tables.iter().flat_map(|e| {
            [
                (&e.table, e.source_columns.as_slice()),
                (&e.table, e.destination_columns.as_slice()),
            ]
        });
        lists(table, vertices.chain(edges))
    }

    /// Whether any key of the graph has several columns.
    pub fn has_composite_keys(&self) -> bool {
        self.vertex_tables.iter().any(|v| !v.key_columns.is_empty())
            || self
                .edge_tables
                .iter()
                .any(|e| !e.source_columns.is_empty() || !e.destination_columns.is_empty())
    }
}

impl GraphDef {
    /// The key columns of the pair's node ids when they are several, in the
    /// key's order: the vertex table's, or else the source's.
    pub fn id_columns(&self) -> Option<(&TableReference, &[String])> {
        match &self.vertices {
            Some(v) if !v.key_columns.is_empty() => Some((&v.table, &v.key_columns)),
            Some(_) => None,
            None if !self.edges.source_columns.is_empty() => {
                Some((&self.edges.table, &self.edges.source_columns))
            }
            None => None,
        }
    }
}

/// `schema` with the columns `graph` derives for `table` added, as
/// [`keyed_source`] adds them.
pub fn keyed_schema(
    graph: &PropertyGraph,
    table: &TableReference,
    schema: SchemaRef,
) -> Result<SchemaRef> {
    let keys = graph.composite_keys(table);
    if keys.is_empty() {
        return Ok(schema);
    }
    let mut fields: Vec<Arc<Field>> = schema.fields().iter().cloned().collect();
    for columns in keys {
        check_columns(table, &schema, columns)?;
        fields.push(Arc::new(Field::new(
            column_name(columns),
            DataType::Utf8,
            true,
        )));
    }
    Ok(Arc::new(Schema::new_with_metadata(
        fields,
        schema.metadata().clone(),
    )))
}

/// Every one of `columns` is a column of `table`.
fn check_columns(table: &TableReference, schema: &Schema, columns: &[String]) -> Result<()> {
    for c in columns {
        if schema.field_with_name(c).is_err() {
            return plan_err!(
                "table '{table}' has no column '{c}', which the key ({}) names",
                written(columns)
            );
        }
    }
    Ok(())
}

/// `source`, the table `table` of `graph`, with the graph's derived key
/// columns added after its own (see the module docs); `source` itself when
/// the graph reads no key of several columns from it.
pub fn keyed_source(
    graph: &PropertyGraph,
    table: &TableReference,
    source: Arc<dyn TableSource>,
) -> Result<Arc<dyn TableSource>> {
    let keys = graph.composite_keys(table);
    if keys.is_empty() {
        return Ok(source);
    }
    let schema = source.schema();
    let scan = LogicalPlanBuilder::scan(table.clone(), source, None)?;
    let mut exprs: Vec<Expr> = scan
        .schema()
        .columns()
        .into_iter()
        .map(Expr::Column)
        .collect();
    for columns in keys {
        check_columns(table, &schema, columns)?;
        let values = columns
            .iter()
            .map(|c| Expr::Column(Column::new(Some(table.clone()), c)))
            .collect();
        exprs.push(encode(values).alias(column_name(columns)));
    }
    let plan = scan.project(exprs)?.build()?;
    Ok(provider_as_source(Arc::new(ViewTable::new(plan, None))))
}

/// [`keyed_source`], of a table provider.
pub fn keyed_provider(
    graph: &PropertyGraph,
    table: &TableReference,
    provider: Arc<dyn TableProvider>,
) -> Result<Arc<dyn TableProvider>> {
    let keys = graph.composite_keys(table);
    if keys.is_empty() {
        return Ok(provider);
    }
    let source = keyed_source(graph, table, provider_as_source(provider))?;
    datafusion::datasource::source_as_provider(&source)
}

/// The text of the key whose values are `values`: `__ursa_key(a, b)`.
pub fn encode(values: Vec<Expr>) -> Expr {
    Expr::ScalarFunction(datafusion::logical_expr::expr::ScalarFunction::new_udf(
        encode_udf(),
        values,
    ))
}

/// The key that the text `id` (or each text of the list `id`) is, as a
/// struct of `fields`: `__ursa_key_struct(id, <a NULL struct of fields>)`.
pub fn decode(id: Expr, fields: Fields) -> Expr {
    let like = ScalarValue::try_new_null(&DataType::Struct(fields))
        .expect("a struct type has a NULL value");
    Expr::ScalarFunction(datafusion::logical_expr::expr::ScalarFunction::new_udf(
        decode_udf(),
        vec![id, Expr::Literal(like, None)],
    ))
}

fn decode_udf() -> Arc<ScalarUDF> {
    static DECODE: std::sync::LazyLock<Arc<ScalarUDF>> =
        std::sync::LazyLock::new(|| Arc::new(ScalarUDF::new_from_impl(Decode::new())));
    Arc::clone(&DECODE)
}

fn encode_udf() -> Arc<ScalarUDF> {
    static ENCODE: std::sync::LazyLock<Arc<ScalarUDF>> =
        std::sync::LazyLock::new(|| Arc::new(ScalarUDF::new_from_impl(Encode::new())));
    Arc::clone(&ENCODE)
}

/// The name of the function [`encode`] calls, as SQL written by Ursa calls
/// it over a table that does not have the derived column.
pub const ENCODE: &str = "__ursa_key";
/// The name of the function [`decode`] calls.
pub const DECODE: &str = "__ursa_key_struct";

/// The name of [`UnionKeys`]: the keys of a list of nodes that a search over
/// several vertex tables names by table and key, as `'0:7'`.
pub const UNION_KEYS: &str = "__ursa_union_keys";

/// Register the functions in `ctx`, for the SQL Ursa writes itself.
pub(crate) fn register(ctx: &datafusion::prelude::SessionContext) {
    ctx.register_udf(encode_udf().as_ref().clone());
    ctx.register_udf(decode_udf().as_ref().clone());
    ctx.register_udf(ScalarUDF::new_from_impl(UnionKeys::new()));
}

/// `__ursa_union_keys(list)`: each text of the list without what is before
/// its first `:`, the number of its vertex table.
#[derive(Debug, PartialEq, Eq, Hash)]
struct UnionKeys {
    signature: Signature,
}

impl UnionKeys {
    fn new() -> Self {
        Self {
            signature: Signature::any(1, Volatility::Immutable),
        }
    }

    fn list() -> DataType {
        DataType::List(Arc::new(Field::new_list_field(DataType::Utf8, true)))
    }
}

impl ScalarUDFImpl for UnionKeys {
    fn name(&self) -> &str {
        UNION_KEYS
    }

    fn signature(&self) -> &Signature {
        &self.signature
    }

    fn return_type(&self, _: &[DataType]) -> Result<DataType> {
        Ok(Self::list())
    }

    fn invoke_with_args(&self, args: ScalarFunctionArgs) -> Result<ColumnarValue> {
        let arrays = ColumnarValue::values_to_arrays(&args.args)?;
        let list = cast(&arrays[0], &Self::list())?;
        let list = list.as_list::<i32>();
        let values = list.values().as_string::<i32>();
        let mut keys = StringBuilder::with_capacity(values.len(), values.len() * 8);
        for value in values {
            keys.append_option(value.map(|v| v.split_once(':').map_or(v, |(_, key)| key)));
        }
        Ok(ColumnarValue::Array(Arc::new(ListArray::try_new(
            Arc::new(Field::new_list_field(DataType::Utf8, true)),
            list.offsets().clone(),
            Arc::new(keys.finish()),
            list.nulls().cloned(),
        )?)))
    }
}

/// The SQL of a NULL struct of `fields`, [`DECODE`]'s second argument:
/// `named_struct('a', arrow_cast(NULL, 'Int64'), …)`.
pub fn like_sql(fields: &Fields) -> String {
    let items: Vec<String> = fields
        .iter()
        .map(|f| {
            format!(
                "'{}', arrow_cast(NULL, '{}')",
                f.name().replace('\'', "''"),
                f.data_type()
            )
        })
        .collect();
    format!("named_struct({})", items.join(", "))
}

/// The SQL of the key `columns` of a row of the table (or alias) `of`, as
/// one value to compare: the column itself, or for several the text
/// [`encode`] gives. `of` is written before each column as it is, so quote it.
pub fn key_sql(of: Option<&str>, column: &str, columns: &[String]) -> String {
    let quote = |c: &str| {
        let c = format!("\"{}\"", c.replace('"', "\"\""));
        match of {
            Some(of) => format!("{of}.{c}"),
            None => c,
        }
    };
    match columns {
        [] => quote(column),
        columns => {
            let columns: Vec<String> = columns.iter().map(|c| quote(c)).collect();
            format!("{ENCODE}({})", columns.join(", "))
        }
    }
}

/// `plan` without the derived columns: a graph's table as a query reads it.
pub fn without_derived(plan: LogicalPlan) -> Result<LogicalPlan> {
    if !plan.schema().fields().iter().any(|f| is_derived(f.name())) {
        return Ok(plan);
    }
    let columns: Vec<Expr> = plan
        .schema()
        .columns()
        .into_iter()
        .filter(|c| !is_derived(&c.name))
        .map(Expr::Column)
        .collect();
    LogicalPlanBuilder::from(plan).project(columns)?.build()
}

/// `plan`, whose first `ids` columns are node ids, with each one that is
/// given as a struct (the key of the columns `fields`) as the key's text instead, which
/// is what the graph's index holds. A struct's fields are read by the key's
/// names, or in the key's order when it does not have those names (`(1,
/// 'x')`).
pub fn ids_as_text(plan: LogicalPlan, ids: usize, fields: &[String]) -> Result<LogicalPlan> {
    let schema = Arc::clone(plan.schema());
    let mut changed = false;
    let mut exprs = Vec::with_capacity(schema.fields().len());
    for (i, (qualifier, field)) in schema.iter().enumerate() {
        let column = Expr::Column(Column::new(qualifier.cloned(), field.name()));
        let given = match field.data_type() {
            DataType::Struct(given) if i < ids => given,
            _ => {
                exprs.push(column);
                continue;
            }
        };
        let text = struct_as_text(column, given, fields)?;
        exprs.push(text.alias_qualified(qualifier.cloned(), field.name()));
        changed = true;
    }
    match changed {
        true => LogicalPlanBuilder::from(plan).project(exprs)?.build(),
        false => Ok(plan),
    }
}

/// The text of the key `fields` that the struct `value` (of the fields
/// `given`) is. Its fields are read by the key's names, or in the key's order
/// when it does not have those names.
pub fn struct_as_text(value: Expr, given: &Fields, fields: &[String]) -> Result<Expr> {
    if given.len() != fields.len() {
        return plan_err!(
            "a node id is a key of {} columns ({}); got a struct of {}",
            fields.len(),
            written(fields),
            given.len()
        );
    }
    let by_name = fields.iter().all(|f| given.find(f).is_some());
    let values = fields
        .iter()
        .enumerate()
        .map(|(at, f)| {
            let name = match by_name {
                true => f,
                false => given[at].name(),
            };
            datafusion::functions::core::expr_fn::get_field(value.clone(), name.as_str())
        })
        .collect();
    Ok(encode(values))
}

/// A node id as a message writes it (`'ann'`, `7`): one that is the text of
/// a key of several columns (`'["west",1]'`) as its values, `('west', 1)`.
pub fn shown_id(id: &str) -> String {
    let text = id
        .strip_prefix("'[")
        .and_then(|t| t.strip_suffix("]'"))
        .map(|t| format!("[{}]", t.replace("''", "'")));
    let values: Option<Vec<serde_json::Value>> = text.and_then(|t| serde_json::from_str(&t).ok());
    let Some(values) = values.filter(|v| v.len() > 1) else {
        return id.to_string();
    };
    let values: Option<Vec<String>> = values
        .iter()
        .map(|v| match v {
            serde_json::Value::String(s) => Some(format!("'{}'", s.replace('\'', "''"))),
            serde_json::Value::Number(n) if n.is_i64() => Some(n.to_string()),
            _ => None,
        })
        .collect();
    match values {
        Some(values) => format!("({})", values.join(", ")),
        None => id.to_string(),
    }
}

/// The struct fields of the key `columns` of the table whose columns are
/// `schema`: each column's own name, and the type an id of one column has,
/// `Int64` for an integer of any width and `Utf8` for a string of any kind.
pub fn key_fields(table: &TableReference, schema: &Schema, columns: &[String]) -> Result<Fields> {
    check_columns(table, schema, columns)?;
    Ok(columns
        .iter()
        .map(|c| {
            let field = schema.field_with_name(c).expect("checked above");
            let ty = match field.data_type() {
                ty if ty.is_integer() => DataType::Int64,
                DataType::LargeUtf8 | DataType::Utf8View => DataType::Utf8,
                other => other.clone(),
            };
            Field::new(c, ty, true)
        })
        .collect())
}

/// Whether a key column may have the type `ty`: an integer or a string, as a
/// key of one column.
pub fn is_key_type(ty: &DataType) -> bool {
    ty.is_integer()
        || matches!(
            ty,
            DataType::Utf8 | DataType::LargeUtf8 | DataType::Utf8View
        )
}

/// `__ursa_key(a, b, …)`: the text of a key (see the module docs). NULL when
/// any value is: such a row has no key.
#[derive(Debug, PartialEq, Eq, Hash)]
struct Encode {
    signature: Signature,
}

impl Encode {
    fn new() -> Self {
        Self {
            signature: Signature::variadic_any(Volatility::Immutable),
        }
    }
}

/// One key column, read as integers or as text.
enum Values {
    Int(Int64Array),
    Text(StringArray),
}

impl ScalarUDFImpl for Encode {
    fn name(&self) -> &str {
        ENCODE
    }

    fn signature(&self) -> &Signature {
        &self.signature
    }

    fn return_type(&self, arg_types: &[DataType]) -> Result<DataType> {
        if let Some(bad) = arg_types.iter().find(|t| !is_key_type(t)) {
            return plan_err!("a key column must be an integer or a string; got {bad}");
        }
        Ok(DataType::Utf8)
    }

    fn invoke_with_args(&self, args: ScalarFunctionArgs) -> Result<ColumnarValue> {
        let arrays = ColumnarValue::values_to_arrays(&args.args)?;
        let mut columns = Vec::with_capacity(arrays.len());
        for a in &arrays {
            columns.push(if a.data_type().is_integer() {
                Values::Int(cast(a, &DataType::Int64)?.as_primitive().clone())
            } else {
                Values::Text(cast(a, &DataType::Utf8)?.as_string::<i32>().clone())
            });
        }
        let rows = arrays.first().map_or(args.number_rows, |a| a.len());
        let mut out = StringBuilder::with_capacity(rows, rows * 16);
        let mut text = String::new();
        for row in 0..rows {
            let null = columns.iter().any(|c| match c {
                Values::Int(a) => a.is_null(row),
                Values::Text(a) => a.is_null(row),
            });
            if null {
                out.append_null();
                continue;
            }
            text.clear();
            text.push('[');
            for (i, c) in columns.iter().enumerate() {
                if i > 0 {
                    text.push(',');
                }
                match c {
                    Values::Int(a) => text.push_str(&a.value(row).to_string()),
                    Values::Text(a) => text
                        .push_str(&serde_json::to_string(a.value(row)).expect("a string is JSON")),
                }
            }
            text.push(']');
            out.append_value(&text);
        }
        Ok(ColumnarValue::Array(Arc::new(out.finish())))
    }
}

/// `__ursa_key_struct(id, like)`: the key a text is, as a struct of the type
/// of `like` (whose value is not read); of a list of texts, the list of
/// their keys.
#[derive(Debug, PartialEq, Eq, Hash)]
struct Decode {
    signature: Signature,
}

/// The fields of [`Decode`]'s second argument.
fn like_fields(ty: &DataType) -> Result<&Fields> {
    match ty {
        DataType::Struct(fields) => Ok(fields),
        other => plan_err!("{DECODE}'s second argument must be a struct; got {other}"),
    }
}

impl Decode {
    fn new() -> Self {
        Self {
            signature: Signature::any(2, Volatility::Immutable),
        }
    }

    fn structs(&self, texts: &ArrayRef, fields: &Fields) -> Result<ArrayRef> {
        let texts = cast(texts, &DataType::Utf8)?;
        let texts = texts.as_string::<i32>();
        enum Column {
            Int(Int64Builder),
            Text(StringBuilder),
        }
        let mut columns: Vec<Column> = fields
            .iter()
            .map(|f| match f.data_type().is_integer() {
                true => Column::Int(Int64Builder::with_capacity(texts.len())),
                false => Column::Text(StringBuilder::new()),
            })
            .collect();
        for row in 0..texts.len() {
            let values: Option<Vec<serde_json::Value>> = match texts.is_null(row) {
                true => None,
                false => match serde_json::from_str(texts.value(row)) {
                    Ok(values) => Some(values),
                    Err(_) => return not_a_key(texts.value(row)),
                },
            };
            if values.as_ref().is_some_and(|v| v.len() != columns.len()) {
                return not_a_key(texts.value(row));
            }
            for (i, column) in columns.iter_mut().enumerate() {
                let value = values.as_ref().map(|v| &v[i]);
                match (column, value) {
                    (Column::Int(b), None) => b.append_null(),
                    (Column::Text(b), None) => b.append_null(),
                    (Column::Int(b), Some(v)) => match v.as_i64() {
                        Some(n) => b.append_value(n),
                        None => return not_a_key(texts.value(row)),
                    },
                    (Column::Text(b), Some(v)) => match v.as_str() {
                        Some(s) => b.append_value(s),
                        None => return not_a_key(texts.value(row)),
                    },
                }
            }
        }
        let mut arrays: Vec<ArrayRef> = Vec::with_capacity(columns.len());
        for (column, field) in columns.into_iter().zip(fields) {
            let array: ArrayRef = match column {
                Column::Int(mut b) => Arc::new(b.finish()),
                Column::Text(mut b) => Arc::new(b.finish()),
            };
            arrays.push(cast(&array, field.data_type())?);
        }
        let nulls: Option<NullBuffer> = texts.nulls().cloned();
        Ok(Arc::new(StructArray::try_new(
            fields.clone(),
            arrays,
            nulls,
        )?))
    }
}

fn not_a_key<T>(text: &str) -> Result<T> {
    exec_err!("'{text}' is not the text of a key (this is a bug in Ursa)")
}

impl ScalarUDFImpl for Decode {
    fn name(&self) -> &str {
        DECODE
    }

    fn signature(&self) -> &Signature {
        &self.signature
    }

    fn return_type(&self, arg_types: &[DataType]) -> Result<DataType> {
        let [id, like] = arg_types else {
            return plan_err!("{DECODE} takes two arguments");
        };
        let key = DataType::Struct(like_fields(like)?.clone());
        Ok(match id {
            DataType::List(_) => DataType::List(Arc::new(Field::new_list_field(key, true))),
            _ => key,
        })
    }

    fn invoke_with_args(&self, args: ScalarFunctionArgs) -> Result<ColumnarValue> {
        let fields = like_fields(args.arg_fields[1].data_type())?.clone();
        let texts = match &args.args[0] {
            ColumnarValue::Array(a) => Arc::clone(a),
            ColumnarValue::Scalar(v) => v.to_array_of_size(args.number_rows)?,
        };
        if matches!(texts.data_type(), DataType::Null) {
            let ty = DataType::Struct(fields);
            return Ok(ColumnarValue::Array(new_null_array(&ty, texts.len())));
        }
        if let DataType::List(_) = texts.data_type() {
            let lists = texts.as_list::<i32>();
            let keys = self.structs(lists.values(), &fields)?;
            let field = Arc::new(Field::new_list_field(keys.data_type().clone(), true));
            let list =
                ListArray::try_new(field, lists.offsets().clone(), keys, lists.nulls().cloned())?;
            return Ok(ColumnarValue::Array(Arc::new(list)));
        }
        Ok(ColumnarValue::Array(self.structs(&texts, &fields)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_derived_column_s_name_says_its_columns() {
        let name = column_name(&["a".to_string(), "b_c".to_string()]);
        assert_eq!(name, "__ursa_key_1_a_3_b_c_");
        assert!(is_derived(&name));
        assert_ne!(name, column_name(&["a_b".to_string(), "c".to_string()]));
    }

    #[test]
    fn a_key_s_text_is_shown_as_its_values() {
        assert_eq!(shown_id(r#"'["west",1]'"#), "('west', 1)");
        assert_eq!(shown_id(r#"'["o''brien","x"]'"#), "('o''brien', 'x')");
        for plain in ["7", "'ann'", "'[1]'", "'[1.5,2]'", "'[not json'"] {
            assert_eq!(shown_id(plain), plain);
        }
    }
}
