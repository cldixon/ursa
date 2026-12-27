//! `ursa_functions()`: the graph functions, as a table.
//!
//! One row per function SQL can call: every algorithm, statistic and
//! aggregation of `ursa_core::catalog` that SQL offers (not the layouts,
//! hidden until the visualization work; see [`functions`]), then the
//! traversals, then `algorithms`, then the generators, which take no graph. The list columns are Arrow lists and
//! structs, not strings, so they stay usable both ways:
//!
//! - from SQL: `unnest(parameters)`, `array_has(directions, 'in')`,
//!   `parameters[1]['default']`;
//! - as JSON (`ursa --format json`), where they are real arrays and objects an agent
//!   reads without parsing a format of ours.
//!
//! Columns:
//!
//! | column       | type                                                     |
//! |--------------|----------------------------------------------------------|
//! | `name`       | the function's name                                      |
//! | `family`     | `algorithm`, `statistic`, `aggregation`, `traversal`, `combinator` or `generator` |
//! | `summary`    | one line on what it computes                             |
//! | `networkx`   | the NetworkX call it matches, or NULL                    |
//! | `parameters` | list of {name, type, default, choices, range, doc}, call order |
//! | `directions` | the `direction =>` values it accepts; empty if none     |
//! | `outputs`    | list of {name, type, nullable, condition}: its columns besides `id` (a per-edge function's start with `src`, `dst`, `edge`) |
//! | `same_as`    | for another system's name, the Ursa function it runs; else NULL |
//! | `duckpgq`    | whether DuckPGQ has the function by this name, with these columns |
//!
//! `outputs` has every column a call can have, in a call's order. An output's
//! `condition` is what a call must be given to have the column, in words
//! (`with per_seed => true`, `with copies`), or NULL when every call has it
//! (URSA-244). A column that every call has, but of a type that depends on the
//! call, says so in its `type`.
//!
//! DuckPGQ's names for Ursa's functions (#298), `weakly_connected_component`
//! and `local_clustering_coefficient`, are rows of their own, last: their own name, column and summary, the parameters
//! of the function they run less the ones the name fixes, and `same_as`
//! naming that function. They are other systems' spellings, not old names of
//! Ursa's own. `duckpgq` is true on them and on `pagerank`, which DuckPGQ
//! has by the same name.
//!
//! A parameter's `type` is how SQL writes it (`number`, `number or NULL`,
//! `integer`, `integer or NULL`, `boolean`, `string`, `expression`, `query`
//! for `neighbors_agg`'s values, and for a traversal's node ids `node ids` or
//! `node id`), and its `default` is the
//! literal SQL would write (`0.85`, `'out'`, `NULL`), or `required`. Its
//! `range` is the numbers it accepts, in words (`between 0 and 1`, `above 0
//! and at most 1`, `at least 1`), or NULL when any value of its type is
//! accepted (#416); a value outside it is an error that says the range. A
//! traversal's node-id output columns, and a per-edge function's `src` and
//! `dst`, have the graph's id type, `Int64 or Utf8`, and `neighbors_agg`'s column a type that depends on its `agg` and
//! its values ([`NEIGHBORS_AGG_TYPE`]).

use std::sync::Arc;

/// The output type `ursa_functions()` gives `label_propagation`, whose column
/// holds the labels it is given, or with `synchronous` node ids.
const LABEL_PROPAGATION_TYPE: &str =
    "UInt32; the labels' type when labels is given; Int64 or Utf8 when synchronous";

/// The output type `ursa_functions()` gives `neighbors_agg`, whose column's
/// type depends on `agg` and the values (`kernels::neighbors_agg_type`).
pub const NEIGHBORS_AGG_TYPE: &str =
    "Float64; UInt32 for count and n_unique; the values' type for min and max of strings, \
     dates or times";

use datafusion::arrow::array::UInt32Array;
use datafusion::arrow::array::{
    ArrayRef, BooleanBuilder, ListBuilder, StringBuilder, StructBuilder,
};
use datafusion::arrow::compute::take_record_batch;
use datafusion::arrow::datatypes::{DataType, Field, Fields, Schema, SchemaRef};
use datafusion::arrow::record_batch::RecordBatch;
use datafusion::catalog::{TableFunctionArgs, TableFunctionImpl, TableProvider};
use datafusion::datasource::MemTable;
use datafusion::error::Result;
use ursa_core::catalog::{ColumnType, Family};

