//! Resolving a call's arguments into a validated [`Call`].

use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};

use super::eval::OutputDtype;
use super::spec::{
    lookup, parse_direction, ColumnType, FunctionSpec, NumberList, ParamSpec, ParamType, Range,
    Value, FUNCTIONS, MAX_LIST,
};
use crate::algo::AggKind;
use crate::topology::Direction;

/// An argument as a front end received it, before validation.
///
/// The front end (the SQL engine) converts its own literals. An integer is `Int` whatever its width; a number with a fraction or
/// exponent that does not parse as an integer is `Float`.
#[derive(Debug, Clone, PartialEq)]
pub enum Arg {
    Null,
    Bool(bool),
    Int(i128),
    Float(f64),
    Str(String),
    List(Vec<Arg>),
    /// Anything else (an object, an expression): always the wrong type.
    Other,
}

/// What a parameter expected, for the message about an argument of the wrong
/// type or out of range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expected {
    /// A number ([`ParamType::Float`]).
    Number,
    /// A number or null ([`ParamType::OptionalFloat`]).
    NumberOrNull,
    /// A finite number: the argument was a NaN or an infinity.
    FiniteNumber,
    /// A non-negative integer below 2^32 ([`ParamType::Count`]).
    Count,
    /// A non-negative integer below 2^32, or null ([`ParamType::OptionalCount`]).
    CountOrNull,
    /// A non-negative integer below 2^64, or null ([`ParamType::Seed`]).
    Seed,
    /// A boolean ([`ParamType::Bool`]).
    Bool,
    /// A boolean or null ([`ParamType::OptionalBool`]).
    BoolOrNull,
    /// A list of 1 to [`MAX_LIST`] finite numbers ([`ParamType::NumberList`]).
    NumberList,
}

/// What is wrong with an argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamErrorKind {
    /// The function has no parameter of this name.
    Unknown,
    /// The parameter was given more than once.
    Duplicate,
    /// The argument has the wrong type, or is not a value of that type (a
    /// negative count, a NaN).
    Expected(Expected),
    /// The argument is a number outside the parameter's [`Range`] (#416).
    OutOfRange(Range),
    /// The argument is not one of these strings (a choice, a direction the
    /// function accepts, or a dtype).
    NotOneOf(&'static [&'static str]),
    /// The parameter says in another way what this one, also given, says.
    NotWith(&'static str),
    /// A weight or attribute was passed as a literal: the front end evaluates
    /// these itself and passes them to the evaluator as [`Inputs`](super::Inputs).
    Expression,
}

/// A bad argument to a graph function. Front ends word the message; the
/// `Display` form is a plain fallback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamError {
    /// The function called.
    pub function: &'static str,
    /// The parameter's name, as given.
    pub param: String,
    pub kind: ParamErrorKind,
}

impl fmt::Display for ParamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (function, param) = (self.function, &self.param);
        match self.kind {
            ParamErrorKind::Unknown => write!(f, "{function}() has no parameter '{param}'"),
            ParamErrorKind::Duplicate => {
                write!(f, "{function}() was given '{param}' more than once")
            }
            ParamErrorKind::Expected(e) => {
                let want = match e {
                    Expected::Number => "a number",
                    Expected::NumberOrNull => "a number or null",
                    Expected::FiniteNumber => "a finite number",
                    Expected::Count => "a non-negative integer below 2^32",
                    Expected::CountOrNull => "a non-negative integer below 2^32, or null",
                    Expected::Seed => "a non-negative integer or null",
                    Expected::Bool => "a boolean",
                    Expected::BoolOrNull => "a boolean or null",
                    Expected::NumberList => "a list of 1 to 16 finite numbers",
                };
                write!(f, "{function}(): '{param}' must be {want}")
            }
            ParamErrorKind::OutOfRange(range) => write!(
                f,
                "{function}(): '{param}' must be {}",
                range.describe().unwrap_or_else(|| "a number".into())
            ),
            ParamErrorKind::NotOneOf(options) => {
                let options: Vec<String> = options.iter().map(|o| format!("'{o}'")).collect();
                write!(
                    f,
                    "{function}(): '{param}' must be one of {}",
                    options.join(", ")
                )
            }
            ParamErrorKind::NotWith(other) => {
                write!(f, "{function}() takes '{other}' or '{param}', not both")
            }
            ParamErrorKind::Expression => write!(
                f,
                "{function}(): '{param}' takes an expression, which the caller evaluates"
            ),
        }
    }
}

