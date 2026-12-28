//! Tests for the catalog: the specs, resolution, and the dispatch.

use std::collections::HashSet;
use std::sync::Arc;

use arrow::array::{
    Array, ArrayRef, Float32Array, Float64Array, Int64Array, UInt32Array, UInt64Array,
};
use arrow::datatypes::DataType;

use super::stats::{self, bfs_source_scan, touched_nodes};
use super::*;
use crate::algo::{
    betweenness, clustering_coefficient, neighbor_aggregate, pagerank, triangle_count, AggKind,
    PageRankParams,
};
use crate::topology::{Direction, EdgeMask, Topology};

fn topo(n: usize, src: &[u32], dst: &[u32]) -> Topology {
    Topology::build(n, src.to_vec(), dst.to_vec())
}

fn diamond() -> Topology {
    topo(3, &[0, 0, 1, 2], &[1, 2, 2, 0])
}

/// The triangle 0-1-2, plus 3 hanging off 0 and the chord 1-3.
fn triangly() -> Topology {
    topo(4, &[0, 1, 2, 0, 1], &[1, 2, 0, 3, 3])
}

fn call(name: &str, args: &[(&str, Arg)]) -> Result<Resolved, ParamError> {
    lookup(name).unwrap().resolve(args.iter().cloned())
}

fn s(v: &str) -> Arg {
    Arg::Str(v.into())
}

fn f64s(a: &ArrayRef) -> Vec<f64> {
    a.as_any()
        .downcast_ref::<Float64Array>()
        .unwrap()
        .values()
        .to_vec()
}

fn u64s(a: &ArrayRef) -> Vec<u64> {
    a.as_any()
        .downcast_ref::<UInt64Array>()
        .unwrap()
        .values()
        .to_vec()
}

fn pagerank_call() -> Call {
    Call::PageRank {
        damping: 0.85,
        max_iter: 30,
        tol: 1e-6,
        direction: Direction::Out,
    }
}

// --- the specs ----------------------------------------------------------------

#[test]
fn names_are_unique_and_every_call_finds_its_spec() {
    let names: HashSet<&str> = names().collect();
    assert_eq!(names.len(), FUNCTIONS.len());
    for spec in FUNCTIONS {
        let resolved = spec.resolve(Vec::<(&str, Arg)>::new()).unwrap();
        assert_eq!(resolved.call.name(), spec.name);
        assert!(std::ptr::eq(resolved.call.spec(), spec));
        assert_eq!(resolved.dtype, OutputDtype::F64);
        assert!(!spec.outputs.is_empty(), "{}", spec.name);
        assert!(!spec.summary.is_empty(), "{}", spec.name);
    }
}

#[test]
fn the_catalog_lists_every_function() {
    let mut got: Vec<&str> = FUNCTIONS.iter().map(|s| s.name).collect();
    got.sort_unstable();
    assert_eq!(
        got,
        [
            "algebraic_connectivity",
            "articulation_points",
            "assortativity",
            "avg_neighbor_degree",
            "avg_path_length",
            "betweenness",
            "biconnected_components",
            "bridges",
            "closeness",
            "clustering_coefficient",
            "coloring",
            "connected_components",
            "constraint",
            "core_number",
            "degree",
            "density",
            "describe",
            "diameter",
            "directed_triangles",
            "eccentricity",
            "edge_betweenness",
            "edge_support",
            "effective_size",
            "efficiency",
            "eigenvector",
            "fastrp",
            "fiedler",
            "flow_hierarchy",
            "global_reaching_centrality",
            "harmonic",
            "hits",
            "independent_set",
            "katz",
            "label_propagation",
            "layout_fa2",
            "layout_fr",
            "leiden",
            "local_bridges",
            "local_efficiency",
            "louvain",
            "neighbors_agg",
            "node_reciprocity",
            "pagerank",
            "reaching_centrality",
            "reciprocity",
            "robustness",
            "spanning_tree",
            "strength",
            "transitivity",
            "triangle_count",
            "trophic_incoherence",
            "trophic_level",
            "truss_number",
        ]
    );
}

#[test]
fn pagerank_defaults_are_networkxs() {
    let defaults = |name: &str| -> Vec<(&str, Value)> {
        lookup(name)
            .unwrap()
            .params
            .iter()
            .map(|p| (p.name, p.default))
            .collect()
    };
    use Value::*;
    assert_eq!(
        defaults("pagerank"),
        [
            ("damping", Float(0.85)),
            ("max_iter", UInt(100)),
            ("tol", Float(1e-6)),
            ("weight", Null),
            ("dtype", Str("f64")),
            ("direction", Str("out")),
        ]
    );
    assert_eq!(
        defaults("betweenness"),
        [
            ("sample", Null),
            ("sample_size", Null),
            ("weight", Null),
            ("seed", Null),
            ("dtype", Str("f64")),
            ("direction", Str("out")),
            ("normalized", Bool(false)),
            ("endpoints", Bool(false)),
        ]
    );
    assert_eq!(
        defaults("louvain"),
        [
            ("weight", Null),
            ("resolution", Float(1.0)),
            ("seed", Null),
            ("parallel", Null),
            ("level", Null),
        ]
    );
    assert_eq!(
        defaults("layout_fr"),
        [
            ("iterations", UInt(300)),
            ("k", Float(1.0)),
            ("gravity", Float(0.02)),
            ("seed", Null),
        ]
    );
    assert_eq!(
        defaults("layout_fa2"),
        [
            ("multilevel", Bool(true)),
            ("iterations", Null),
            ("k", Float(1.0)),
            ("gravity", Float(1.0)),
            ("strong_gravity", Bool(false)),
            ("lin_log", Bool(false)),
            ("theta", Null),
            ("jitter_tolerance", Float(1.0)),
            ("compact", Bool(false)),
            ("seed", Null),
        ]
    );
    assert_eq!(
        defaults("label_propagation"),
        [
            ("max_iter", UInt(100)),
            ("weight", Null),
            ("seed", Null),
            ("parallel", Bool(false)),
            ("fixed", Bool(true)),
            ("synchronous", Bool(false)),
        ]
    );
    assert_eq!(
        defaults("closeness"),
        [
            ("weight", Null),
            ("dtype", Str("f64")),
            ("direction", Str("out")),
            ("wf_improved", Bool(true)),
            ("sample", Null),
            ("sample_size", Null),
            ("seed", Null),
        ]
    );
    assert_eq!(
        defaults("harmonic"),
        [
            ("weight", Null),
            ("direction", Str("out")),
            ("sample", Null),
            ("sample_size", Null),
            ("seed", Null),
        ]
    );
    assert_eq!(defaults("connected_components"), [("mode", Str("weak"))]);
    assert_eq!(
        defaults("diameter"),
        [("approximate", Null), ("direction", Str("out"))]
    );
    assert_eq!(
        defaults("describe"),
        [
            ("full", Bool(true)),
            ("direction", Str("out")),
            ("nodes", Str("all")),
        ]
    );
}

#[test]
fn weights_directions_and_dtypes_are_where_listed() {
    let with = |keep: fn(&FunctionSpec) -> bool| -> Vec<&str> {
        let mut v: Vec<&str> = FUNCTIONS
            .iter()
            .filter(|s| keep(s))
            .map(|s| s.name)
            .collect();
        v.sort_unstable();
        v
    };
    assert_eq!(
        with(|s| s.weighted()),
        [
            "algebraic_connectivity",
            "avg_neighbor_degree",
            "betweenness",
            "closeness",
            "clustering_coefficient",
            "constraint",
            "edge_betweenness",
            "effective_size",
            "eigenvector",
            "fastrp",
            "fiedler",
            "flow_hierarchy",
            "harmonic",
            "hits",
            "katz",
            "label_propagation",
            "leiden",
            "louvain",
            "pagerank",
            "spanning_tree",
            "strength",
            "trophic_incoherence",
            "trophic_level"
        ]
    );
    assert_eq!(
        with(|s| s.narrows()),
        [
            "avg_neighbor_degree",
            "betweenness",
            "closeness",
            "clustering_coefficient",
            "eigenvector",
            "katz",
            "neighbors_agg",
            "pagerank",
            "strength"
        ]
    );
    assert_eq!(with(|s| s.reads_attribute()), ["neighbors_agg"]);
    for name in [
        "pagerank",
        "betweenness",
        "edge_betweenness",
        "degree",
        "closeness",
        "harmonic",
        "neighbors_agg",
        "density",
        "describe",
        "strength",
        "eigenvector",
        "katz",
        "avg_neighbor_degree",
        "efficiency",
        "eccentricity",
        "fastrp",
    ] {
        assert_eq!(lookup(name).unwrap().directions(), ALL_DIRECTIONS, "{name}");
    }
    for name in ["reaching_centrality", "global_reaching_centrality"] {
        assert_eq!(lookup(name).unwrap().directions(), ["out", "in"], "{name}");
    }
    for name in [
        "triangle_count",
        "louvain",
        "leiden",
        "layout_fr",
        "connected_components",
        "robustness",
        "spanning_tree",
        "edge_support",
        "truss_number",
        "transitivity",
        "hits",
        "reciprocity",
        "node_reciprocity",
        "directed_triangles",
        "constraint",
        "effective_size",
        "local_efficiency",
        "local_bridges",
        "coloring",
        "independent_set",
        "trophic_level",
        "trophic_incoherence",
        "flow_hierarchy",
        "fiedler",
        "algebraic_connectivity",
    ] {
        assert!(lookup(name).unwrap().directions().is_empty(), "{name}");
    }
}

