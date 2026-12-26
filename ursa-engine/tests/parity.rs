//! The SQL engine against a frozen reference fixture, `fixtures/parity.json`:
//! the same graph functions with the same parameters must give the same
//! columns (names and types), the same ids and the same values, floats bit
//! for bit. The exceptions are `neighbors_agg`'s `count` and `n_unique`,
//! integers in SQL and whole floats in the fixture ([`as_counts`]), and
//! component labels, canonical since #150, which the fixture recorded
//! before: they are compared as partitions ([`same_values`]).
//!
//! The traversals return rows of their own; those are compared in order. The
//! traversals' parameters and defaults are compared with the signatures the
//! fixture records, under the fixture's names ([`fixture_name`]).
//!
//! The fixture was recorded once, from release 0.5.0, and cannot be
//! regenerated: a deliberate change to a function's output means editing the
//! fixture by hand, or dropping the case. Its column types are spelled as
//! `pyarrow` spells them ([`type_name`]).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use datafusion::arrow::array::{
    Array, ArrayRef, Float32Array, Float64Array, Int64Array, StringArray, UInt32Array, UInt64Array,
};
use datafusion::arrow::datatypes::DataType;
use datafusion::common::TableReference;
use serde_json::Value;
use ursa_engine::graph::traversal;
use ursa_engine::graph::{index_builds, registry_of, EdgeTable, GraphDef, VertexTable};
use ursa_engine::new_session;

/// A value as the fixture writes it: an id or integer, a string id, a
/// float's bits in hex, or null.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Cell {
    Int(i64),
    Str(String),
    Bits(String),
    Null,
}

/// An Arrow type as the fixture spells it (`pyarrow`'s names).
fn type_name(t: &DataType) -> &'static str {
    match t {
        DataType::Int64 => "int64",
        DataType::Utf8 => "string",
        DataType::Float64 => "double",
        DataType::Float32 => "float",
        DataType::UInt32 => "uint32",
        DataType::UInt64 => "uint64",
        other => panic!("unexpected column type {other}"),
    }
}

fn fixture_cell(v: &Value, fixture_type: &str) -> Cell {
    match (v, fixture_type) {
        (Value::Null, _) => Cell::Null,
        (Value::String(s), "double" | "float") => Cell::Bits(s.clone()),
        (Value::String(s), _) => Cell::Str(s.clone()),
        (Value::Number(n), _) => Cell::Int(n.as_i64().unwrap()),
        (other, _) => panic!("bad cell {other}"),
    }
}

fn sql_cell(column: &ArrayRef, row: usize) -> Cell {
    if column.is_null(row) {
        return Cell::Null;
    }
    let any = column.as_any();
    match column.data_type() {
        DataType::Int64 => Cell::Int(any.downcast_ref::<Int64Array>().unwrap().value(row)),
        DataType::UInt32 => Cell::Int(i64::from(
            any.downcast_ref::<UInt32Array>().unwrap().value(row),
        )),
        DataType::UInt64 => {
            Cell::Int(i64::try_from(any.downcast_ref::<UInt64Array>().unwrap().value(row)).unwrap())
        }
        DataType::Utf8 => Cell::Str(
            any.downcast_ref::<StringArray>()
                .unwrap()
                .value(row)
                .to_string(),
        ),
        DataType::Float64 => Cell::Bits(format!(
            "{:016x}",
            any.downcast_ref::<Float64Array>()
                .unwrap()
                .value(row)
                .to_bits()
        )),
        DataType::Float32 => Cell::Bits(format!(
            "{:08x}",
            any.downcast_ref::<Float32Array>()
                .unwrap()
                .value(row)
                .to_bits()
        )),
        other => panic!("unexpected column type {other}"),
    }
}

/// The fixture's whole-float `double` columns as the `uint32` counts SQL returns:
/// each value must be a whole number, which the count then is.
fn as_counts(
    columns: Vec<(String, String)>,
    rows: Vec<Vec<Cell>>,
) -> (Vec<(String, String)>, Vec<Vec<Cell>>) {
    let doubles: Vec<bool> = columns.iter().map(|(_, t)| t == "double").collect();
    let columns = columns
        .into_iter()
        .map(|(name, t)| match t.as_str() {
            "double" => (name, "uint32".to_string()),
            _ => (name, t),
        })
        .collect();
    let rows = rows
        .into_iter()
        .map(|row| {
            row.into_iter()
                .zip(&doubles)
                .map(|(cell, &double)| match (cell, double) {
                    (Cell::Bits(bits), true) => {
                        let x = f64::from_bits(u64::from_str_radix(&bits, 16).unwrap());
                        assert_eq!(x.fract(), 0.0, "a count of {x}");
                        Cell::Int(x as i64)
                    }
                    (cell, _) => cell,
                })
                .collect()
        })
        .collect();
    (columns, rows)
}