impl std::error::Error for ParamError {}

/// A resolved call: what to compute, and the dtype to emit it as.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Resolved {
    pub call: Call,
    /// `F64` unless the function takes a `dtype` and it was `'f32'`.
    pub dtype: OutputDtype,
}

/// A validated graph-function call: which kernel, with every parameter set.
///
/// Equality, hashing and ordering compare the function and its parameters,
/// floats by their bit patterns, so two calls are equal exactly when they name
/// the same computation (as plan nodes and the evaluator's memo need).
#[derive(Debug, Clone, Copy)]
pub enum Call {
    Degree {
        direction: Direction,
        /// Over the other nodes, `n - 1` (degree centrality).
        normalized: bool,
    },
    PageRank {
        damping: f64,
        max_iter: u32,
        tol: f64,
        /// `Out` (the stored rows), `In` (the reversed graph) or `Both` (the
        /// undirected view).
        direction: Direction,
    },
    ConnectedComponents {
        /// Strongly connected components; weak (undirected) otherwise.
        strong: bool,
    },
    TriangleCount,
    ClusteringCoefficient {
        /// `'undirected'`, or the directed definition: `'graphalytics'` or
        /// `'fagiolo'`.
        mode: &'static str,
    },
    ArticulationPoints,
    Bridges,
    BiconnectedComponents,
    CoreNumber,
    EdgeSupport,
    TrussNumber,
    LocalBridges,
    TrophicLevel {
        max_iter: u32,
        tol: f64,
    },
    ReachingCentrality {
        /// `Out`: the share of the nodes it reaches; `In`: of those that
        /// reach it.
        direction: Direction,
        /// The share of the nodes to look for; `None` is every one, unless
        /// the graph is too large ([`crate::algo::reaching_centrality`]).
        sample: Option<f64>,
    },
    TrophicIncoherence {
        max_iter: u32,
        tol: f64,
    },
    FlowHierarchy,
    GlobalReachingCentrality {
        /// As [`Call::ReachingCentrality`]'s.
        direction: Direction,
        sample: Option<f64>,
    },
    Constraint,
    EffectiveSize,
    LocalEfficiency,
    Coloring {
        /// `'largest_first'`, `'smallest_last'` or `'dsatur'`.
        strategy: &'static str,
    },
    IndependentSet {
        /// `None`: by increasing degree, not a fixed random order.
        seed: Option<u64>,
    },
    Closeness {
        /// Which way distance is measured: from the node (`Out`), to it (`In`),
        /// or ignoring direction (`Both`).
        direction: Direction,
        /// Scale by the share of the other nodes reached (Wasserman and
        /// Faust), as NetworkX does by default.
        wf_improved: bool,
        /// The fraction of the nodes to estimate from; `None` is exact, unless
        /// there is a `sample_size`.
        sample: Option<f64>,
        /// How many nodes to estimate from, in place of a fraction.
        sample_size: Option<u32>,
        seed: Option<u64>,
    },
    Harmonic {
        /// As [`Call::Closeness`]'s, and so are the others.
        direction: Direction,
        sample: Option<f64>,
        sample_size: Option<u32>,
        seed: Option<u64>,
    },
    Betweenness {
        sample: Option<f64>,
        sample_size: Option<u32>,
        seed: Option<u64>,
        /// `Out` (directed), `In` (the reversed graph) or `Both` (undirected
        /// view, halved).
        direction: Direction,
        /// The share of the pairs of other nodes ([`Call::unnormalized`]).
        normalized: bool,
        /// Count a path's two ends as on it.
        endpoints: bool,
    },
    EdgeBetweenness {
        sample: Option<f64>,
        sample_size: Option<u32>,
        seed: Option<u64>,
        /// As [`Call::Betweenness`]'s: `Both` gives one row per unordered
        /// pair, halved.
        direction: Direction,
        /// The share of the pairs of nodes.
        normalized: bool,
    },
    SpanningTree {
        /// The heaviest tree; the lightest otherwise.
        maximum: bool,
    },
    LabelPropagation {
        max_iter: u32,
        seed: Option<u64>,
        /// Sweeps in parallel sub-rounds (#453): deterministic, but not the
        /// serial run's labels.
        parallel: bool,
        /// Whether a node keeps the label it was given, when the call is
        /// given labels ([`Inputs::attribute`](super::Inputs)).
        fixed: bool,
        /// Every node at once, from the labels of the round before (LDBC
        /// Graphalytics' CDLP, URSA-232); `seed` and `parallel` are not read.
        synchronous: bool,
    },
    Louvain {
        resolution: f64,
        seed: Option<u64>,
        /// Local moving in parallel sub-rounds (#387): deterministic, but not
        /// the serial run's communities. `None` is the kernel's own choice,
        /// by the graph's size ([`crate::algo::louvain_parallel_by_default`]).
        parallel: Option<bool>,
        /// Which level of the hierarchy, 0 the finest; `None` is the last.
        level: Option<u32>,
    },
    Leiden {
        resolution: f64,
        seed: Option<u64>,
        /// The constant Potts model; modularity otherwise.
        cpm: bool,
    },
    LayoutFa2 {
        /// Coarse to fine ([`crate::algo::layout_fa2_multilevel`]); flat
        /// ([`crate::algo::layout_fa2`]) otherwise.
        multilevel: bool,
        /// Flat: iterations (`None` is 300). Coarse to fine: iterations of
        /// the input graph, the levels above more (`None` is the schedule's).
        iterations: Option<u32>,
        k: f64,
        gravity: f64,
        strong_gravity: bool,
        lin_log: bool,
        /// `None` is the mode's default: 1.0 coarse to fine, 0.5 flat.
        theta: Option<f64>,
        jitter_tolerance: f64,
        /// What lies far out drawn in ([`crate::algo::compact_layout`]).
        compact: bool,
        seed: Option<u64>,
    },
    LayoutFr {
        iterations: u32,
        k: f64,
        gravity: f64,
        seed: Option<u64>,
    },
    NeighborAgg {
        direction: Direction,
        agg: AggKind,
    },
    Density {
        direction: Direction,
    },
    AvgPathLength {
        sample: Option<f64>,
        direction: Direction,
    },
    Diameter {
        /// `Some(true)`: always the sampled lower bound; `Some(false)`:
        /// always exact; `None`: exact when the graph is small enough
        /// ([`super::stats::diameter`]).
        approximate: Option<bool>,
        direction: Direction,
    },
    Describe {
        full: bool,
        direction: Direction,
        /// Describe only the nodes at an end of a kept edge (`nodes='touched'`).
        touched: bool,
    },
    Strength {
        direction: Direction,
    },
    Eigenvector {
        max_iter: u32,
        tol: f64,
        /// `Out` sums each node's in-neighbours (NetworkX's directed
        /// convention), `In` its out-neighbours, `Both` the undirected view.
        direction: Direction,
    },
    Katz {
        alpha: f64,
        max_iter: u32,
        tol: f64,
        /// As [`Call::Eigenvector`]'s.
        direction: Direction,
    },
    Fiedler {
        max_iter: u32,
        tol: f64,
        seed: Option<u64>,
    },
    AlgebraicConnectivity {
        max_iter: u32,
        tol: f64,
        seed: Option<u64>,
    },
    Robustness {
        /// `'degree'`, `'adaptive'` or `'random'` (node values, when given,
        /// set the order instead).
        order: &'static str,
        seed: Option<u64>,
    },
    Transitivity,
    Assortativity {
        direction: Direction,
        /// What node values, when given, are: `'numeric'`, `'categorical'` or
        /// `'auto'`, by their type, which a front end settles (the
        /// evaluator, given only numbers, reads it as `'numeric'`).
        kind: &'static str,
    },
    Hits {
        max_iter: u32,
        tol: f64,
    },
    AvgNeighborDegree {
        direction: Direction,
    },
    Efficiency {
        sample: Option<f64>,
        direction: Direction,
    },
    Eccentricity {
        direction: Direction,
    },
    Reciprocity,
    NodeReciprocity,
    DirectedTriangles,
    FastRp {
        dimensions: u32,
        /// One per iteration.
        iteration_weights: NumberList,
        normalization_strength: f64,
        /// The neighbours averaged over: `Out`, `In`, or `Both` (the
        /// undirected view).
        direction: Direction,
        seed: Option<u64>,
    },
}