/// Every per-node function says whether its value is a metric or a category
/// (SQL marks the column with it, #431). A new algorithm is added here, so
/// its kind is a decision and not the default.
#[test]
fn every_per_node_value_is_a_metric_or_a_category() {
    use super::OutputKind::{Category, Metric, Vector};
    let kinds: Vec<(&str, Option<super::OutputKind>)> = FUNCTIONS
        .iter()
        .map(|s| (s.name, s.output_kind()))
        .collect();
    assert_eq!(
        kinds,
        [
            ("degree", Some(Metric)),
            ("pagerank", Some(Metric)),
            ("connected_components", Some(Category)),
            ("triangle_count", Some(Metric)),
            ("clustering_coefficient", Some(Metric)),
            ("betweenness", Some(Metric)),
            ("closeness", Some(Metric)),
            ("harmonic", Some(Metric)),
            ("label_propagation", Some(Category)),
            ("louvain", Some(Category)),
            ("leiden", Some(Category)),
            ("articulation_points", Some(Metric)),
            // Its columns are the edge keys, which carry roles of their own;
            // a value column would be a metric.
            ("bridges", Some(Metric)),
            // Which block the edge is in.
            ("biconnected_components", Some(Category)),
            // Its value column, after the keys, is a metric.
            ("edge_betweenness", Some(Metric)),
            // As edge_betweenness: the keys, then the edge's weight.
            ("spanning_tree", Some(Metric)),
            ("core_number", Some(Metric)),
            // As edge_betweenness: the keys, then a count per edge.
            ("edge_support", Some(Metric)),
            ("truss_number", Some(Metric)),
            ("local_bridges", Some(Metric)),
            ("strength", Some(Metric)),
            ("eigenvector", Some(Metric)),
            ("katz", Some(Metric)),
            // Its removal order and the size left are both quantities.
            ("fiedler", Some(Metric)),
            ("robustness", Some(Metric)),
            ("hits", Some(Metric)),
            ("avg_neighbor_degree", Some(Metric)),
            ("eccentricity", Some(Metric)),
            ("node_reciprocity", Some(Metric)),
            ("directed_triangles", Some(Metric)),
            ("trophic_level", Some(Metric)),
            ("reaching_centrality", Some(Metric)),
            ("constraint", Some(Metric)),
            ("effective_size", Some(Metric)),
            ("local_efficiency", Some(Metric)),
            // A color is a label: its number says nothing.
            ("coloring", Some(Category)),
            // A boolean, as articulation_points' first column.
            ("independent_set", Some(Metric)),
            ("fastrp", Some(Vector)),
            ("layout_fa2", None),
            ("layout_fr", None),
            ("neighbors_agg", Some(Metric)),
            ("density", None),
            ("avg_path_length", None),
            ("diameter", None),
            ("transitivity", None),
            ("assortativity", None),
            ("algebraic_connectivity", None),
            ("efficiency", None),
            ("reciprocity", None),
            ("trophic_incoherence", None),
            ("flow_hierarchy", None),
            ("global_reaching_centrality", None),
            ("describe", None),
        ]
    );
}

#[test]
fn outputs_and_their_types() {
    for spec in FUNCTIONS {
        // A narrowable function has one Float64 output to narrow.
        if spec.narrows() {
            assert_eq!(spec.outputs.len(), 1, "{}", spec.name);
            assert_eq!(spec.outputs[0].ty, ColumnType::Float64, "{}", spec.name);
        }
        // A single-output function's column is named after it; `fastrp` is
        // the name of a method, not of what it gives, and `coloring` gives
        // each node a color.
        if spec.outputs.len() == 1 && !["fastrp", "coloring"].contains(&spec.name) {
            assert_eq!(spec.outputs[0].name, spec.name);
        }
        // Statistics are one row; everything else is per node.
        assert_eq!(
            spec.shape == Shape::OneRow,
            spec.family == Family::Statistic,
            "{}",
            spec.name
        );
        // A choice's default is one of its choices.
        for p in spec.params {
            if let Value::Str(d) = p.default {
                assert!(p.ty.choices().contains(&d), "{}.{}", spec.name, p.name);
            }
        }
    }
    let types = |name: &str| -> Vec<(&str, DataType)> {
        lookup(name)
            .unwrap()
            .outputs
            .iter()
            .map(|o| (o.name, o.ty.data_type()))
            .collect()
    };
    assert_eq!(types("degree"), [("degree", DataType::UInt32)]);
    // A hub can be in more triangles than a `u32` counts (URSA-68).
    assert_eq!(
        types("triangle_count"),
        [("triangle_count", DataType::UInt64)]
    );
    assert_eq!(
        types("layout_fr"),
        [("x", DataType::Float32), ("y", DataType::Float32)]
    );
    assert_eq!(
        types("fastrp"),
        [(
            "embedding",
            DataType::new_fixed_size_list(DataType::Float32, 128, true)
        )]
    );
    // As long as the call says.
    let short = lookup("fastrp")
        .unwrap()
        .resolve([("dimensions", Arg::Int(3))])
        .unwrap();
    assert_eq!(short.call.output_type(0), Some(ColumnType::Vector(3)));
    assert_eq!(types("diameter"), [("diameter", DataType::Int64)]);
    assert_eq!(
        types("articulation_points"),
        [
            ("articulation_point", DataType::Boolean),
            ("pieces", DataType::UInt32),
            ("stranded", DataType::UInt32),
        ]
    );
    // A per-edge function opens with the edge's keys.
    for spec in FUNCTIONS.iter().filter(|s| s.shape == Shape::PerEdge) {
        let keys: Vec<(&str, ColumnType)> =
            spec.outputs[..3].iter().map(|o| (o.name, o.ty)).collect();
        let want: Vec<(&str, ColumnType)> = EDGE_KEYS.iter().map(|o| (o.name, o.ty)).collect();
        assert_eq!(keys, want, "{}", spec.name);
    }
    let describe = lookup("describe").unwrap().outputs;
    assert_eq!(describe.len(), 5);
    assert!(describe[4].nullable && !describe[0].nullable);
}

// --- resolution ---------------------------------------------------------------

#[test]
fn resolves_arguments_and_fills_defaults() {
    let r = call(
        "pagerank",
        &[
            ("damping", Arg::Float(0.9)),
            ("max_iter", Arg::Int(100)),
            ("direction", s("both")),
            ("dtype", s("f32")),
        ],
    )
    .unwrap();
    assert_eq!(
        r.call,
        Call::PageRank {
            damping: 0.9,
            max_iter: 100,
            tol: 1e-6,
            direction: Direction::Both,
        }
    );
    assert_eq!(r.dtype, OutputDtype::F32);
    // An integer is a number; a null seed is the default.
    assert_eq!(
        call(
            "louvain",
            &[("resolution", Arg::Int(2)), ("seed", Arg::Null)]
        )
        .unwrap()
        .call,
        Call::Louvain {
            resolution: 2.0,
            seed: None,
            parallel: None,
            level: None,
        }
    );
    // `parallel` unsaid or null is the kernel's choice; said, it is kept.
    for (arg, parallel) in [
        (Arg::Null, None),
        (Arg::Bool(true), Some(true)),
        (Arg::Bool(false), Some(false)),
    ] {
        assert_eq!(
            call("louvain", &[("parallel", arg)]).unwrap().call,
            Call::Louvain {
                resolution: 1.0,
                seed: None,
                parallel,
                level: None,
            }
        );
    }
    assert_eq!(
        call("connected_components", &[("mode", s("strong"))])
            .unwrap()
            .call,
        Call::ConnectedComponents { strong: true }
    );
    assert_eq!(
        call("neighbors_agg", &[("agg", s("n_unique"))])
            .unwrap()
            .call,
        Call::NeighborAgg {
            direction: Direction::Out,
            agg: AggKind::NUnique
        }
    );
    assert_eq!(
        call(
            "describe",
            &[("nodes", s("touched")), ("full", Arg::Bool(true))]
        )
        .unwrap()
        .call,
        Call::Describe {
            full: true,
            direction: Direction::Out,
            touched: true
        }
    );
}

#[test]
fn values_round_trip_through_resolve() {
    for spec in FUNCTIONS {
        let call = spec.resolve(Vec::<(&str, Arg)>::new()).unwrap().call;
        let args: Vec<(&str, Arg)> = call
            .values()
            .into_iter()
            .map(|(p, v)| {
                let arg = match v {
                    Value::Null => Arg::Null,
                    Value::Bool(b) => Arg::Bool(b),
                    Value::UInt(u) => Arg::Int(u.into()),
                    Value::Float(f) => Arg::Float(f),
                    Value::Str(s) => Arg::Str(s.into()),
                    Value::List(l) => {
                        Arg::List(l.as_slice().iter().map(|&x| Arg::Float(x)).collect())
                    }
                };
                (p.name, arg)
            })
            .collect();
        assert_eq!(spec.resolve(args).unwrap().call, call, "{}", spec.name);
    }
}

/// A list of numbers is checked for its length and what is in it, and tells
/// calls apart.
#[test]
fn checks_lists() {
    let weights = |items: Vec<Arg>| call("fastrp", &[("iteration_weights", Arg::List(items))]);
    for bad in [
        vec![],
        vec![Arg::Int(1); 17],
        vec![Arg::Int(1), Arg::Null],
        vec![Arg::Float(f64::NAN)],
    ] {
        assert!(
            matches!(
                weights(bad.clone()),
                Err(ParamError {
                    kind: ParamErrorKind::Expected(Expected::NumberList),
                    ..
                })
            ),
            "{bad:?}"
        );
    }
    assert!(weights(vec![Arg::Int(1); 16]).is_ok());
    let default = call("fastrp", &[]).unwrap();
    let same = weights(vec![Arg::Int(0), Arg::Float(1.0), Arg::Int(1)]);
    assert_eq!(same.unwrap(), default);
    let longer = weights(vec![Arg::Int(0), Arg::Int(1), Arg::Int(1), Arg::Int(0)]);
    assert_ne!(longer.unwrap(), default);
}