/// Rows keyed by their `id` (the first cell) for a per-node result, whose row
/// order SQL leaves open; in order for a one-row statistic.
fn keyed(rows: Vec<Vec<Cell>>, per_node: bool) -> BTreeMap<Cell, Vec<Cell>> {
    let n = rows.len();
    let map: BTreeMap<Cell, Vec<Cell>> = rows
        .into_iter()
        .enumerate()
        .map(|(i, row)| {
            if per_node {
                (row[0].clone(), row)
            } else {
                (Cell::Int(i as i64), row)
            }
        })
        .collect();
    assert_eq!(map.len(), n, "a repeated id");
    map
}

/// `got` is `expected`, as the module docs say: `connected_components`
/// labels as a partition, every other cell exactly.
fn same_values(
    function: &str,
    got: &BTreeMap<Cell, Vec<Cell>>,
    expected: &BTreeMap<Cell, Vec<Cell>>,
    label: &str,
) {
    assert_eq!(
        got.keys().collect::<Vec<_>>(),
        expected.keys().collect::<Vec<_>>(),
        "{label}: ids"
    );
    let width = expected.values().next().map_or(0, Vec::len);
    for c in 0..width {
        if function == "connected_components" && c > 0 {
            // The same partition: each label maps to one label, both ways.
            let (mut there, mut back) = (BTreeMap::new(), BTreeMap::new());
            for (g, e) in got.values().zip(expected.values()) {
                assert_eq!(
                    there.entry(&g[c]).or_insert(&e[c]),
                    &&e[c],
                    "{label}: partition"
                );
                assert_eq!(
                    back.entry(&e[c]).or_insert(&g[c]),
                    &&g[c],
                    "{label}: partition"
                );
            }
            continue;
        }
        for (id, (g, e)) in got.keys().zip(got.values().zip(expected.values())) {
            assert_eq!(g[c], e[c], "{label}: {id:?}");
        }
    }
}

/// The names the fixture records where SQL's differ (#415 gave every role
/// one name): `(function, SQL name, fixture name)`.
const FIXTURE_NAMES: &[(&str, &str, &str)] = &[
    ("hop", "steps", "n"),
    ("random_walk", "seeds", "start"),
    ("random_walk", "random_seed", "seed"),
    ("random_walk", "id", "node"),
    ("shortest_path", "step", "hop"),
];

/// The fixture's name for SQL's parameter or column `name` of `function`.
fn fixture_name<'a>(function: &str, name: &'a str) -> &'a str {
    FIXTURE_NAMES
        .iter()
        .find(|(f, sql, _)| *f == function && *sql == name)
        .map_or(name, |(_, _, recorded)| recorded)
}

/// The functions and traversals the fixture has cases for.
const FIXTURE_FUNCTIONS: &[&str] = &[
    "avg_path_length",
    "betweenness",
    "closeness",
    "clustering_coefficient",
    "connected_components",
    "degree",
    "density",
    "describe",
    "diameter",
    "label_propagation",
    "layout_fa2",
    "layout_fr",
    "louvain",
    "neighbors_agg",
    "pagerank",
    "triangle_count",
];
const FIXTURE_TRAVERSALS: &[&str] = &["hop", "shortest_path", "random_walk"];

/// Every name [`FIXTURE_NAMES`] maps is one of SQL's.
#[test]
fn fixture_names_are_sql_names() {
    for (function, sql, _) in FIXTURE_NAMES {
        let spec = traversal::lookup(function).unwrap();
        assert!(
            spec.param(sql).is_some() || spec.outputs.iter().any(|o| o.name == *sql),
            "{function} has no {sql}"
        );
    }
}