fn opt_u64(v: Option<u64>) -> Value {
    v.map_or(Value::Null, Value::UInt)
}

fn opt_f64(v: Option<f64>) -> Value {
    v.map_or(Value::Null, Value::Float)
}

fn dir(d: Direction) -> Value {
    Value::Str(super::spec::direction_name(d))
}

fn agg_name(a: AggKind) -> &'static str {
    match a {
        AggKind::Mean => "mean",
        AggKind::Sum => "sum",
        AggKind::Min => "min",
        AggKind::Max => "max",
        AggKind::Count => "count",
        AggKind::NUnique => "n_unique",
    }
}

impl Call {
    /// The function's name.
    pub fn name(&self) -> &'static str {
        match self {
            Call::Degree { .. } => "degree",
            Call::PageRank { .. } => "pagerank",
            Call::ConnectedComponents { .. } => "connected_components",
            Call::TriangleCount => "triangle_count",
            Call::ClusteringCoefficient { .. } => "clustering_coefficient",
            Call::ArticulationPoints => "articulation_points",
            Call::Bridges => "bridges",
            Call::BiconnectedComponents => "biconnected_components",
            Call::CoreNumber => "core_number",
            Call::EdgeSupport => "edge_support",
            Call::TrussNumber => "truss_number",
            Call::LocalBridges => "local_bridges",
            Call::TrophicLevel { .. } => "trophic_level",
            Call::ReachingCentrality { .. } => "reaching_centrality",
            Call::TrophicIncoherence { .. } => "trophic_incoherence",
            Call::FlowHierarchy => "flow_hierarchy",
            Call::GlobalReachingCentrality { .. } => "global_reaching_centrality",
            Call::Constraint => "constraint",
            Call::EffectiveSize => "effective_size",
            Call::LocalEfficiency => "local_efficiency",
            Call::Coloring { .. } => "coloring",
            Call::IndependentSet { .. } => "independent_set",
            Call::Closeness { .. } => "closeness",
            Call::Harmonic { .. } => "harmonic",
            Call::Betweenness { .. } => "betweenness",
            Call::EdgeBetweenness { .. } => "edge_betweenness",
            Call::SpanningTree { .. } => "spanning_tree",
            Call::LabelPropagation { .. } => "label_propagation",
            Call::Louvain { .. } => "louvain",
            Call::Leiden { .. } => "leiden",
            Call::LayoutFa2 { .. } => "layout_fa2",
            Call::LayoutFr { .. } => "layout_fr",
            Call::NeighborAgg { .. } => "neighbors_agg",
            Call::Density { .. } => "density",
            Call::AvgPathLength { .. } => "avg_path_length",
            Call::Diameter { .. } => "diameter",
            Call::Describe { .. } => "describe",
            Call::Strength { .. } => "strength",
            Call::Eigenvector { .. } => "eigenvector",
            Call::Katz { .. } => "katz",
            Call::Fiedler { .. } => "fiedler",
            Call::AlgebraicConnectivity { .. } => "algebraic_connectivity",
            Call::Robustness { .. } => "robustness",
            Call::Transitivity => "transitivity",
            Call::Assortativity { .. } => "assortativity",
            Call::Hits { .. } => "hits",
            Call::AvgNeighborDegree { .. } => "avg_neighbor_degree",
            Call::Efficiency { .. } => "efficiency",
            Call::Eccentricity { .. } => "eccentricity",
            Call::Reciprocity => "reciprocity",
            Call::NodeReciprocity => "node_reciprocity",
            Call::DirectedTriangles => "directed_triangles",
            Call::FastRp { .. } => "fastrp",
        }
    }

    /// The function's spec.
    pub fn spec(&self) -> &'static FunctionSpec {
        lookup(self.name()).expect("every call has a spec")
    }

    /// The type of output `field`: its spec's, but for `degree`, a count,
    /// whose normalized form is a share of the other nodes, `fastrp`,
    /// whose vectors are as long as the call says, and synchronous
    /// `label_propagation`, whose labels are nodes, by their ids.
    pub fn output_type(&self, field: usize) -> Option<ColumnType> {
        let ty = self.spec().outputs.get(field)?.ty;
        Some(match self {
            Call::Degree {
                normalized: true, ..
            } => ColumnType::Float64,
            Call::FastRp { dimensions, .. } => ColumnType::Vector(*dimensions),
            Call::LabelPropagation {
                synchronous: true, ..
            } => ColumnType::Node,
            _ => ty,
        })
    }

    /// The call a normalized one is a scaled form of; `None` for a call that
    /// is not normalized.
    pub(super) fn unnormalized(&self) -> Option<Call> {
        let mut call = *self;
        match &mut call {
            Call::Degree { normalized, .. }
            | Call::Betweenness { normalized, .. }
            | Call::EdgeBetweenness { normalized, .. }
                if *normalized =>
            {
                *normalized = false;
                Some(call)
            }
            _ => None,
        }
    }

    /// The value of the literal parameter `name` (`None` for a weight, an
    /// attribute, a dtype, or a name the function does not have).
    fn value(&self, name: &str) -> Option<Value> {
        Some(match (self, name) {
            (
                Call::Degree { direction, .. }
                | Call::PageRank { direction, .. }
                | Call::Closeness { direction, .. }
                | Call::Harmonic { direction, .. }
                | Call::Betweenness { direction, .. }
                | Call::EdgeBetweenness { direction, .. }
                | Call::NeighborAgg { direction, .. }
                | Call::Density { direction }
                | Call::AvgPathLength { direction, .. }
                | Call::Diameter { direction, .. }
                | Call::Describe { direction, .. }
                | Call::Strength { direction }
                | Call::Eigenvector { direction, .. }
                | Call::Katz { direction, .. }
                | Call::Assortativity { direction, .. }
                | Call::AvgNeighborDegree { direction }
                | Call::Efficiency { direction, .. }
                | Call::Eccentricity { direction }
                | Call::ReachingCentrality { direction, .. }
                | Call::GlobalReachingCentrality { direction, .. }
                | Call::FastRp { direction, .. },
                "direction",
            ) => dir(*direction),
            (
                Call::Degree { normalized, .. }
                | Call::Betweenness { normalized, .. }
                | Call::EdgeBetweenness { normalized, .. },
                "normalized",
            ) => Value::Bool(*normalized),
            (Call::Betweenness { endpoints, .. }, "endpoints") => Value::Bool(*endpoints),
            (Call::PageRank { damping, .. }, "damping") => Value::Float(*damping),
            (Call::PageRank { max_iter, .. }, "max_iter")
            | (Call::LabelPropagation { max_iter, .. }, "max_iter")
            | (Call::Eigenvector { max_iter, .. }, "max_iter")
            | (Call::Katz { max_iter, .. }, "max_iter")
            | (
                Call::TrophicLevel { max_iter, .. } | Call::TrophicIncoherence { max_iter, .. },
                "max_iter",
            )
            | (Call::Fiedler { max_iter, .. }, "max_iter")
            | (Call::AlgebraicConnectivity { max_iter, .. }, "max_iter")
            | (Call::Hits { max_iter, .. }, "max_iter") => Value::UInt(u64::from(*max_iter)),
            (Call::PageRank { tol, .. }, "tol")
            | (Call::Eigenvector { tol, .. }, "tol")
            | (Call::Katz { tol, .. }, "tol")
            | (Call::TrophicLevel { tol, .. } | Call::TrophicIncoherence { tol, .. }, "tol")
            | (Call::Fiedler { tol, .. }, "tol")
            | (Call::AlgebraicConnectivity { tol, .. }, "tol")
            | (Call::Hits { tol, .. }, "tol") => Value::Float(*tol),
            (Call::Katz { alpha, .. }, "alpha") => Value::Float(*alpha),
            (Call::Robustness { order, .. }, "order") => Value::Str(order),
            (Call::Coloring { strategy }, "strategy") => Value::Str(strategy),
            (Call::Assortativity { kind, .. }, "kind") => Value::Str(kind),
            (Call::ConnectedComponents { strong }, "mode") => {
                Value::Str(if *strong { "strong" } else { "weak" })
            }
            (Call::SpanningTree { maximum }, "objective") => {
                Value::Str(if *maximum { "max" } else { "min" })
            }
            (Call::Betweenness { sample, .. }, "sample")
            | (Call::EdgeBetweenness { sample, .. }, "sample")
            | (Call::Closeness { sample, .. } | Call::Harmonic { sample, .. }, "sample")
            | (Call::AvgPathLength { sample, .. }, "sample")
            | (
                Call::ReachingCentrality { sample, .. }
                | Call::GlobalReachingCentrality { sample, .. },
                "sample",
            )
            | (Call::Efficiency { sample, .. }, "sample") => opt_f64(*sample),
            (
                Call::Betweenness { sample_size, .. }
                | Call::EdgeBetweenness { sample_size, .. }
                | Call::Closeness { sample_size, .. }
                | Call::Harmonic { sample_size, .. },
                "sample_size",
            ) => opt_u64(sample_size.map(u64::from)),
            (
                Call::Betweenness { seed, .. }
                | Call::EdgeBetweenness { seed, .. }
                | Call::Closeness { seed, .. }
                | Call::Harmonic { seed, .. }
                | Call::LabelPropagation { seed, .. }
                | Call::Louvain { seed, .. }
                | Call::Leiden { seed, .. }
                | Call::LayoutFa2 { seed, .. }
                | Call::LayoutFr { seed, .. }
                | Call::Fiedler { seed, .. }
                | Call::AlgebraicConnectivity { seed, .. }
                | Call::Robustness { seed, .. }
                | Call::IndependentSet { seed }
                | Call::FastRp { seed, .. },
                "seed",
            ) => opt_u64(*seed),
            (Call::Louvain { resolution, .. } | Call::Leiden { resolution, .. }, "resolution") => {
                Value::Float(*resolution)
            }
            (Call::Leiden { cpm, .. }, "objective") => {
                Value::Str(if *cpm { "cpm" } else { "modularity" })
            }
            (Call::Louvain { parallel, .. }, "parallel") => {
                parallel.map_or(Value::Null, Value::Bool)
            }
            (Call::Louvain { level, .. }, "level") => opt_u64(level.map(u64::from)),
            (Call::LabelPropagation { parallel, .. }, "parallel") => Value::Bool(*parallel),
            (Call::LabelPropagation { fixed, .. }, "fixed") => Value::Bool(*fixed),
            (Call::LabelPropagation { synchronous, .. }, "synchronous") => {
                Value::Bool(*synchronous)
            }
            (Call::ClusteringCoefficient { mode }, "mode") => Value::Str(mode),
            (Call::LayoutFr { iterations, .. }, "iterations") => {
                Value::UInt(u64::from(*iterations))
            }
            (Call::LayoutFa2 { k, .. } | Call::LayoutFr { k, .. }, "k") => Value::Float(*k),
            (Call::LayoutFa2 { gravity, .. } | Call::LayoutFr { gravity, .. }, "gravity") => {
                Value::Float(*gravity)
            }
            (Call::LayoutFa2 { multilevel, .. }, "multilevel") => Value::Bool(*multilevel),
            (Call::LayoutFa2 { iterations, .. }, "iterations") => {
                opt_u64(iterations.map(u64::from))
            }
            (Call::LayoutFa2 { strong_gravity, .. }, "strong_gravity") => {
                Value::Bool(*strong_gravity)
            }
            (Call::LayoutFa2 { lin_log, .. }, "lin_log") => Value::Bool(*lin_log),
            (Call::LayoutFa2 { compact, .. }, "compact") => Value::Bool(*compact),
            (Call::LayoutFa2 { theta, .. }, "theta") => opt_f64(*theta),
            (
                Call::LayoutFa2 {
                    jitter_tolerance, ..
                },
                "jitter_tolerance",
            ) => Value::Float(*jitter_tolerance),
            (Call::NeighborAgg { agg, .. }, "agg") => Value::Str(agg_name(*agg)),
            (Call::Diameter { approximate, .. }, "approximate") => {
                approximate.map_or(Value::Null, Value::Bool)
            }
            (Call::Closeness { wf_improved, .. }, "wf_improved") => Value::Bool(*wf_improved),
            (Call::FastRp { dimensions, .. }, "dimensions") => Value::UInt(u64::from(*dimensions)),
            (
                Call::FastRp {
                    iteration_weights, ..
                },
                "iteration_weights",
            ) => Value::List(*iteration_weights),
            (
                Call::FastRp {
                    normalization_strength,
                    ..
                },
                "normalization_strength",
            ) => Value::Float(*normalization_strength),
            (Call::Describe { full, .. }, "full") => Value::Bool(*full),
            (Call::Describe { touched, .. }, "nodes") => {
                Value::Str(if *touched { "touched" } else { "all" })
            }
            _ => return None,
        })
    }

    /// Every literal parameter and its value, in the spec's order: what the
    /// call computes with, for `EXPLAIN` and messages. Weights, attributes and
    /// the dtype are not part of a call and are left out.
    pub fn values(&self) -> Vec<(&'static ParamSpec, Value)> {
        self.spec()
            .params
            .iter()
            .filter_map(|p| self.value(p.name).map(|v| (p, v)))
            .collect()
    }

    /// The call's identity: its function and its parameters, each as a
    /// presence-tagged bit pattern so a null never collides with a value.
    fn key(&self) -> (usize, Vec<u64>) {
        let index = FUNCTIONS
            .iter()
            .position(|f| f.name == self.name())
            .expect("every call has a spec");
        let mut bits = Vec::new();
        for (param, value) in self.values() {
            let (tag, v) = match value {
                Value::Null => (0, 0),
                Value::Bool(b) => (1, u64::from(b)),
                Value::UInt(u) => (2, u),
                Value::Float(f) => (3, f.to_bits()),
                Value::Str(s) => (
                    4,
                    param.ty.choices().iter().position(|c| *c == s).unwrap_or(0) as u64,
                ),
                // Its length, then its numbers.
                Value::List(list) => {
                    let numbers = list.as_slice();
                    bits.extend([5, numbers.len() as u64]);
                    bits.extend(numbers.iter().map(|x| x.to_bits()));
                    continue;
                }
            };
            bits.extend([tag, v]);
        }
        (index, bits)
    }
}