/// A number outside a parameter's range is refused, with the range (#416);
/// the ends that are values, and a null, are accepted.
#[test]
fn checks_ranges() {
    use super::Range;
    let out_of = |function: &str, param: &str, arg: Arg| match call(function, &[(param, arg)]) {
        Err(ParamError {
            kind: ParamErrorKind::OutOfRange(range),
            ..
        }) => range.describe().unwrap(),
        other => panic!("{function}({param}) should be out of range: {other:?}"),
    };
    assert_eq!(
        out_of("pagerank", "damping", Arg::Int(-1)),
        "between 0 and 1"
    );
    assert_eq!(
        out_of("pagerank", "damping", Arg::Float(1.5)),
        "between 0 and 1"
    );
    assert_eq!(out_of("pagerank", "max_iter", Arg::Int(0)), "at least 1");
    assert_eq!(out_of("pagerank", "tol", Arg::Float(-1e-9)), "at least 0");
    assert_eq!(
        out_of("label_propagation", "max_iter", Arg::Int(0)),
        "at least 1"
    );
    for bad in [Arg::Int(2), Arg::Int(-1), Arg::Int(0), Arg::Float(1.0001)] {
        for function in ["betweenness", "closeness", "avg_path_length"] {
            assert_eq!(
                out_of(function, "sample", bad.clone()),
                "above 0 and at most 1"
            );
        }
    }
    assert_eq!(out_of("louvain", "resolution", Arg::Int(-1)), "above 0");
    assert_eq!(out_of("louvain", "resolution", Arg::Float(0.0)), "above 0");
    for function in ["layout_fa2", "layout_fr"] {
        assert_eq!(out_of(function, "k", Arg::Int(0)), "above 0");
    }
    assert_eq!(
        out_of("layout_fa2", "gravity", Arg::Float(-0.1)),
        "at least 0"
    );
    assert_eq!(
        out_of("layout_fr", "gravity", Arg::Float(-0.1)),
        "at least 0"
    );
    assert_eq!(out_of("layout_fa2", "theta", Arg::Int(-1)), "at least 0");
    assert_eq!(
        out_of("layout_fa2", "jitter_tolerance", Arg::Int(0)),
        "above 0"
    );

    for (function, param, arg) in [
        ("pagerank", "damping", Arg::Int(0)),
        ("pagerank", "damping", Arg::Int(1)),
        ("pagerank", "max_iter", Arg::Int(1)),
        ("pagerank", "tol", Arg::Float(0.0)),
        ("betweenness", "sample", Arg::Float(1.0)),
        ("betweenness", "sample", Arg::Float(f64::MIN_POSITIVE)),
        ("betweenness", "sample", Arg::Null),
        ("avg_path_length", "sample", Arg::Int(1)),
        ("layout_fa2", "gravity", Arg::Int(0)),
        ("layout_fa2", "theta", Arg::Int(0)),
        ("layout_fa2", "theta", Arg::Null),
        ("layout_fa2", "iterations", Arg::Int(0)),
        ("layout_fr", "iterations", Arg::Int(0)),
    ] {
        assert!(
            call(function, &[(param, arg)]).is_ok(),
            "{function} {param}"
        );
    }

    // Every default is in its parameter's range, and only numbers have one.
    for spec in FUNCTIONS {
        for p in spec.params {
            match p.default {
                Value::Float(f) => assert!(p.range.contains(f), "{} {}", spec.name, p.name),
                Value::UInt(u) => assert!(p.range.contains(u as f64), "{} {}", spec.name, p.name),
                _ => {}
            }
            let numeric = matches!(
                p.ty,
                ParamType::Float
                    | ParamType::OptionalFloat
                    | ParamType::Count
                    | ParamType::OptionalCount
            );
            assert!(numeric || !p.range.is_limited(), "{} {}", spec.name, p.name);
        }
    }

    assert_eq!(Range::ANY.describe(), None);
    assert!(Range::ANY.contains(-1e300));
    assert_eq!(
        ParamError {
            function: "pagerank",
            param: "damping".into(),
            kind: ParamErrorKind::OutOfRange(Range::between(0.0, 1.0)),
        }
        .to_string(),
        "pagerank(): 'damping' must be between 0 and 1"
    );
}

fn kind(r: Result<Resolved, ParamError>) -> (String, ParamErrorKind) {
    let e = r.unwrap_err();
    (e.param, e.kind)
}

#[test]
fn reports_bad_arguments_structurally() {
    use ParamErrorKind::*;
    assert_eq!(
        kind(call("pagerank", &[("dampng", Arg::Float(0.9))])),
        ("dampng".into(), Unknown)
    );
    assert_eq!(
        kind(call(
            "pagerank",
            &[("tol", Arg::Float(0.1)), ("tol", Arg::Float(0.2))]
        )),
        ("tol".into(), Duplicate)
    );
    assert_eq!(
        kind(call("pagerank", &[("damping", s("high"))])),
        ("damping".into(), Expected(super::Expected::Number))
    );
    assert_eq!(
        kind(call("pagerank", &[("damping", Arg::Float(f64::NAN))])),
        ("damping".into(), Expected(super::Expected::FiniteNumber))
    );
    for bad in [Arg::Int(-1), Arg::Float(2.5), Arg::Int(1 << 32), Arg::Null] {
        assert_eq!(
            kind(call("pagerank", &[("max_iter", bad)])),
            ("max_iter".into(), Expected(super::Expected::Count))
        );
    }
    assert_eq!(
        kind(call("louvain", &[("seed", Arg::Int(-3))])),
        ("seed".into(), Expected(super::Expected::Seed))
    );
    assert_eq!(
        kind(call("betweenness", &[("sample", s("x"))])),
        ("sample".into(), Expected(super::Expected::NumberOrNull))
    );
    assert_eq!(
        kind(call("diameter", &[("approximate", Arg::Int(1))])),
        ("approximate".into(), Expected(super::Expected::BoolOrNull))
    );
    assert_eq!(
        kind(call("pagerank", &[("direction", s("up"))])),
        ("direction".into(), NotOneOf(ALL_DIRECTIONS))
    );
    assert_eq!(
        kind(call("degree", &[("direction", Arg::Int(1))])),
        ("direction".into(), NotOneOf(ALL_DIRECTIONS))
    );
    assert_eq!(
        kind(call("connected_components", &[("mode", Arg::Null)])),
        ("mode".into(), NotOneOf(&["weak", "strong"]))
    );
    assert_eq!(
        kind(call("pagerank", &[("dtype", s("f16"))])),
        ("dtype".into(), NotOneOf(&["f64", "f32"]))
    );
    assert_eq!(
        kind(call("pagerank", &[("weight", s("w"))])),
        ("weight".into(), Expression)
    );
    // A null weight is unweighted.
    assert!(call("pagerank", &[("weight", Arg::Null)]).is_ok());
}

#[test]
fn the_first_bad_argument_in_the_order_given_is_reported() {
    let bad_seed = ("seed", Arg::Int(-1));
    let bad_max = ("max_iter", Arg::Int(-1));
    assert_eq!(
        call("label_propagation", &[bad_seed.clone(), bad_max.clone()])
            .unwrap_err()
            .param,
        "seed"
    );
    assert_eq!(
        call("label_propagation", &[bad_max, bad_seed])
            .unwrap_err()
            .param,
        "max_iter"
    );
}

#[test]
fn param_errors_have_a_plain_message() {
    let e = call("pagerank", &[("direction", s("up"))]).unwrap_err();
    assert_eq!(
        e.to_string(),
        "pagerank(): 'direction' must be one of 'out', 'in', 'both'"
    );
}

#[test]
fn calls_compare_by_their_parameters() {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let hash = |c: &Call| {
        let mut h = DefaultHasher::new();
        c.hash(&mut h);
        h.finish()
    };
    let a = pagerank_call();
    assert_eq!(a, pagerank_call());
    assert_eq!(hash(&a), hash(&pagerank_call()));
    let other = Call::PageRank {
        damping: 0.5,
        max_iter: 30,
        tol: 1e-6,
        direction: Direction::Out,
    };
    assert_ne!(a, other);
    // A null seed never collides with a zero one.
    assert_ne!(
        Call::LabelPropagation {
            max_iter: 20,
            seed: None,
            parallel: false,
            fixed: true,
            synchronous: false,
        },
        Call::LabelPropagation {
            max_iter: 20,
            seed: Some(0),
            parallel: false,
            fixed: true,
            synchronous: false,
        }
    );
    // Different functions with the same parameters differ.
    assert_ne!(
        Call::Strength {
            direction: Direction::Out
        },
        Call::Harmonic {
            direction: Direction::Out,
            sample: None,
            sample_size: None,
            seed: None,
        }
    );
    assert_ne!(
        Call::Closeness {
            direction: Direction::Out,
            wf_improved: true,
            sample: None,
            sample_size: None,
            seed: None,
        },
        Call::Closeness {
            direction: Direction::Out,
            wf_improved: false,
            sample: None,
            sample_size: None,
            seed: None,
        }
    );
    assert!(a.cmp(&other).is_ne());
}

// --- dispatch -----------------------------------------------------------------

#[test]
fn a_repeated_call_runs_once() {
    let t = diamond();
    let mut eval = Evaluator::new(&t, None);
    let a = eval
        .column(&pagerank_call(), Inputs::default(), 0, OutputDtype::F64)
        .unwrap();
    let b = eval
        .column(&pagerank_call(), Inputs::default(), 0, OutputDtype::F64)
        .unwrap();
    assert_eq!(eval.memo.len(), 1);
    // The same allocation: the second cannot have re-run the kernel.
    assert!(Arc::ptr_eq(&a, &b));
}