use super::exclude::{EXCLUDE_EDGES, EXCLUSIONS};
use super::functions::{self, plan, sql_value, ALGORITHMS, URSA_FUNCTIONS};
use super::generator::GENERATORS;
use super::partition::CALL_PARAMS;
use super::traversal::{OutputType, TraversalParam, TraversalParamType, TraversalSpec, TRAVERSALS};

/// The `ursa_functions()` table function.
#[derive(Debug)]
pub struct UrsaFunctions;

impl TableFunctionImpl for UrsaFunctions {
    fn call_with_args(&self, args: TableFunctionArgs) -> Result<Arc<dyn TableProvider>> {
        if !args.exprs().is_empty() {
            return Err(plan(format!(
                "{URSA_FUNCTIONS}() takes no arguments: SELECT * FROM {URSA_FUNCTIONS}()"
            )));
        }
        let batch = functions_batch()?;
        Ok(Arc::new(MemTable::try_new(
            batch.schema(),
            vec![vec![batch]],
        )?))
    }
}

fn parameter_fields() -> Fields {
    Fields::from(vec![
        Field::new("name", DataType::Utf8, false),
        Field::new("type", DataType::Utf8, false),
        Field::new("default", DataType::Utf8, false),
        Field::new(
            "choices",
            DataType::List(Arc::new(Field::new("item", DataType::Utf8, true))),
            false,
        ),
        Field::new("range", DataType::Utf8, true),
        Field::new("doc", DataType::Utf8, false),
    ])
}

fn output_fields() -> Fields {
    Fields::from(vec![
        Field::new("name", DataType::Utf8, false),
        Field::new("type", DataType::Utf8, false),
        Field::new("nullable", DataType::Boolean, false),
        Field::new("condition", DataType::Utf8, true),
    ])
}

/// The schema of `ursa_functions()`.
pub fn schema() -> SchemaRef {
    let list = |item: DataType| DataType::List(Arc::new(Field::new("item", item, true)));
    Arc::new(Schema::new(vec![
        Field::new("name", DataType::Utf8, false),
        Field::new("family", DataType::Utf8, false),
        Field::new("summary", DataType::Utf8, false),
        Field::new("networkx", DataType::Utf8, true),
        Field::new(
            "parameters",
            list(DataType::Struct(parameter_fields())),
            false,
        ),
        Field::new("directions", list(DataType::Utf8), false),
        Field::new("outputs", list(DataType::Struct(output_fields())), false),
        Field::new("same_as", DataType::Utf8, true),
        Field::new("duckpgq", DataType::Boolean, false),
    ]))
}

fn family_name(family: Family) -> &'static str {
    match family {
        Family::Algorithm => "algorithm",
        Family::Layout => "layout",
        Family::Aggregation => "aggregation",
        Family::Statistic => "statistic",
    }
}

/// The type of a vector column, whose length is the call's `dimensions`.
const VECTOR_TYPE: &str = "FixedSizeList(dimensions x Float32)";

/// The condition of a column that only a call given node values has
/// ([`functions::needs_node_weights`]).
const WITH_NODE_VALUES: &str = "with values or attribute";

/// The summary of the `algorithms` row.
const ALGORITHMS_SUMMARY: &str = "Several per-node functions over one index, one row per node: \
     algorithms(g, degree(direction => 'both'), community => louvain(seed => 1)). Each argument \
     is a call with named parameters; its column is named by its key or after the function.";