impl PartialEq for Call {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl Eq for Call {}

impl Hash for Call {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key().hash(state)
    }
}

impl PartialOrd for Call {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Call {
    fn cmp(&self, other: &Self) -> Ordering {
        self.key().cmp(&other.key())
    }
}

/// Validated values, one per parameter of a spec (defaults filled in), read by
/// a spec's builder.
pub(crate) struct Values {
    params: &'static [ParamSpec],
    values: Vec<Value>,
}

impl Values {
    fn get(&self, name: &str) -> Value {
        let i = self
            .params
            .iter()
            .position(|p| p.name == name)
            .unwrap_or_else(|| panic!("the spec has no parameter {name:?}"));
        self.values[i]
    }

    pub(crate) fn float(&self, name: &str) -> f64 {
        match self.get(name) {
            Value::Float(f) => f,
            other => panic!("{name} is not a float: {other:?}"),
        }
    }

    pub(crate) fn optional_float(&self, name: &str) -> Option<f64> {
        match self.get(name) {
            Value::Float(f) => Some(f),
            _ => None,
        }
    }

    pub(crate) fn count(&self, name: &str) -> u32 {
        match self.get(name) {
            Value::UInt(u) => u32::try_from(u).expect("a count is validated below 2^32"),
            other => panic!("{name} is not a count: {other:?}"),
        }
    }