#[test]
fn the_dtype_narrows_after_the_shared_run() {
    let t = diamond();
    let mut eval = Evaluator::new(&t, None);
    let wide = eval
        .column(&pagerank_call(), Inputs::default(), 0, OutputDtype::F64)
        .unwrap();
    let narrow = eval
        .column(&pagerank_call(), Inputs::default(), 0, OutputDtype::F32)
        .unwrap();
    assert_eq!(eval.memo.len(), 1, "narrowing happens after the memo");
    assert_eq!(narrow.data_type(), &DataType::Float32);
    let narrow = narrow.as_any().downcast_ref::<Float32Array>().unwrap();
    for (i, w) in f64s(&wide).into_iter().enumerate() {
        assert_eq!(narrow.value(i), w as f32);
    }
}

#[test]
fn differing_calls_do_not_share() {
    let t = diamond();
    let mut eval = Evaluator::new(&t, None);
    let other = Call::PageRank {
        damping: 0.5,
        max_iter: 30,
        tol: 1e-6,
        direction: Direction::Out,
    };
    let degree = Call::Degree {
        direction: Direction::Out,
        normalized: false,
    };
    for c in [pagerank_call(), other, degree] {
        eval.evaluate(&c, Inputs::default()).unwrap();
    }
    assert_eq!(eval.memo.len(), 3);
}

#[test]
fn a_layout_runs_once_for_both_columns() {
    let t = diamond();
    let mut eval = Evaluator::new(&t, None);
    let layout = Call::LayoutFr {
        iterations: 20,
        k: 1.0,
        gravity: 0.02,
        seed: Some(1),
    };
    let x = eval
        .column(&layout, Inputs::default(), 0, OutputDtype::F64)
        .unwrap();
    let y = eval
        .column(&layout, Inputs::default(), 1, OutputDtype::F64)
        .unwrap();
    assert_eq!(eval.memo.len(), 1, "x and y share one run");
    assert_eq!(x.data_type(), &DataType::Float32);
    assert!(!Arc::ptr_eq(&x, &y));
    let fa2 = lookup("layout_fa2")
        .unwrap()
        .resolve(Vec::<(&str, Arg)>::new())
        .unwrap()
        .call;
    eval.evaluate(&fa2, Inputs::default()).unwrap();
    assert_eq!(eval.memo.len(), 2, "a different layout is a different run");
    assert_eq!(
        eval.column(&layout, Inputs::default(), 2, OutputDtype::F64)
            .unwrap_err(),
        DispatchError::NoSuchOutput {
            function: "layout_fr",
            output: 2
        }
    );
}

#[test]
fn the_triangle_family_shares_one_pass_and_matches_the_kernels() {
    let t = triangly();
    let mask = EdgeMask::from_bools(&[true, true, true, false, true]);
    for mask in [None, Some(&mask)] {
        let mut eval = Evaluator::new(&t, mask);
        let tri = eval
            .evaluate(&Call::TriangleCount, Inputs::default())
            .unwrap();
        let first = eval.triangles.as_ref().unwrap().0.as_ptr();
        let cc = eval
            .evaluate(
                &Call::ClusteringCoefficient { mode: "undirected" },
                Inputs::default(),
            )
            .unwrap();
        let second = eval.triangles.as_ref().unwrap().0.as_ptr();
        assert_eq!(first, second, "clustering re-ran the triangle pass");
        assert_eq!(u64s(&tri[0]), triangle_count(&t, mask));
        // Exact: the shared path runs the identical float operations.
        assert_eq!(f64s(&cc[0]), clustering_coefficient(&t, mask));
    }
}

#[test]
fn the_lowpoint_pair_shares_one_search_and_matches_the_kernels() {
    use arrow::array::{BooleanArray, UInt32Array};
    let u32s = |a: &ArrayRef| -> Vec<u32> {
        a.as_any()
            .downcast_ref::<UInt32Array>()
            .unwrap()
            .values()
            .to_vec()
    };
    // The triangle 0-1-2 with a tail 2 -> 3 -> 4, and node 5 alone.
    let t = topo(6, &[0, 1, 2, 2, 3], &[1, 2, 0, 3, 4]);
    let mask = EdgeMask::from_bools(&[true, true, false, true, true]);
    for mask in [None, Some(&mask)] {
        let mut eval = Evaluator::new(&t, mask);
        let points = eval
            .evaluate(&Call::ArticulationPoints, Inputs::default())
            .unwrap();
        let first = eval.lowpoint.as_ref().unwrap() as *const _;
        let bridges = eval.evaluate(&Call::Bridges, Inputs::default()).unwrap();
        assert!(std::ptr::eq(first, eval.lowpoint.as_ref().unwrap()));
        let want = crate::algo::articulation_points(&t, mask);
        let is_cut = points[0].as_any().downcast_ref::<BooleanArray>().unwrap();
        assert_eq!(
            is_cut.iter().map(Option::unwrap).collect::<Vec<_>>(),
            want.is_cut
        );
        assert_eq!(u32s(&points[1]), want.pieces);
        assert_eq!(u32s(&points[2]), want.stranded);
        let want = crate::algo::bridges(&t, mask);
        assert_eq!(
            (u32s(&bridges[0]), u32s(&bridges[1]), u32s(&bridges[2])),
            (want.src, want.dst, want.edge)
        );
    }
    // Unmasked: 2 and 3 are cut vertices; 2-3 and 3-4 the bridges.
    let mut eval = Evaluator::new(&t, None);
    let bridges = eval.evaluate(&Call::Bridges, Inputs::default()).unwrap();
    assert_eq!(u32s(&bridges[2]), [3, 4]);
    let core = eval.evaluate(&Call::CoreNumber, Inputs::default()).unwrap();
    assert_eq!(u32s(&core[0]), [2, 2, 2, 1, 1, 0]);
}

#[test]
fn the_triangle_family_survives_an_empty_graph() {
    let t = topo(0, &[], &[]);
    let mut eval = Evaluator::new(&t, None);
    let tri = eval
        .evaluate(&Call::TriangleCount, Inputs::default())
        .unwrap();
    let cc = eval
        .evaluate(
            &Call::ClusteringCoefficient { mode: "undirected" },
            Inputs::default(),
        )
        .unwrap();
    assert_eq!((tri[0].len(), tri[0].data_type()), (0, &DataType::UInt64));
    assert_eq!((cc[0].len(), cc[0].data_type()), (0, &DataType::Float64));
}

#[test]
fn both_directions_read_the_symmetric_view() {
    let t = triangly();
    let mut eval = Evaluator::new(&t, None);
    let both = |direction| Call::PageRank {
        damping: 0.85,
        max_iter: 30,
        tol: 1e-6,
        direction,
    };
    let params = PageRankParams {
        damping: 0.85,
        max_iter: 30,
        tol: 1e-6,
    };
    let pr = eval
        .evaluate(&both(Direction::Both), Inputs::default())
        .unwrap();
    assert_eq!(f64s(&pr[0]), pagerank(t.symmetric(), None, params).scores);
    let bc = eval
        .evaluate(
            &Call::Betweenness {
                sample: None,
                sample_size: None,
                seed: None,
                direction: Direction::Both,
                normalized: false,
                endpoints: false,
            },
            Inputs::default(),
        )
        .unwrap();
    let full = betweenness(t.symmetric(), None, None, None);
    let halved: Vec<f64> = full.into_iter().map(|x| x * 0.5).collect();
    assert_eq!(f64s(&bc[0]), halved);
}

/// `direction => 'in'` of `pagerank` and `betweenness` (#415) is the
/// out-direction kernel over the reversed rows, weighted, masked or not.
#[test]
fn in_reads_the_reversed_graph() {
    let (src, dst) = ([0, 1, 2, 0, 1, 3], [1, 2, 0, 3, 3, 2]);
    let t = topo(4, &src, &dst);
    let reversed = topo(4, &dst, &src);
    let weights = vec![1.0, 2.0, 1.0, 3.0, 1.0, 5.0];
    let mask = EdgeMask::from_bools(&[true, true, false, true, true, true]);
    let pagerank_call = |direction| Call::PageRank {
        damping: 0.85,
        max_iter: 100,
        tol: 1e-12,
        direction,
    };
    let betweenness_call = |direction| Call::Betweenness {
        sample: None,
        sample_size: None,
        seed: None,
        direction,
        normalized: false,
        endpoints: false,
    };
    for mask in [None, Some(&mask)] {
        for weights in [None, Some(weights.as_slice())] {
            let inputs = Inputs {
                weights,
                attribute: None,
            };
            for call in [pagerank_call, betweenness_call] {
                let got = Evaluator::new(&t, mask)
                    .evaluate(&call(Direction::In), inputs)
                    .unwrap();
                let want = Evaluator::new(&reversed, mask)
                    .evaluate(&call(Direction::Out), inputs)
                    .unwrap();
                let (got, want) = (f64s(&got[0]), f64s(&want[0]));
                assert_eq!(got.len(), want.len());
                for (g, w) in got.iter().zip(&want) {
                    assert!(
                        (g - w).abs() < 1e-12,
                        "{:?}: {got:?} {want:?}",
                        call(Direction::In)
                    );
                }
            }
        }
    }
    // Reversing every shortest path keeps exact betweenness.
    let out = Evaluator::new(&t, None)
        .evaluate(&betweenness_call(Direction::Out), Inputs::default())
        .unwrap();
    let inn = Evaluator::new(&t, None)
        .evaluate(&betweenness_call(Direction::In), Inputs::default())
        .unwrap();
    for (o, i) in f64s(&out[0]).iter().zip(f64s(&inn[0])) {
        assert!((o - i).abs() < 1e-12);
    }
    assert!(call("pagerank", &[("direction", s("in"))]).is_ok());
    assert!(call("betweenness", &[("direction", s("in"))]).is_ok());
}