/// The traversals take the fixture's parameters, under their SQL names
/// ([`fixture_name`]), with its defaults, the node ids first.
#[test]
fn traversal_parameters_match_the_fixture() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/parity.json");
    let document: Value =
        serde_json::from_str(&std::fs::read_to_string(&fixtures).unwrap()).unwrap();
    let signatures = document["traversal_signatures"].as_object().unwrap();
    let shared = || {
        traversal::TRAVERSALS
            .iter()
            .filter(|t| FIXTURE_TRAVERSALS.contains(&t.name))
    };
    assert_eq!(signatures.len(), shared().count());
    for spec in shared() {
        let recorded: Vec<(String, Value)> = signatures[spec.name]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (p[0].as_str().unwrap().to_string(), p[1].clone()))
            .collect();
        let sql: Vec<(String, Value)> = spec
            .params
            .iter()
            // `hop`'s `per_seed` (URSA-180) is SQL's own: the fixture was
            // recorded before it, and its default is the fixture's behaviour.
            .filter(|p| !(spec.name == "hop" && p.name == "per_seed"))
            // As are the ways a walk can step (URSA-195).
            .filter(|p| {
                let ways = [
                    "weight",
                    "direction",
                    "return_factor",
                    "in_out_factor",
                    "restart",
                ];
                !(spec.name == "random_walk" && ways.contains(&p.name))
            })
            .map(|p| {
                let default = match p.default {
                    None => Value::from("<required>"),
                    Some(ursa_core::catalog::Value::Null) => Value::Null,
                    Some(ursa_core::catalog::Value::UInt(u)) => Value::from(u),
                    Some(ursa_core::catalog::Value::Str(s)) => Value::from(s),
                    Some(other) => panic!("{}: unexpected default {other:?}", spec.name),
                };
                (fixture_name(spec.name, p.name).to_string(), default)
            })
            .collect();
        assert_eq!(sql, recorded, "{}", spec.name);
        // The node ids come first, as SQL lists them.
        let first_other = spec.params.iter().position(|p| !p.takes_nodes()).unwrap();
        assert!(spec.params[first_other..].iter().all(|p| !p.takes_nodes()));
    }
}