    pub(crate) fn optional_count(&self, name: &str) -> Option<u32> {
        match self.get(name) {
            Value::UInt(u) => Some(u32::try_from(u).expect("a count is validated below 2^32")),
            _ => None,
        }
    }

    pub(crate) fn seed(&self, name: &str) -> Option<u64> {
        match self.get(name) {
            Value::UInt(u) => Some(u),
            _ => None,
        }
    }

    pub(crate) fn opt_bool(&self, name: &str) -> Option<bool> {
        match self.get(name) {
            Value::Bool(b) => Some(b),
            _ => None,
        }
    }

    pub(crate) fn bool(&self, name: &str) -> bool {
        match self.get(name) {
            Value::Bool(b) => b,
            other => panic!("{name} is not a bool: {other:?}"),
        }
    }

    pub(crate) fn str(&self, name: &str) -> &'static str {
        match self.get(name) {
            Value::Str(s) => s,
            other => panic!("{name} is not a string: {other:?}"),
        }
    }

    pub(crate) fn list(&self, name: &str) -> NumberList {
        match self.get(name) {
            Value::List(list) => list,
            other => panic!("{name} is not a list: {other:?}"),
        }
    }

    pub(crate) fn direction(&self, name: &str) -> Direction {
        parse_direction(self.str(name)).expect("a direction is validated")
    }
}