/// The rows of `ursa_functions()`.
pub fn functions_batch() -> Result<RecordBatch> {
    let mut name = StringBuilder::new();
    let mut family = StringBuilder::new();
    let mut summary = StringBuilder::new();
    let mut networkx = StringBuilder::new();
    let mut parameters =
        ListBuilder::new(StructBuilder::from_fields(parameter_fields(), 0)).with_field(Arc::new(
            Field::new("item", DataType::Struct(parameter_fields()), true),
        ));
    let mut directions = ListBuilder::new(StringBuilder::new());
    let mut outputs = ListBuilder::new(StructBuilder::from_fields(output_fields(), 0)).with_field(
        Arc::new(Field::new("item", DataType::Struct(output_fields()), true)),
    );

    let mut same_as = StringBuilder::new();
    let mut duckpgq = BooleanBuilder::new();

    // The catalog's functions, then DuckPGQ's names for some of them (moved
    // to the end below).
    let rows = functions::specs()
        .map(|spec| (spec.name, spec.summary.to_string(), spec, None))
        .chain(
            functions::DUCKPGQ_NAMES
                .iter()
                .map(|d| (d.name, d.summary(), d.spec(), Some(d))),
        );
    for (row_name, row_summary, spec, compat) in rows {
        name.append_value(row_name);
        family.append_value(family_name(spec.family));
        summary.append_value(row_summary);
        networkx.append_option(spec.networkx);
        same_as.append_option(compat.map(|d| d.function));
        duckpgq.append_value(compat.is_some() || functions::DUCKPGQ_SAME.contains(&row_name));
        let params = parameters.values();
        let fixed = |p: &str| compat.is_some_and(|d| d.fixed.iter().any(|(f, _)| *f == p));
        for p in functions::sql_params(spec).filter(|p| !fixed(p.name)) {
            params
                .field_builder::<StringBuilder>(0)
                .expect("name")
                .append_value(p.name);
            params
                .field_builder::<StringBuilder>(1)
                .expect("type")
                .append_value(functions::sql_type(p.name, p.ty));
            params
                .field_builder::<StringBuilder>(2)
                .expect("default")
                .append_value(sql_value(&p.default));
            let choices = params
                .field_builder::<ListBuilder<Box<dyn datafusion::arrow::array::ArrayBuilder>>>(3)
                .expect("choices");
            for c in p.ty.choices() {
                choices
                    .values()
                    .as_any_mut()
                    .downcast_mut::<StringBuilder>()
                    .expect("choices are strings")
                    .append_value(c);
            }
            choices.append(true);
            params
                .field_builder::<StringBuilder>(4)
                .expect("range")
                .append_option(functions::range_text(&p.range));
            params
                .field_builder::<StringBuilder>(5)
                .expect("doc")
                .append_value(functions::sql_doc(p));
            params.append(true);
        }
        // Every catalog function can leave nodes or edges out (URSA-131),
        // and run once per value of an edge column (URSA-169).
        for p in CALL_PARAMS {
            append_param(params, p);
        }
        parameters.append(true);
        for d in spec.directions() {
            directions.values().append_value(d);
        }
        directions.append(true);
        let outs = outputs.values();
        for o in functions::outputs(spec) {
            outs.field_builder::<StringBuilder>(0)
                .expect("name")
                .append_value(compat.map_or(o.name, |d| d.column));
            // A neighbour aggregation's type depends on `agg` and the values.
            let labelled = spec.name == "label_propagation";
            let ty = if spec.reads_attribute() {
                NEIGHBORS_AGG_TYPE.to_string()
            } else if labelled {
                LABEL_PROPAGATION_TYPE.to_string()
            } else if o.ty == ColumnType::Node {
                "Int64 or Utf8".to_string()
            } else if matches!(o.ty, ColumnType::Vector(_)) {
                VECTOR_TYPE.to_string()
            } else {
                functions::output_type(o.ty, &DataType::Null).to_string()
            };
            outs.field_builder::<StringBuilder>(1)
                .expect("type")
                .append_value(ty);
            outs.field_builder::<BooleanBuilder>(2)
                .expect("nullable")
                .append_value(o.nullable || labelled);
            outs.field_builder::<StringBuilder>(3)
                .expect("condition")
                .append_option(functions::needs_node_weights(&o).then_some(WITH_NODE_VALUES));
            outs.append(true);
        }
        outputs.append(true);
    }

    for spec in TRAVERSALS {
        name.append_value(spec.name);
        family.append_value("traversal");
        same_as.append_null();
        duckpgq.append_value(false);
        summary.append_value(spec.summary);
        networkx.append_option(spec.networkx);
        let params = parameters.values();
        // A traversal leaves nodes or edges out as a catalog function does.
        for p in spec.params.iter().chain(EXCLUSIONS.iter().copied()) {
            append_param(params, p);
        }
        parameters.append(true);
        for d in spec.directions() {
            directions.values().append_value(d);
        }
        directions.append(true);
        append_outputs(outputs.values(), spec);
        outputs.append(true);
    }

    name.append_value(ALGORITHMS);
    family.append_value("combinator");
    same_as.append_null();
    duckpgq.append_value(false);
    summary.append_value(ALGORITHMS_SUMMARY);
    networkx.append_null();
    for p in CALL_PARAMS {
        append_param(parameters.values(), p);
    }
    parameters.append(true);
    directions.append(true);
    outputs.append(true);

    // A generator takes no graph, so there is nothing to leave out of it.
    for spec in GENERATORS {
        name.append_value(spec.name);
        family.append_value("generator");
        same_as.append_null();
        duckpgq.append_value(false);
        summary.append_value(spec.summary);
        networkx.append_option(spec.networkx);
        for p in spec.params {
            append_param(parameters.values(), p);
        }
        parameters.append(true);
        directions.append(true);
        append_outputs(outputs.values(), spec);
        outputs.append(true);
    }

    let columns: Vec<ArrayRef> = vec![
        Arc::new(name.finish()),
        Arc::new(family.finish()),
        Arc::new(summary.finish()),
        Arc::new(networkx.finish()),
        Arc::new(parameters.finish()),
        Arc::new(directions.finish()),
        Arc::new(outputs.finish()),
        Arc::new(same_as.finish()),
        Arc::new(duckpgq.finish()),
    ];
    let batch = RecordBatch::try_new(schema(), columns)?;
    // DuckPGQ's names go last, after `algorithms`: they were built beside
    // the catalog's functions, whose code they share.
    let (specs, duckpgq) = (functions::specs().count(), functions::DUCKPGQ_NAMES.len());
    let order: Vec<u32> = (0..specs)
        .chain(specs + duckpgq..batch.num_rows())
        .chain(specs..specs + duckpgq)
        .map(|i| i as u32)
        .collect();
    Ok(take_record_batch(&batch, &UInt32Array::from(order))?)
}