#[tokio::test]
async fn sql_matches_the_fixture() {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/parity.json");
    let document: Value =
        serde_json::from_str(&std::fs::read_to_string(&fixtures).unwrap()).unwrap();
    let cases = document["cases"].as_array().unwrap();
    assert!(cases.len() >= 100, "the fixture has {} cases", cases.len());

    let ctx = new_session();
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../datasets");
    let mut datasets = Vec::new();
    for case in cases {
        let dataset = case["dataset"].as_str().unwrap();
        if datasets.contains(&dataset) {
            continue;
        }
        datasets.push(dataset);
        let path = data.join(case["csv"].as_str().unwrap());
        // A view (#311): the dataset's edges filtered, over a vertex table of
        // the whole dataset's nodes in its node order, as the fixture
        // recorded it.
        let view = &document["views"][dataset];
        let filter = match view["filter"].as_str() {
            Some(condition) => format!(" WHERE {condition}"),
            None => String::new(),
        };
        ctx.sql(&format!(
            "CREATE VIEW {dataset}_edges AS SELECT * FROM '{}'{filter}",
            path.display()
        ))
        .await
        .unwrap();
        let vertices = match view["vertices"].as_array() {
            Some(ids) => {
                let rows: Vec<String> = ids
                    .iter()
                    .map(|id| match id {
                        Value::String(s) => format!("('{}')", s.replace('\'', "''")),
                        other => format!("({other})"),
                    })
                    .collect();
                ctx.sql(&format!(
                    "CREATE VIEW {dataset}_vertices AS SELECT * FROM (VALUES {}) t(id)",
                    rows.join(", ")
                ))
                .await
                .unwrap();
                Some(VertexTable::new(
                    TableReference::bare(format!("{dataset}_vertices")),
                    "id",
                ))
            }
            None => None,
        };
        registry_of(&ctx).put(GraphDef {
            name: dataset.into(),
            edges: EdgeTable::new(
                TableReference::bare(format!("{dataset}_edges")),
                "src",
                "dst",
            ),
            vertices,
        });
    }

    let mut functions = std::collections::BTreeSet::new();
    let mut weighted = 0;
    let data_dir = data.canonicalize().unwrap();
    for case in cases {
        let function = case["function"].as_str().unwrap();
        let dataset = case["dataset"].as_str().unwrap();
        let args = case["sql_args"]
            .as_str()
            .unwrap()
            .replace("{data}", &data_dir.display().to_string());
        let args = args.as_str();
        functions.insert(function);
        weighted += usize::from(args.contains("weight =>"));
        let expected_columns: Vec<(String, String)> = case["columns"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                (
                    c[0].as_str().unwrap().to_string(),
                    c[1].as_str().unwrap().to_string(),
                )
            })
            .collect();
        let expected: Vec<Vec<Cell>> = case["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                row.as_array()
                    .unwrap()
                    .iter()
                    .zip(&expected_columns)
                    .map(|(v, (_, t))| fixture_cell(v, t))
                    .collect()
            })
            .collect();
        // One deliberate difference: SQL's `neighbors_agg` counts are
        // integers (`UInt32`, as `degree`), where the fixture's are whole
        // floats.
        let counts = function == "neighbors_agg"
            && (args.contains("'count'") || args.contains("'n_unique'"));
        let (expected_columns, expected) = if counts {
            as_counts(expected_columns, expected)
        } else {
            (expected_columns, expected)
        };
        // SQL's hop names its columns (seed, id, distance), the fixture's
        // (src, dst), with no distance (#328): compare the two it has.
        let columns = if function == "hop" {
            "seed AS src, id AS dst"
        } else {
            "*"
        };
        let sql = if args.is_empty() {
            format!("SELECT {columns} FROM {function}({dataset})")
        } else {
            format!("SELECT {columns} FROM {function}({dataset}, {args})")
        };
        let frame = ctx.sql(&sql).await.unwrap_or_else(|e| panic!("{sql}: {e}"));
        // describe's n_dropped_edges and result_cache_bytes came after the
        // fixture: compare the columns it has.
        let frame = match frame
            .schema()
            .index_of_column_by_name(None, "n_dropped_edges")
        {
            Some(_) if function == "describe" => frame
                .drop_columns(&["n_dropped_edges", "result_cache_bytes"])
                .unwrap(),
            // random_walk's start came after the fixture too.
            _ if function == "random_walk" => frame.drop_columns(&["start"]).unwrap(),
            _ => frame,
        };
        let schema = Arc::new(frame.schema().as_arrow().clone());
        let batches = frame
            .collect()
            .await
            .unwrap_or_else(|e| panic!("{sql}: {e}"));
        let columns: Vec<(String, String)> = schema
            .fields()
            .iter()
            .map(|f| {
                (
                    fixture_name(function, f.name()).to_string(),
                    type_name(f.data_type()).to_string(),
                )
            })
            .collect();
        assert_eq!(columns, expected_columns, "{sql}: columns");
        let per_node = columns[0].0 == "id";

        let mut got = Vec::new();
        for batch in &batches {
            for row in 0..batch.num_rows() {
                got.push(
                    batch
                        .columns()
                        .iter()
                        .map(|c| sql_cell(c, row))
                        .collect::<Vec<_>>(),
                );
            }
        }
        if function == "hop" {
            // hop's rows come in no particular order (#452): the same rows.
            let (mut got, mut expected) = (got, expected);
            got.sort();
            expected.sort();
            assert_eq!(got, expected, "{sql}");
        } else if traversal::lookup(function).is_some() {
            assert_eq!(got, expected, "{sql}");
        } else {
            same_values(
                function,
                &keyed(got, per_node),
                &keyed(expected, per_node),
                &sql,
            );
        }
    }
    // Every function the fixture covers ran, and each is still SQL's.
    for name in FIXTURE_FUNCTIONS {
        assert!(functions.contains(name), "no parity case for {name}");
        assert!(
            ursa_engine::graph::functions::lookup(name).is_some(),
            "{name}"
        );
    }
    for name in FIXTURE_TRAVERSALS {
        assert!(functions.contains(name), "no parity case for {name}");
    }
    assert!(weighted >= 5, "{weighted} weighted cases");
    // And graphs with isolated nodes: a vertex table over a filtered view.
    let views = datasets
        .iter()
        .filter(|d| document["views"].get(**d).is_some())
        .count();
    assert!(views >= 2, "{views} graphs with isolated nodes");
    // One index per dataset, however many functions ran over it, weighted or
    // not.
    assert_eq!(index_builds(&ctx), datasets.len() as u64);
}