/// `closeness` scales by the share reached unless `wf_improved => false`, and
/// `harmonic` sums inverse distances (URSA-127), each direction, weighted or
/// not, as NetworkX does on the reversed graph (`out`), the graph (`in`) and
/// the undirected one (`both`).
#[test]
fn closeness_and_harmonic_match_networkx() {
    // The directed path 0->1->2 and the separate edge 3->4, weights 1, 2, 4.
    // Expected values from NetworkX 3.7: G = nx.DiGraph() over nodes 0..4
    // with those edges and weights, H = G.reverse() (out), G (in) or
    // nx.Graph(G) (both), then nx.closeness_centrality(H, distance=d),
    // nx.closeness_centrality(H, distance=d, wf_improved=False) and
    // nx.harmonic_centrality(H, distance=d), d None or "weight".
    let t = topo(5, &[0, 1, 3], &[1, 2, 4]);
    let weights = [1.0, 2.0, 4.0];
    type Case = (bool, &'static str, [f64; 5], [f64; 5], [f64; 5]);
    #[rustfmt::skip]
    let cases: [Case; 6] = [
        (false, "out", [0.3333333333333333, 0.25, 0.0, 0.25, 0.0],
         [0.6666666666666666, 1.0, 0.0, 1.0, 0.0], [1.5, 1.0, 0.0, 1.0, 0.0]),
        (false, "in", [0.0, 0.25, 0.3333333333333333, 0.0, 0.25],
         [0.0, 1.0, 0.6666666666666666, 0.0, 1.0], [0.0, 1.0, 1.5, 0.0, 1.0]),
        (false, "both", [0.3333333333333333, 0.5, 0.3333333333333333, 0.25, 0.25],
         [0.6666666666666666, 1.0, 0.6666666666666666, 1.0, 1.0], [1.5, 2.0, 1.5, 1.0, 1.0]),
        (true, "out", [0.25, 0.125, 0.0, 0.0625, 0.0],
         [0.5, 0.5, 0.0, 0.25, 0.0], [1.3333333333333333, 0.5, 0.0, 0.25, 0.0]),
        (true, "in", [0.0, 0.25, 0.2, 0.0, 0.0625],
         [0.0, 1.0, 0.4, 0.0, 0.25], [0.0, 1.0, 0.8333333333333333, 0.0, 0.25]),
        (true, "both", [0.25, 0.3333333333333333, 0.2, 0.0625, 0.0625],
         [0.5, 0.6666666666666666, 0.4, 0.25, 0.25],
         [1.3333333333333333, 1.5, 0.8333333333333333, 0.25, 0.25]),
    ];
    for (weighted, direction, scaled, unscaled, harmonic) in cases {
        let inputs = Inputs {
            weights: weighted.then_some(&weights[..]),
            attribute: None,
        };
        let dir = ("direction", s(direction));
        let runs = [
            (
                "closeness",
                call("closeness", std::slice::from_ref(&dir)),
                scaled,
            ),
            (
                "closeness unscaled",
                call(
                    "closeness",
                    &[dir.clone(), ("wf_improved", Arg::Bool(false))],
                ),
                unscaled,
            ),
            (
                "harmonic",
                call("harmonic", std::slice::from_ref(&dir)),
                harmonic,
            ),
        ];
        for (what, resolved, want) in runs {
            let got = Evaluator::new(&t, None)
                .evaluate(&resolved.unwrap().call, inputs)
                .unwrap();
            let got = f64s(&got[0]);
            for (g, w) in got.iter().zip(&want) {
                assert!(
                    (g - w).abs() < 1e-12,
                    "{what} weighted={weighted} {direction}: {got:?} vs {want:?}"
                );
            }
        }
    }
}

#[test]
fn weights_key_the_memo_and_are_checked() {
    let t = triangly();
    let w1 = vec![1.0, 2.0, 1.0, 3.0, 1.0];
    let w2 = w1.clone();
    let mut eval = Evaluator::new(&t, None);
    let weighted = |w| Inputs {
        weights: Some(w),
        attribute: None,
    };
    let a = eval.evaluate(&pagerank_call(), weighted(&w1)).unwrap();
    let b = eval.evaluate(&pagerank_call(), weighted(&w1)).unwrap();
    assert!(Arc::ptr_eq(&a, &b));
    // Equal values in another column are another computation (by address).
    let c = eval.evaluate(&pagerank_call(), weighted(&w2)).unwrap();
    assert!(!Arc::ptr_eq(&a, &c));
    assert_eq!(f64s(&a[0]), f64s(&c[0]));
    eval.evaluate(&pagerank_call(), Inputs::default()).unwrap();
    assert_eq!(eval.memo.len(), 3);

    let degree = Call::Degree {
        direction: Direction::Out,
        normalized: false,
    };
    assert_eq!(
        eval.evaluate(&degree, weighted(&w1)).unwrap_err(),
        DispatchError::UnexpectedWeights { function: "degree" }
    );
    assert_eq!(
        eval.evaluate(&pagerank_call(), weighted(&w1[..2]))
            .unwrap_err(),
        DispatchError::WeightCount {
            expected: 5,
            got: 2
        }
    );
}

#[test]
fn a_neighbour_aggregation_reads_its_attribute() {
    let t = triangly();
    let attr = vec![Some(1.0), None, Some(3.0), Some(4.0)];
    let agg = Call::NeighborAgg {
        direction: Direction::Both,
        agg: AggKind::Mean,
    };
    let mut eval = Evaluator::new(&t, None);
    assert_eq!(
        eval.evaluate(&agg, Inputs::default()).unwrap_err(),
        DispatchError::MissingAttribute {
            function: "neighbors_agg"
        }
    );
    let inputs = Inputs {
        weights: None,
        attribute: Some(&attr),
    };
    let got = eval.column(&agg, inputs, 0, OutputDtype::F32).unwrap();
    let want = neighbor_aggregate(&t, &attr, None, Direction::Both, AggKind::Mean);
    let got = got.as_any().downcast_ref::<Float32Array>().unwrap();
    for (i, w) in want.iter().enumerate() {
        assert_eq!(got.is_null(i), w.is_none());
        if let Some(w) = w {
            assert_eq!(got.value(i), *w as f32);
        }
    }
    assert_eq!(
        eval.evaluate(&Call::TriangleCount, inputs).unwrap_err(),
        DispatchError::UnexpectedAttribute {
            function: "triangle_count"
        }
    );
}

/// `normalized => true` scales the counts of the same call without it, which
/// the evaluator computes once for both (URSA-192).
#[test]
fn normalized_scores_scale_the_counts() {
    // A path 0-1-2-3 and an isolated 4.
    let t = topo(5, &[0, 1, 2], &[1, 2, 3]);
    let mut eval = Evaluator::new(&t, None);
    let mut run = |name: &str, args: &[(&str, Arg)]| {
        let call = lookup(name).unwrap().resolve(args.to_vec()).unwrap().call;
        let out = eval.evaluate(&call, Inputs::default()).unwrap();
        assert_eq!(
            out.last().unwrap().data_type(),
            &call.output_type(out.len() - 1).unwrap().data_type()
        );
        Arc::clone(out.last().unwrap())
    };
    let on = || ("normalized", Arg::Bool(true));
    let both = || ("direction", Arg::Str("both".into()));
    let got = run("degree", &[on(), both()]);
    assert_eq!(f64s(&got), [0.25, 0.5, 0.5, 0.25, 0.0]);
    let got = run("betweenness", &[on()]);
    assert_eq!(f64s(&got), [0.0, 2.0 / 12.0, 2.0 / 12.0, 0.0, 0.0]);
    let got = run("betweenness", &[on(), both()]);
    assert_eq!(f64s(&got), [0.0, 2.0 / 6.0, 2.0 / 6.0, 0.0, 0.0]);
    let ends = || ("endpoints", Arg::Bool(true));
    let got = run("betweenness", &[ends()]);
    assert_eq!(f64s(&got), [3.0, 5.0, 5.0, 3.0, 0.0]);
    let got = run("betweenness", &[on(), ends(), both()]);
    assert_eq!(f64s(&got), [0.3, 0.5, 0.5, 0.3, 0.0]);
    let got = run("edge_betweenness", &[on(), both()]);
    assert_eq!(f64s(&got), [0.3, 0.4, 0.3]);
    assert!(run("degree", &[]).as_any().is::<UInt32Array>());
    // The counts each was scaled from are stored beside it.
    assert_eq!(eval.memo.len(), 12);

    // One node: NetworkX gives it degree centrality 1.
    let t = topo(1, &[], &[]);
    let call = lookup("degree").unwrap().resolve([on()]).unwrap().call;
    let out = Evaluator::new(&t, None)
        .evaluate(&call, Inputs::default())
        .unwrap();
    assert_eq!(f64s(&out[0]), [1.0]);
}

#[test]
fn only_a_float_output_narrows() {
    let t = diamond();
    let mut eval = Evaluator::new(&t, None);
    let degree = Call::Degree {
        direction: Direction::Out,
        normalized: false,
    };
    assert_eq!(
        eval.column(&degree, Inputs::default(), 0, OutputDtype::F32)
            .unwrap_err(),
        DispatchError::NotNarrowable { function: "degree" }
    );
}

#[test]
fn statistics_are_one_row_of_their_spec_types() {
    let t = topo(3, &[0, 1, 2], &[1, 2, 0]);
    let mut eval = Evaluator::new(&t, None);
    for spec in FUNCTIONS.iter().filter(|s| s.shape == Shape::OneRow) {
        let call = spec.resolve(Vec::<(&str, Arg)>::new()).unwrap().call;
        let arrays = eval.evaluate(&call, Inputs::default()).unwrap();
        assert_eq!(arrays.len(), spec.outputs.len(), "{}", spec.name);
        for (a, o) in arrays.iter().zip(spec.outputs) {
            assert_eq!(a.len(), 1, "{}", spec.name);
            assert_eq!(a.data_type(), &o.ty.data_type(), "{}.{}", spec.name, o.name);
        }
    }
    let describe = Call::Describe {
        full: true,
        direction: Direction::Out,
        touched: false,
    };
    let row = eval.evaluate(&describe, Inputs::default()).unwrap();
    let i = |k: usize| {
        row[k]
            .as_any()
            .downcast_ref::<Int64Array>()
            .unwrap()
            .value(0)
    };
    assert_eq!((i(0), i(1), i(4)), (3, 3, 1));
    assert_eq!(f64s(&row[2]), [0.5]);
    assert_eq!(f64s(&row[3]), [1.0]);
}

// --- statistics ---------------------------------------------------------------

#[test]
fn density_of_a_directed_triangle() {
    let t = topo(3, &[0, 1, 2], &[1, 2, 0]);
    assert!((stats::density(&t, None, Direction::Out) - 0.5).abs() < 1e-12);
    assert_eq!(
        stats::density(&topo(1, &[0], &[0]), None, Direction::Out),
        0.0
    );
}

#[test]
fn describe_gates_n_components_behind_full() {
    let t = topo(3, &[0, 1, 2], &[1, 2, 0]);
    let d = stats::describe(&t, None, true, Direction::Out, false);
    assert_eq!((d.n_nodes, d.n_edges, d.n_components), (3, 3, Some(1)));
    assert_eq!((d.density, d.avg_degree), (0.5, 1.0));
    assert_eq!(
        stats::describe(&t, None, false, Direction::Out, false).n_components,
        None
    );
}

#[test]
fn describe_over_a_view_reads_only_the_kept_edges() {
    // 0->1, 0->2, 1->2, 2->3 with 0->2 and 1->2 kept.
    let t = topo(4, &[0, 0, 1, 2], &[1, 2, 2, 3]);
    let mask = EdgeMask::from_bools(&[false, true, true, false]);
    let row = |dir, touched| {
        let d = stats::describe(&t, Some(&mask), true, dir, touched);
        (
            d.n_nodes,
            d.n_edges,
            d.density,
            d.avg_degree,
            d.n_components,
        )
    };
    assert_eq!(row(Direction::Out, false), (4, 2, 2.0 / 12.0, 0.5, Some(2)));
    assert_eq!(row(Direction::Both, false), (4, 2, 2.0 / 6.0, 1.0, Some(2)));
    assert_eq!(
        row(Direction::Out, true),
        (3, 2, 2.0 / 6.0, 2.0 / 3.0, Some(1))
    );
    // Over the whole graph every node is touched.
    assert_eq!(
        stats::describe(&t, None, true, Direction::Out, true),
        stats::describe(&t, None, true, Direction::Out, false)
    );
}

#[test]
fn nodes_on_no_edge_count_unless_touched() {
    // A graph whose nodes were given apart from its edges: 0->1, 1->2, and
    // nodes 3 and 4 on no edge. As a view that keeps 0->1 and 1->2 of a
    // graph with the edge 3->4 would read it.
    let t = topo(5, &[0, 1], &[1, 2]);
    let all = stats::describe(&t, None, true, Direction::Out, false);
    assert_eq!(
        (all.n_nodes, all.n_edges, all.n_components),
        (5, 2, Some(3))
    );
    let touched = stats::describe(&t, None, true, Direction::Out, true);
    assert_eq!(
        (touched.n_nodes, touched.n_edges, touched.n_components),
        (3, 2, Some(1))
    );
    let parent = topo(5, &[0, 1, 3], &[1, 2, 4]);
    let mask = EdgeMask::from_bools(&[true, true, false]);
    for touched in [false, true] {
        let d = stats::describe(&parent, Some(&mask), true, Direction::Out, touched);
        assert_eq!(d, stats::describe(&t, None, true, Direction::Out, touched));
    }
    // The path statistics start only from nodes on an edge, as over a view.
    for sample in [None, Some(0.5)] {
        assert_eq!(
            stats::avg_path_length(&t, None, sample, Direction::Out).to_bits(),
            stats::avg_path_length(&parent, Some(&mask), sample, Direction::Out).to_bits()
        );
    }
}

#[test]
fn path_statistics() {
    let tri = topo(3, &[0, 1, 2], &[1, 2, 0]);
    // 6 reachable ordered pairs, distances {1,2} x3 -> mean 1.5
    assert!((stats::avg_path_length(&tri, None, None, Direction::Out) - 1.5).abs() < 1e-12);
    assert_eq!(
        stats::diameter(&tri, None, Some(false), Direction::Out).value,
        2
    );
    assert!(stats::diameter(&tri, None, Some(true), Direction::Out).value <= 2);
    // line 0->1->2->3
    assert_eq!(
        stats::diameter(
            &topo(4, &[0, 1, 2], &[1, 2, 3]),
            None,
            Some(false),
            Direction::Out
        )
        .value,
        3
    );
    // two disjoint edges: only within-component pairs are reachable
    let t = topo(4, &[0, 2], &[1, 3]);
    assert!((stats::avg_path_length(&t, None, None, Direction::Out) - 1.0).abs() < 1e-12);
    assert_eq!(
        stats::diameter(&t, None, Some(false), Direction::Out).value,
        1
    );
}

#[test]
fn global_efficiency() {
    let close = |a: f64, b: f64| assert!((a - b).abs() < 1e-12, "{a} vs {b}");
    // nx.global_efficiency(nx.Graph([(0, 1), (0, 2), (0, 3), (1, 2), (1, 3)])) == 0.9166666666666666
    let t = topo(4, &[0, 0, 0, 1, 1], &[1, 2, 3, 2, 3]);
    close(
        stats::efficiency(&t, None, None, Direction::Both),
        0.9166666666666666,
    );
    // Two disjoint edges: 4 of the 12 ordered pairs at distance 1.
    let t = topo(4, &[0, 2], &[1, 3]);
    close(
        stats::efficiency(&t, None, None, Direction::Both),
        4.0 / 12.0,
    );
    // Directed: 0->1->2 reaches (0,1), (1,2) at 1 and (0,2) at 2, of 6 pairs.
    let t = topo(3, &[0, 1], &[1, 2]);
    close(
        stats::efficiency(&t, None, None, Direction::Out),
        (1.0 + 1.0 + 0.5) / 6.0,
    );
    // Every source in the sample: the exact value.
    close(
        stats::efficiency(&t, None, Some(1.0), Direction::Out),
        (1.0 + 1.0 + 0.5) / 6.0,
    );
    // A node on no edge counts toward the pairs; one node is 0.
    let t = topo(3, &[0], &[1]);
    close(
        stats::efficiency(&t, None, None, Direction::Both),
        2.0 / 6.0,
    );
    close(
        stats::efficiency(&topo(1, &[], &[]), None, None, Direction::Both),
        0.0,
    );
}

#[test]
fn undirected_statistics_read_the_simple_undirected_view() {
    // A path 0-1-2-3 entered with a reciprocal pair, a parallel edge and a
    // self-loop: undirected it is 3 edges.
    let t = topo(4, &[0, 1, 1, 1, 2, 3], &[1, 0, 2, 2, 3, 3]);
    assert!((stats::density(&t, None, Direction::Both) - 0.5).abs() < 1e-12);
    assert!((stats::density(&t, None, Direction::Out) - 0.5).abs() < 1e-12);
    assert_eq!(
        stats::density(&t, None, Direction::In),
        stats::density(&t, None, Direction::Out)
    );
    assert_eq!(
        stats::diameter(&t, None, Some(false), Direction::Both).value,
        3
    );
    assert!((stats::avg_path_length(&t, None, None, Direction::Both) - 10.0 / 6.0).abs() < 1e-12);
    let d = stats::describe(&t, None, true, Direction::Both, false);
    assert_eq!((d.n_nodes, d.n_edges, d.n_components), (4, 3, Some(1)));
    assert_eq!((d.density, d.avg_degree), (0.5, 1.5));
}

#[test]
fn in_matches_out_over_the_whole_graph() {
    let t = topo(4, &[0, 1, 2, 2], &[1, 2, 3, 0]);
    assert_eq!(
        stats::diameter(&t, None, Some(false), Direction::In).value,
        stats::diameter(&t, None, Some(false), Direction::Out).value
    );
    assert!(
        (stats::avg_path_length(&t, None, None, Direction::In)
            - stats::avg_path_length(&t, None, None, Direction::Out))
        .abs()
            < 1e-12
    );
}

#[test]
fn masked_statistics_read_only_the_kept_edges() {
    let t = topo(4, &[0, 0, 1, 2], &[1, 2, 2, 3]);
    let mask = EdgeMask::from_bools(&[false, true, true, false]);
    let m = Some(&mask);
    assert_eq!(stats::density(&t, m, Direction::Out), 2.0 / 12.0);
    assert_eq!(stats::diameter(&t, m, Some(false), Direction::Out).value, 1);
    assert_eq!(
        stats::diameter(&t, m, Some(false), Direction::Both).value,
        2
    );
    assert_eq!(stats::avg_path_length(&t, m, None, Direction::Out), 1.0);
}

#[test]
fn a_masked_estimate_samples_the_touched_nodes() {
    // A 1,000-node path with a 2-edge view far from node 0: the strided sample
    // over all nodes would miss it.
    let n = 1000u32;
    let src: Vec<u32> = (0..n - 1).collect();
    let dst: Vec<u32> = (1..n).collect();
    let t = topo(n as usize, &src, &dst);
    let keep: Vec<bool> = (0..n - 1).map(|i| i == 700 || i == 701).collect();
    let mask = EdgeMask::from_bools(&keep);
    assert_eq!(touched_nodes(&t, &mask), vec![700, 701, 702]);
    assert_eq!(
        stats::diameter(&t, Some(&mask), Some(true), Direction::Out).value,
        2
    );
}

#[test]
fn the_path_scan_matches_a_full_distance_fold() {
    // The scratch-reusing scan must fold to exactly what a fresh `bfs_distances`
    // per source, scanned over all `n`, gives — sparse and dense, every direction.
    use crate::algo::bfs_distances;
    for (n, m) in [(3000u32, 2500usize), (300, 3000)] {
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as u32
        };
        let (mut src, mut dst) = (Vec::new(), Vec::new());
        for _ in 0..m {
            src.push(next() % n);
            dst.push(next() % n);
        }
        let t = topo(n as usize, &src, &dst);
        let sources: Vec<u32> = (0..n).collect();
        for dir in [Direction::Out, Direction::In, Direction::Both] {
            let (mut sum, mut count, mut max) = (0.0f64, 0u64, 0i32);
            for &s in &sources {
                let mut ps = 0.0f64;
                for d in bfs_distances(&t, s, dir) {
                    if d >= 1 {
                        ps += d as f64;
                        count += 1;
                        max = max.max(d);
                    }
                }
                sum += ps;
            }
            let got = bfs_source_scan(&t, &sources, dir, None);
            assert_eq!(got.0.to_bits(), sum.to_bits(), "{dir:?}");
            assert_eq!((got.1, got.2), (count, max), "{dir:?}");
        }
    }
}