/// Validate one argument against its parameter: its type, then its range.
fn check(param: &ParamSpec, arg: Arg) -> Result<Value, ParamErrorKind> {
    let value = check_type(param, arg)?;
    let number = match value {
        Value::Float(f) => Some(f),
        Value::UInt(u) => Some(u as f64),
        _ => None,
    };
    match number {
        Some(x) if !param.range.contains(x) => Err(ParamErrorKind::OutOfRange(param.range)),
        _ => Ok(value),
    }
}

/// Validate one argument against its parameter's type.
fn check_type(param: &ParamSpec, arg: Arg) -> Result<Value, ParamErrorKind> {
    let expected = |e| Err(ParamErrorKind::Expected(e));
    let number = |arg: Arg, want: Expected| match arg {
        Arg::Int(i) => Ok(Value::Float(i as f64)),
        Arg::Float(f) if f.is_finite() => Ok(Value::Float(f)),
        Arg::Float(_) => expected(Expected::FiniteNumber),
        _ => expected(want),
    };
    match param.ty {
        ParamType::Float => number(arg, Expected::Number),
        ParamType::OptionalFloat => match arg {
            Arg::Null => Ok(Value::Null),
            arg => number(arg, Expected::NumberOrNull),
        },
        ParamType::Count => match arg {
            Arg::Int(i) if (0..=i128::from(u32::MAX)).contains(&i) => Ok(Value::UInt(i as u64)),
            _ => expected(Expected::Count),
        },
        ParamType::OptionalCount => match arg {
            Arg::Null => Ok(Value::Null),
            Arg::Int(i) if (0..=i128::from(u32::MAX)).contains(&i) => Ok(Value::UInt(i as u64)),
            _ => expected(Expected::CountOrNull),
        },
        ParamType::Seed => match arg {
            Arg::Null => Ok(Value::Null),
            Arg::Int(i) if (0..=i128::from(u64::MAX)).contains(&i) => Ok(Value::UInt(i as u64)),
            _ => expected(Expected::Seed),
        },
        ParamType::Bool => match arg {
            Arg::Bool(b) => Ok(Value::Bool(b)),
            _ => expected(Expected::Bool),
        },
        ParamType::OptionalBool => match arg {
            Arg::Null => Ok(Value::Null),
            Arg::Bool(b) => Ok(Value::Bool(b)),
            _ => expected(Expected::BoolOrNull),
        },
        ParamType::NumberList => match arg {
            Arg::List(items) if (1..=MAX_LIST).contains(&items.len()) => {
                let numbers = items.into_iter().map(|x| match x {
                    Arg::Int(i) => Some(i as f64),
                    Arg::Float(f) if f.is_finite() => Some(f),
                    _ => None,
                });
                match numbers.collect::<Option<Vec<f64>>>() {
                    Some(numbers) => Ok(Value::List(NumberList::new(&numbers))),
                    None => expected(Expected::NumberList),
                }
            }
            _ => expected(Expected::NumberList),
        },
        ParamType::Choice(_) | ParamType::Direction(_) | ParamType::Dtype => {
            let choices = param.ty.choices();
            match arg {
                Arg::Str(s) => match choices.iter().find(|c| **c == s) {
                    Some(c) => Ok(Value::Str(c)),
                    None => Err(ParamErrorKind::NotOneOf(choices)),
                },
                _ => Err(ParamErrorKind::NotOneOf(choices)),
            }
        }
        ParamType::Weight | ParamType::Attribute => match arg {
            Arg::Null => Ok(Value::Null),
            _ => Err(ParamErrorKind::Expression),
        },
    }
}