/// The output columns of a traversal or a generator.
fn append_outputs(outs: &mut StructBuilder, spec: &TraversalSpec) {
    for (o, condition) in spec.listed_outputs() {
        let ty = match o.ty {
            OutputType::Id => "Int64 or Utf8".to_string(),
            OutputType::Label if spec.name == "mixing_matrix" => "the values' type".to_string(),
            OutputType::Label => "the labels' type".to_string(),
            OutputType::Time => "the times' type".to_string(),
            other => other.data_type(&DataType::Null, None).to_string(),
        };
        outs.field_builder::<StringBuilder>(0)
            .expect("name")
            .append_value(o.name);
        outs.field_builder::<StringBuilder>(1)
            .expect("type")
            .append_value(ty);
        outs.field_builder::<BooleanBuilder>(2)
            .expect("nullable")
            .append_value(o.nullable);
        outs.field_builder::<StringBuilder>(3)
            .expect("condition")
            .append_option(condition);
        outs.append(true);
    }
}

/// One row of a parameter list: a traversal's parameter, or `exclude` and
/// `exclude_edges`.
fn append_param(params: &mut StructBuilder, p: &TraversalParam) {
    let (ty, choices): (&str, &[&str]) = match &p.ty {
        TraversalParamType::Nodes if p.name == EXCLUDE_EDGES.name => ("query", &[]),
        TraversalParamType::Nodes | TraversalParamType::WeightedNodes => ("node ids", &[]),
        TraversalParamType::Node => ("node id", &[]),
        TraversalParamType::Pairs | TraversalParamType::Labels => ("query", &[]),
        TraversalParamType::Integers => ("list of integers", &[]),
        TraversalParamType::Time => ("expression", &[]),
        TraversalParamType::TimeBound => ("time or NULL", &[]),
        TraversalParamType::Wait => ("number or interval", &[]),
        TraversalParamType::Param(ty) => (functions::sql_type(p.name, *ty), ty.choices()),
    };
    params
        .field_builder::<StringBuilder>(0)
        .expect("name")
        .append_value(p.name);
    params
        .field_builder::<StringBuilder>(1)
        .expect("type")
        .append_value(ty);
    params
        .field_builder::<StringBuilder>(2)
        .expect("default")
        .append_value(p.default.as_ref().map_or("required".to_string(), sql_value));
    let choice_list = params
        .field_builder::<ListBuilder<Box<dyn datafusion::arrow::array::ArrayBuilder>>>(3)
        .expect("choices");
    for c in choices {
        choice_list
            .values()
            .as_any_mut()
            .downcast_mut::<StringBuilder>()
            .expect("choices are strings")
            .append_value(c);
    }
    choice_list.append(true);
    // Only `distances`' `max_distance` has a range.
    params
        .field_builder::<StringBuilder>(4)
        .expect("range")
        .append_option(functions::range_text(&p.range));
    params
        .field_builder::<StringBuilder>(5)
        .expect("doc")
        .append_value(p.doc);
    params.append(true);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_row_per_function() {
        let batch = functions_batch().unwrap();
        let expected = functions::names().count() + functions::DUCKPGQ_NAMES.len();
        assert_eq!(batch.num_rows(), expected);
        assert_eq!(batch.schema(), schema());
    }
}