// --- caveats (URSA-132) ---------------------------------------------------------

/// A path `n - 1 -> n - 2 -> ... -> 0`: its diameter, `n - 1`, is from node
/// `n - 1`, which a stride of 128 sources over 1,000 nodes misses.
fn reversed_path(n: u32) -> Topology {
    let src: Vec<u32> = (1..n).collect();
    let dst: Vec<u32> = (0..n - 1).collect();
    topo(n as usize, &src, &dst)
}

#[test]
fn the_diameter_is_exact_by_default_on_a_small_graph() {
    let t = reversed_path(1000);
    let bound = stats::diameter(&t, None, Some(true), Direction::Out);
    assert_eq!((bound.sources, bound.candidates), (128, 1000));
    assert!(!bound.is_exact() && bound.value < 999, "{bound:?}");
    let exact = stats::diameter(&t, None, None, Direction::Out);
    assert_eq!((exact.value, exact.is_exact()), (999, true));
    assert_eq!(
        stats::diameter(&t, None, Some(false), Direction::Out),
        exact
    );
    // A graph of at most 128 nodes is exact even when a bound is asked for.
    let small = stats::diameter(&reversed_path(100), None, Some(true), Direction::Out);
    assert_eq!((small.value, small.is_exact()), (99, true));
    let mut eval = Evaluator::new(&t, None);
    let resolved = call("diameter", &[]).unwrap();
    let got = eval.evaluate(&resolved.call, Inputs::default()).unwrap();
    let got = got[0].as_any().downcast_ref::<Int64Array>().unwrap();
    assert_eq!(got.value(0), 999);
    assert_eq!(eval.take_caveats(), []);
}