impl FunctionSpec {
    /// Validate a call's named arguments and build the [`Call`].
    ///
    /// Arguments are checked in the order given, so the first bad one is the
    /// one reported; a parameter not given takes its default. A weight or an
    /// attribute may be given only as null: the front end evaluates those and
    /// passes them to the [`Evaluator`](super::Evaluator).
    pub fn resolve<S: AsRef<str>>(
        &'static self,
        args: impl IntoIterator<Item = (S, Arg)>,
    ) -> Result<Resolved, ParamError> {
        let params = self.params;
        let mut given: Vec<Option<Value>> = vec![None; params.len()];
        for (name, arg) in args {
            let name = name.as_ref();
            let error = |kind| ParamError {
                function: self.name,
                param: name.to_string(),
                kind,
            };
            let Some(i) = params.iter().position(|p| p.name == name) else {
                return Err(error(ParamErrorKind::Unknown));
            };
            if given[i].is_some() {
                return Err(error(ParamErrorKind::Duplicate));
            }
            given[i] = Some(check(&params[i], arg).map_err(error)?);
        }
        let values = Values {
            params,
            values: given
                .into_iter()
                .zip(params)
                .map(|(v, p)| v.unwrap_or(p.default))
                .collect(),
        };
        // A sample is a fraction of the nodes or a number of them (URSA-226).
        let sampled = |name| self.param(name).is_some() && values.get(name) != Value::Null;
        if sampled("sample") && sampled("sample_size") {
            return Err(ParamError {
                function: self.name,
                param: "sample_size".into(),
                kind: ParamErrorKind::NotWith("sample"),
            });
        }
        let dtype = match self.param("dtype") {
            Some(_) if values.str("dtype") == "f32" => OutputDtype::F32,
            _ => OutputDtype::F64,
        };
        Ok(Resolved {
            call: (self.build)(&values),
            dtype,
        })
    }
}