#[test]
fn a_diameter_bound_by_default_is_a_caveat() {
    // A star of 30,001 nodes: exact would be 30,001 searches of 60,001 nodes
    // and edges, over the budget.
    let n = 30_001u32;
    let leaves: Vec<u32> = (1..n).collect();
    let t = topo(n as usize, &vec![0; leaves.len()], &leaves);
    let mut eval = Evaluator::new(&t, None);
    let default = call("diameter", &[]).unwrap().call;
    eval.evaluate(&default, Inputs::default()).unwrap();
    let caveats = eval.take_caveats();
    assert_eq!(
        caveats,
        [Caveat::DiameterLowerBound {
            sources: 128,
            candidates: 30_001
        }]
    );
    assert_eq!(
        caveats[0].to_string(),
        "diameter() is a lower bound, from 128 of 30001 nodes as sources; pass approximate => \
         false for the exact diameter, which searches from every node"
    );
    // Asked again, from the memo: said once.
    eval.evaluate(&default, Inputs::default()).unwrap();
    assert_eq!(eval.take_caveats(), []);
    // A bound asked for is not a caveat.
    let asked = call("diameter", &[("approximate", Arg::Bool(true))])
        .unwrap()
        .call;
    eval.evaluate(&asked, Inputs::default()).unwrap();
    assert_eq!(eval.take_caveats(), []);
}

/// A sampled closeness says its error, although a sample was asked for, once
/// a call; a sample of every node is the exact scores and says nothing.
#[test]
fn a_sampled_closeness_says_its_error() {
    // A cycle: every node reaches every other, the furthest at n - 1.
    let n = 1000u32;
    let src: Vec<u32> = (0..n).collect();
    let dst: Vec<u32> = (0..n).map(|v| (v + 1) % n).collect();
    let t = topo(n as usize, &src, &dst);
    let mut eval = Evaluator::new(&t, None);
    let sampled = |sample: f64| {
        let args = [("sample", Arg::Float(sample)), ("seed", Arg::Int(3))];
        call("closeness", &args).unwrap().call
    };
    let said = |eval: &mut Evaluator, sample: f64| {
        let got = eval.evaluate(&sampled(sample), Inputs::default()).unwrap();
        let lines = eval.take_caveats();
        let lines: Vec<String> = lines.iter().map(ToString::to_string).collect();
        (f64s(&got[0]), lines)
    };
    let (scores, lines) = said(&mut eval, 0.2);
    let expected =
        crate::algo::closeness_sampled(&t, None, None, Direction::Out, true, 0.2, Some(3));
    assert_eq!(scores, expected.scores);
    // sqrt(ln(4 * 1000 / 0.05) / (2 * 199)) of 999.
    assert_eq!(
        lines,
        [
            "closeness() is an estimate from 200 of 1000 nodes: at 95% confidence, a node that \
             reaches all 200 has its average distance within 168 of the exact one (16.8% of 999, \
             the longest distance found), one that reaches a quarter of them within twice that, \
             and the share of the nodes each reaches is within 16.8 points; a larger sample is \
             closer"
        ]
    );
    // From the memo: said once.
    assert_eq!(said(&mut eval, 0.2).1, [""; 0]);
    let (_, lines) = said(&mut eval, 0.001);
    assert_eq!(
        lines,
        [
            "closeness() is an estimate from 1 of 1000 nodes, too few to bound its error; pass a \
             larger sample, or leave sample out for the exact scores"
        ]
    );
    let exact = eval
        .evaluate(&call("closeness", &[]).unwrap().call, Inputs::default())
        .unwrap();
    assert_eq!(said(&mut eval, 1.0), (f64s(&exact[0]), vec![]));
    // Isolated nodes in the sample are told apart: nothing rests on them.
    let spread = topo(2 * n as usize, &src, &dst);
    let mut eval = Evaluator::new(&spread, None);
    let (_, lines) = said(&mut eval, 0.5);
    assert!(
        lines[0].contains(" 1000 of 2000 nodes (")
            && lines[0].contains(" that any node reaches): ")
    );
    // No edges: nothing is at any distance.
    let empty = topo(10, &[], &[]);
    let mut eval = Evaluator::new(&empty, None);
    let (scores, lines) = said(&mut eval, 0.5);
    assert_eq!(scores, [0.0; 10]);
    assert!(lines[0].contains("every score is 0"), "{lines:?}");
}

/// `sample_size` draws as many nodes as it says, the ones a `sample` of that
/// many draws; not less than one, not more than there are, and not with
/// `sample` (URSA-226).
#[test]
fn a_sample_size_is_a_number_of_nodes() {
    for n in [1u32, 2, 3, 7, 10, 49, 100, 1000] {
        // A star, whose searches are short.
        let (src, dst) = ((0..n).collect::<Vec<_>>(), vec![0; n as usize]);
        let t = topo(n as usize, &src, &dst);
        for k in (1..=n + 1).filter(|k| n < 1000 || k % 97 == 1 || *k >= n - 1) {
            for name in ["closeness", "harmonic"] {
                let mut eval = Evaluator::new(&t, None);
                let args = [("sample_size", Arg::Int(i128::from(k)))];
                let call = call(name, &args).unwrap().call;
                eval.evaluate(&call, Inputs::default()).unwrap();
                let drawn = match eval.take_caveats()[..] {
                    [] => n,
                    [Caveat::ClosenessEstimate { sources, .. }]
                    | [Caveat::HarmonicEstimate { sources, .. }] => sources as u32,
                    ref other => panic!("{other:?}"),
                };
                assert_eq!(drawn, k.min(n), "{name} {k} of {n}");
            }
        }
    }
    let t = triangly();
    let n = t.n_nodes() as f64;
    for name in ["betweenness", "edge_betweenness", "closeness", "harmonic"] {
        for direction in ["out", "in", "both"] {
            let mut eval = Evaluator::new(&t, None);
            let mut run = |arg: (&'static str, Arg)| {
                let args = [arg, ("seed", Arg::Int(5)), ("direction", s(direction))];
                let call = call(name, &args).unwrap().call;
                let columns = eval.evaluate(&call, Inputs::default()).unwrap();
                f64s(columns.last().unwrap())
            };
            let size = run(("sample_size", Arg::Int(2)));
            assert_eq!(size, run(("sample", Arg::Float(2.0 / n))), "{name}");
            let every = run(("sample_size", Arg::Int(1_000)));
            assert_eq!(every, run(("sample", Arg::Null)), "{name}");
        }
        let both = [("sample", Arg::Float(0.5)), ("sample_size", Arg::Int(2))];
        let refused = call(name, &both).unwrap_err();
        assert_eq!(refused.kind, ParamErrorKind::NotWith("sample"));
        assert_eq!(
            refused.to_string(),
            format!("{name}() takes 'sample' or 'sample_size', not both")
        );
        // A null is not given.
        let one = [("sample", Arg::Null), ("sample_size", Arg::Int(2))];
        assert!(call(name, &one).is_ok());
        assert!(call(name, &[("sample_size", Arg::Int(0))]).is_err());
    }
}

/// A sampled harmonic says its error, as a sampled closeness does.
#[test]
fn a_sampled_harmonic_says_its_error() {
    let n = 1000u32;
    let src: Vec<u32> = (0..n).collect();
    let dst: Vec<u32> = (0..n).map(|v| (v + 1) % n).collect();
    let t = topo(n as usize, &src, &dst);
    let halves = vec![0.5; n as usize];
    let mut eval = Evaluator::new(&t, None);
    let mut said = |sample: f64, weights| {
        let args = [("sample", Arg::Float(sample)), ("seed", Arg::Int(3))];
        let call = call("harmonic", &args).unwrap().call;
        let inputs = Inputs {
            weights,
            attribute: None,
        };
        eval.evaluate(&call, inputs).unwrap();
        let lines = eval.take_caveats();
        lines.iter().map(ToString::to_string).collect::<Vec<_>>()
    };
    // sqrt(ln(2 * 1000 / 0.05) / (2 * 200)) of 1000.
    assert_eq!(
        said(0.2, None),
        [
            "harmonic() is an estimate from 200 of 1000 nodes: at 95% confidence, every score is \
             within 163 of the exact one (16.3% of 1000, the number of nodes); a larger sample \
             is closer"
        ]
    );
    assert_eq!(
        said(0.2, Some(&halves[..])),
        [
            "harmonic() is an estimate from 200 of 1000 nodes: at 95% confidence, every score is \
             within 326 of the exact one (16.3% of 2000, the number of nodes over 0.500, the \
             shortest distance found); a larger sample is closer"
        ]
    );
    // From the memo: said once.
    assert_eq!(said(0.2, None), [""; 0]);
    assert_eq!(
        said(0.001, None),
        [
            "harmonic() is an estimate from 1 of 1000 nodes, too few to bound its error; pass a \
             larger sample, or leave sample out for the exact scores"
        ]
    );
    assert_eq!(said(1.0, None), [""; 0]);
}

/// A `tol` of 0 asks for `max_iter` iterations, which is no failure to
/// converge (URSA-226), where the stop is a change under `tol`: it is none.
/// The solvers that stop at rounding error, `tol` or not, still say so.
#[test]
fn a_tol_of_zero_is_a_fixed_number_of_iterations() {
    // Long and uneven, so that no solver is done in one iteration.
    let n = 400u32;
    let src: Vec<u32> = (0..n - 1).chain((0..n / 2).map(|v| v * 2)).collect();
    let dst: Vec<u32> = (1..n).chain((0..n / 2).map(|v| v * 7 % n)).collect();
    let t = topo(n as usize, &src, &dst);
    for (name, says) in [
        ("pagerank", false),
        ("eigenvector", false),
        ("katz", false),
        ("hits", false),
        ("fiedler", true),
        ("algebraic_connectivity", true),
    ] {
        let mut eval = Evaluator::new(&t, None);
        let mut said = |tol: Arg| {
            let args = [("tol", tol), ("max_iter", Arg::Int(1))];
            let call = call(name, &args).unwrap().call;
            eval.evaluate(&call, Inputs::default()).unwrap();
            let lines = eval.take_caveats();
            lines
                .iter()
                .any(|c| matches!(c, Caveat::NotConverged { .. }))
        };
        assert_eq!(said(Arg::Int(0)), says, "{name}");
        assert!(said(Arg::Float(1e-300)), "{name}");
    }
    // Scores that grow without bound are said whatever the tol.
    let mut eval = Evaluator::new(&t, None);
    let args = [("tol", Arg::Int(0)), ("alpha", Arg::Float(5.0))];
    let katz = call("katz", &args).unwrap().call;
    eval.evaluate(&katz, Inputs::default()).unwrap();
    assert!(matches!(eval.take_caveats()[..], [Caveat::Diverged { .. }]));
}

#[test]
fn a_run_that_stops_at_max_iter_is_a_caveat() {
    let t = triangly();
    let mut eval = Evaluator::new(&t, None);
    let weights = [1.0, 2.0, 1.0, 3.0, 1.0];
    for (name, args, weights) in [
        ("pagerank", vec![], None),
        (
            "pagerank",
            vec![("direction", s("both"))],
            Some(&weights[..]),
        ),
        ("label_propagation", vec![("seed", Arg::Int(1))], None),
    ] {
        let converged = call(name, &args).unwrap().call;
        let inputs = Inputs {
            weights,
            attribute: None,
        };
        eval.evaluate(&converged, inputs).unwrap();
        assert_eq!(eval.take_caveats(), [], "{name} {args:?}");
        let mut capped = args.clone();
        capped.push(("max_iter", Arg::Int(1)));
        let capped = call(name, &capped).unwrap().call;
        eval.evaluate(&capped, inputs).unwrap();
        assert_eq!(
            eval.take_caveats(),
            [Caveat::NotConverged {
                function: name,
                iterations: 1
            }],
            "{name} {args:?}"
        );
    }
}

/// The function reference is generated from these docs, so a parameter's
/// text is the one place that says what it does (URSA-150): every iterative
/// function's `tol` states Ursa's own stop, the unscaled L1 change, and
/// names NetworkX's node count × tol only as NetworkX's. The trophic
/// functions solve a linear system, and bound the error instead.
#[test]
fn every_tol_states_the_unscaled_stop() {
    for spec in FUNCTIONS {
        if spec.name.starts_with("trophic") {
            continue;
        }
        for p in spec.params.iter().filter(|p| p.name == "tol") {
            // An eigenpair's stop is its residual's, not a change's.
            if matches!(spec.name, "fiedler" | "algebraic_connectivity") {
                assert!(p.doc.contains("at most tol times the eigenvalue"));
                continue;
            }
            assert!(
                p.doc.contains("less than tol in total (L1)"),
                "{}: {}",
                spec.name,
                p.doc
            );
            if let Some(at) = p.doc.find("node count") {
                assert!(
                    p.doc[..at].contains("NetworkX"),
                    "{}: node count × tol is NetworkX's stop, not Ursa's: {}",
                    spec.name,
                    p.doc
                );
            }
        }
    }
}

/// One evaluator runs Louvain once for all the levels asked of it, and the
/// last level is the call without one.
#[test]
fn louvain_levels_come_from_one_run() {
    let t = triangly();
    let mut eval = Evaluator::new(&t, None);
    let louvain = |level: Arg| call("louvain", &[("level", level)]).unwrap().call;
    let last = eval
        .evaluate(&louvain(Arg::Null), Inputs::default())
        .unwrap();
    let first = eval
        .evaluate(&louvain(Arg::Int(0)), Inputs::default())
        .unwrap();
    assert_eq!(first[0].len(), t.n_nodes());
    assert_eq!(eval.take_caveats(), []);
    let past = eval
        .evaluate(&louvain(Arg::Int(99)), Inputs::default())
        .unwrap();
    assert_eq!(&past[0], &last[0]);
    assert_eq!(eval.levels.len(), 1);
    let levels = eval.levels.values().next().unwrap().len();
    let caveats = eval.take_caveats();
    assert_eq!(
        caveats,
        [Caveat::LevelPastLast {
            function: "louvain",
            level: 99,
            levels
        }]
    );
    let there_are = match levels {
        1 => "there is 1 level, 0".to_string(),
        n => format!("there are {n} levels, 0 to {}", n - 1),
    };
    assert_eq!(
        caveats[0].to_string(),
        format!("louvain(level => 99): {there_are}, so this is the last")
    );
}

#[test]
fn a_compact_layout_is_the_layout_drawn_in() {
    // A dense middle of 300 nodes, and a chain of 60 hanging from it.
    let mut edges: Vec<(u32, u32)> = (0..300u32)
        .flat_map(|a| [1, 7, 31].map(|d| (a, (a + d) % 300)))
        .collect();
    edges.extend((300..360).map(|a| (if a == 300 { 0 } else { a - 1 }, a)));
    let (src, dst): (Vec<u32>, Vec<u32>) = edges.into_iter().unzip();
    let t = Topology::build(360, src, dst);
    let run = |compact: bool| {
        let call = lookup("layout_fa2")
            .unwrap()
            .resolve([("compact", Arg::Bool(compact))])
            .unwrap()
            .call;
        let mut eval = Evaluator::new(&t, None);
        let columns = [0, 1].map(|output| {
            let column = eval
                .column(&call, Inputs::default(), output, OutputDtype::F64)
                .unwrap();
            let column = column.as_any().downcast_ref::<Float32Array>().unwrap();
            column.values().to_vec()
        });
        columns
    };
    let [mut x, mut y] = run(false);
    let mass: Vec<f32> = (0..360)
        .map(|v| t.undirected().degree(v) as f32 + 1.0)
        .collect();
    crate::algo::compact_layout(&mut x, &mut y, &mass);
    assert_eq!(run(true), [x.clone(), y.clone()]);
    assert_ne!(run(false), [x, y]);
}
