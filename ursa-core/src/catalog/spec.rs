//! The function specs: what each graph function takes and returns.

use arrow::datatypes::DataType;

use super::call::{Call, Values};
use crate::algo::AggKind;
use crate::topology::Direction;

/// What kind of function a spec describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    /// An algorithm: values per node, or edges it picks out ([`Shape`]).
    Algorithm,
    /// A layout: per-node `x` and `y` positions from one run.
    Layout,
    /// A per-node aggregation of a node attribute over each node's neighbours.
    Aggregation,
    /// A whole-graph statistic: one row.
    Statistic,
}

/// What a per-node function's value is to a reader of its column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputKind {
    /// A quantity of the node: a score, a count, a coefficient. It can size
    /// a node, be averaged and be ordered.
    Metric,
    /// A group the node is in: a community or a component. Its value is a
    /// name, not a quantity.
    Category,
    /// A vector (an embedding): compared with another's, not read by itself.
    Vector,
}

/// How many rows a function's outputs have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// One row per node, in dense node order.
    PerNode,
    /// A single row.
    OneRow,
    /// One row per edge the function picks out (`bridges`), in edge order.
    /// The first outputs are the edge's keys, [`EDGE_KEYS`]: its endpoints
    /// `src` and `dst` as dense node numbers ([`ColumnType::Node`]), in the
    /// direction the edge row stores them, and the row itself, `edge`
    /// ([`ColumnType::Edge`]). A function that reads edges as undirected
    /// names an unordered pair by one of its rows (`bridges`: the first,
    /// the smallest id), so `src` and `dst` are that row's, and the edge
    /// joins the edge table on its row number. Any value columns follow the
    /// keys. A front end shows ids in place of the node numbers and its own
    /// row numbers in place of the edge ids, as it shows ids in place of a
    /// per-node function's node order.
    PerEdge,
}

/// A parameter value as the catalog stores it: a default, or a resolved
/// argument (see [`Call::values`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    UInt(u64),
    Float(f64),
    Str(&'static str),
    List(NumberList),
}

/// The most numbers a [`ParamType::NumberList`] takes: a [`Call`] is `Copy`,
/// so it holds its numbers in place.
pub const MAX_LIST: usize = 16;

/// A short list of finite numbers, held in place: the value of a
/// [`ParamType::NumberList`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NumberList {
    len: usize,
    /// The numbers, then zeros.
    values: [f64; MAX_LIST],
}

impl NumberList {
    /// The list of `numbers`: at most [`MAX_LIST`].
    pub const fn new(numbers: &[f64]) -> NumberList {
        assert!(numbers.len() <= MAX_LIST, "more numbers than a list takes");
        let mut values = [0.0; MAX_LIST];
        let mut i = 0;
        while i < numbers.len() {
            values[i] = numbers[i];
            i += 1;
        }
        NumberList {
            len: numbers.len(),
            values,
        }
    }

    /// The numbers.
    pub fn as_slice(&self) -> &[f64] {
        &self.values[..self.len]
    }
}

/// The directions every directed function accepts.
pub const ALL_DIRECTIONS: &[&str] = &["out", "in", "both"];
/// What `clustering_coefficient` can compute: the undirected coefficient, or
/// one of two that respect direction, each named by who defined it, as
/// "directed" alone would not say which.
const CLUSTERING_MODES: &[&str] = &["undirected", "graphalytics", "fagiolo"];
/// The output dtypes a float-valued function can emit.
const DTYPES: &[&str] = &["f64", "f32"];
/// The neighbour aggregations.
const AGGS: &[&str] = &["mean", "sum", "min", "max", "count", "n_unique"];

/// What a parameter accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamType {
    /// A finite number; an integer is accepted.
    Float,
    /// A finite number, or null.
    OptionalFloat,
    /// A non-negative integer below 2^32.
    Count,
    /// A non-negative integer below 2^32, or null for the function's own
    /// choice (`layout_fa2`'s `iterations`, which coarse to fine schedules).
    OptionalCount,
    /// A non-negative integer below 2^64, or null for the kernel's fixed
    /// default seed.
    Seed,
    /// A boolean.
    Bool,
    /// A boolean, or null for the function's own choice (`louvain`'s
    /// `parallel`, which follows the graph's size).
    OptionalBool,
    /// A list of 1 to [`MAX_LIST`] finite numbers (`fastrp`'s
    /// `iteration_weights`).
    NumberList,
    /// One of these strings.
    Choice(&'static [&'static str]),
    /// A direction: one of these of `'out'`, `'in'` and `'both'`.
    Direction(&'static [&'static str]),
    /// The output dtype of a float-valued function: `'f64'` or `'f32'`, which
    /// narrows the emitted column (the kernel still computes in `f64`).
    Dtype,
    /// A per-edge weight: an expression over the edge columns the front end
    /// evaluates to one non-negative `f64` per edge row and passes as
    /// [`Inputs::weights`](super::Inputs). Null (the default) is unweighted.
    Weight,
    /// A per-node attribute: the column a neighbour aggregation reads, evaluated
    /// by the front end and passed as [`Inputs::attribute`](super::Inputs).
    Attribute,
}

impl ParamType {
    /// The accepted strings of a choice, direction or dtype; empty otherwise.
    pub fn choices(&self) -> &'static [&'static str] {
        match self {
            ParamType::Choice(c) | ParamType::Direction(c) => c,
            ParamType::Dtype => DTYPES,
            _ => &[],
        }
    }

    /// Whether the front end evaluates this parameter itself (a weight or an
    /// attribute) instead of passing it to [`FunctionSpec::resolve`].
    pub fn is_expression(&self) -> bool {
        matches!(self, ParamType::Weight | ParamType::Attribute)
    }
}

/// One end of a [`Range`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bound {
    pub value: f64,
    /// Whether `value` itself is allowed.
    pub inclusive: bool,
}

/// The numbers a numeric parameter accepts (#416): every finite number of its
/// type unless an end is set. A null, where the type takes one, is always
/// accepted.
///
/// Only values with no meaning are outside a range (a damping factor of -1, a
/// sampled fraction of 2), or values that return something other than what
/// the function is for (zero iterations). A front end shows the range beside
/// the parameter and words the error ([`Range::describe`] is the shared
/// wording: `between 0 and 1`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Range {
    pub min: Option<Bound>,
    pub max: Option<Bound>,
}

// A bound is never NaN, so equality is total.
impl Eq for Range {}

const fn bound(value: f64, inclusive: bool) -> Option<Bound> {
    Some(Bound { value, inclusive })
}

impl Range {
    /// No limit.
    pub const ANY: Range = Range {
        min: None,
        max: None,
    };

    /// `min <= x <= max`.
    pub const fn between(min: f64, max: f64) -> Range {
        Range {
            min: bound(min, true),
            max: bound(max, true),
        }
    }

    /// `min <= x`.
    pub const fn at_least(min: f64) -> Range {
        Range {
            min: bound(min, true),
            max: None,
        }
    }

    /// `min <= x < max`.
    pub const fn at_least_below(min: f64, max: f64) -> Range {
        Range {
            min: bound(min, true),
            max: bound(max, false),
        }
    }

    /// `min < x`.
    pub const fn above(min: f64) -> Range {
        Range {
            min: bound(min, false),
            max: None,
        }
    }

    /// `min < x <= max`.
    pub const fn above_up_to(min: f64, max: f64) -> Range {
        Range {
            min: bound(min, false),
            max: bound(max, true),
        }
    }

    /// Whether the range limits anything.
    pub fn is_limited(&self) -> bool {
        self.min.is_some() || self.max.is_some()
    }

    /// Whether `x` is in the range.
    pub fn contains(&self, x: f64) -> bool {
        let above = self
            .min
            .is_none_or(|b| x > b.value || (b.inclusive && x == b.value));
        let below = self
            .max
            .is_none_or(|b| x < b.value || (b.inclusive && x == b.value));
        above && below
    }

    /// The range in words, to follow "must be": `between 0 and 1`, `above 0
    /// and at most 1`, `at least 1`, `above 0`. `None` for [`Range::ANY`].
    pub fn describe(&self) -> Option<String> {
        let low = |b: Bound| {
            let word = if b.inclusive { "at least" } else { "above" };
            format!("{word} {}", b.value)
        };
        let high = |b: Bound| {
            let word = if b.inclusive { "at most" } else { "below" };
            format!("{word} {}", b.value)
        };
        match (self.min, self.max) {
            (None, None) => None,
            (Some(min), Some(max)) if min.inclusive && max.inclusive => {
                Some(format!("between {} and {}", min.value, max.value))
            }
            (Some(min), Some(max)) => Some(format!("{} and {}", low(min), high(max))),
            (Some(min), None) => Some(low(min)),
            (None, Some(max)) => Some(high(max)),
        }
    }
}

/// One parameter of a function.
#[derive(Debug, Clone, Copy)]
pub struct ParamSpec {
    pub name: &'static str,
    pub ty: ParamType,
    /// The value when the argument is not given.
    pub default: Value,
    /// The numbers a numeric parameter accepts; [`Range::ANY`] otherwise.
    pub range: Range,
    /// One line on what it does.
    pub doc: &'static str,
}

impl ParamSpec {
    /// The parameter, accepting only numbers in `range`.
    pub const fn within(mut self, range: Range) -> ParamSpec {
        self.range = range;
        self
    }
}

/// The Arrow type of an output column, before any `dtype` narrowing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnType {
    Boolean,
    UInt32,
    UInt64,
    Int64,
    Float32,
    Float64,
    /// A vector of this many `Float32`s (`fastrp`'s embedding), an Arrow
    /// fixed-size list. A spec gives the length at the parameters' defaults,
    /// [`Call::output_type`] a call's.
    Vector(u32),
    /// A dense node number (`UInt32`), an end of a [`Shape::PerEdge`] row:
    /// a front end shows the node's id in its place.
    Node,
    /// An edge id (`UInt32`): the edge's row among the rows the topology was
    /// built from ([`crate::topology::Adjacency::edge_ids`]). A front end
    /// shows its own row number in its place.
    Edge,
}

impl ColumnType {
    /// The Arrow type the evaluator emits; a [`ColumnType::Node`] or
    /// [`ColumnType::Edge`] is a `UInt32` a front end translates.
    pub fn data_type(&self) -> DataType {
        match self {
            ColumnType::Boolean => DataType::Boolean,
            ColumnType::UInt32 | ColumnType::Node | ColumnType::Edge => DataType::UInt32,
            ColumnType::UInt64 => DataType::UInt64,
            ColumnType::Int64 => DataType::Int64,
            ColumnType::Float32 => DataType::Float32,
            ColumnType::Float64 => DataType::Float64,
            ColumnType::Vector(n) => DataType::new_fixed_size_list(
                DataType::Float32,
                i32::try_from(*n).expect("a vector's length is limited by its parameter"),
                true,
            ),
        }
    }
}

/// One output column of a function.
#[derive(Debug, Clone, Copy)]
pub struct OutputSpec {
    /// The column's name: the function's name for a single-output function.
    pub name: &'static str,
    /// Its type at `dtype='f64'`. `dtype='f32'` narrows a `Float64` column of a
    /// function with a [`ParamType::Dtype`] parameter to `Float32`.
    pub ty: ColumnType,
    /// Whether a value can be null (a neighbour aggregation over no attributed
    /// neighbours, `describe`'s `n_components` without `full`).
    pub nullable: bool,
}

/// One graph function.
#[derive(Debug)]
pub struct FunctionSpec {
    pub name: &'static str,
    pub family: Family,
    /// One line on what it computes.
    pub summary: &'static str,
    /// The NetworkX call it matches, as `docs/semantics.md` pins it (`G` the
    /// `DiGraph` of the rows, `U = nx.Graph(G)`); `None` where nothing is pinned.
    pub networkx: Option<&'static str>,
    /// The parameters besides the graph, in the order a call lists them.
    pub params: &'static [ParamSpec],
    pub outputs: &'static [OutputSpec],
    pub shape: Shape,
    /// Builds the call from validated values, one per parameter.
    pub(super) build: fn(&Values) -> Call,
}

impl FunctionSpec {
    /// The parameter called `name`.
    pub fn param(&self, name: &str) -> Option<&'static ParamSpec> {
        // `params` is `'static`, so the reference outlives `self`.
        let params: &'static [ParamSpec] = self.params;
        params.iter().find(|p| p.name == name)
    }

    /// The directions the function accepts, as their names; empty for one
    /// without a `direction` parameter.
    pub fn directions(&self) -> &'static [&'static str] {
        self.params
            .iter()
            .find_map(|p| match p.ty {
                ParamType::Direction(d) => Some(d),
                _ => None,
            })
            .unwrap_or(&[])
    }

    /// What the function's per-node value is: a metric (`pagerank`,
    /// `degree`) or a category (`louvain`'s community). `None` for a
    /// statistic, whose row is not about a node, and for a layout, whose
    /// columns are positions.
    pub fn output_kind(&self) -> Option<OutputKind> {
        match self.family {
            Family::Algorithm => Some(match self.name {
                "connected_components"
                | "label_propagation"
                | "louvain"
                | "leiden"
                | "biconnected_components"
                | "coloring" => OutputKind::Category,
                "fastrp" => OutputKind::Vector,
                _ => OutputKind::Metric,
            }),
            Family::Aggregation => Some(OutputKind::Metric),
            Family::Layout | Family::Statistic => None,
        }
    }

    /// Whether the function takes a `weight`.
    pub fn weighted(&self) -> bool {
        self.params.iter().any(|p| p.ty == ParamType::Weight)
    }

    /// Whether the function takes a `dtype`: its output is `Float64` and can be
    /// narrowed to `Float32`.
    pub fn narrows(&self) -> bool {
        self.params.iter().any(|p| p.ty == ParamType::Dtype)
    }

    /// Whether the function reads a node attribute (a neighbour aggregation).
    pub fn reads_attribute(&self) -> bool {
        self.params.iter().any(|p| p.ty == ParamType::Attribute)
    }
}

/// The keys that open every [`Shape::PerEdge`] function's outputs: the
/// edge's ends and its row.
pub const EDGE_KEYS: [OutputSpec; 3] = [
    out("src", ColumnType::Node),
    out("dst", ColumnType::Node),
    out("edge", ColumnType::Edge),
];

/// The function called `name`.
pub fn lookup(name: &str) -> Option<&'static FunctionSpec> {
    FUNCTIONS.iter().find(|f| f.name == name)
}

/// Every function's name, in catalog order.
pub fn names() -> impl Iterator<Item = &'static str> {
    FUNCTIONS.iter().map(|f| f.name)
}

/// A direction's name: `'out'`, `'in'` or `'both'`.
pub fn direction_name(d: Direction) -> &'static str {
    match d {
        Direction::Out => "out",
        Direction::In => "in",
        Direction::Both => "both",
    }
}

/// The direction called `name`.
pub fn parse_direction(name: &str) -> Option<Direction> {
    match name {
        "out" => Some(Direction::Out),
        "in" => Some(Direction::In),
        "both" => Some(Direction::Both),
        _ => None,
    }
}

// --- the table ---------------------------------------------------------------

const fn param(name: &'static str, ty: ParamType, default: Value, doc: &'static str) -> ParamSpec {
    ParamSpec {
        name,
        ty,
        default,
        range: Range::ANY,
        doc,
    }
}

const fn out(name: &'static str, ty: ColumnType) -> OutputSpec {
    OutputSpec {
        name,
        ty,
        nullable: false,
    }
}

const DIRECTION_ALL: ParamSpec = param(
    "direction",
    ParamType::Direction(ALL_DIRECTIONS),
    Value::Str("out"),
    "Follow out-edges, in-edges, or both (the undirected view).",
);
const WEIGHT: ParamSpec = param(
    "weight",
    ParamType::Weight,
    Value::Null,
    "A non-negative weight per edge; null is unweighted.",
);
/// The weight of a function that adds weights up along paths: a length, so a
/// heavier edge is a longer one (URSA-153).
const WEIGHT_AS_DISTANCE: ParamSpec = param(
    "weight",
    ParamType::Weight,
    Value::Null,
    "A non-negative weight per edge, read as a distance: a heavier edge is longer. For a tie \
     strength (more is closer), pass 1.0 / w; null is unweighted.",
);
const NORMALIZED: ParamSpec = param(
    "normalized",
    ParamType::Bool,
    Value::Bool(false),
    "Divide by the largest value possible in a graph of this many nodes, so that scores of \
     graphs of different sizes compare.",
);
const DTYPE: ParamSpec = param(
    "dtype",
    ParamType::Dtype,
    Value::Str("f64"),
    "Emit the column as 'f64' or 'f32'.",
);
const SEED: ParamSpec = param(
    "seed",
    ParamType::Seed,
    Value::Null,
    "Seed for the deterministic random stream; null is a fixed default.",
);
const SPECTRAL_MAX_ITER: ParamSpec = param(
    "max_iter",
    ParamType::Count,
    Value::UInt(1000),
    "Iteration cap; a run that reaches it before converging says so in a notice.",
)
.within(Range::at_least(1.0));
const SPECTRAL_TOL: ParamSpec = param(
    "tol",
    ParamType::Float,
    Value::Float(1e-6),
    "Converged once the residual |Lx - ax| of the unit vector x is at most tol times the \
     eigenvalue a.",
)
.within(Range::at_least(0.0));
const LAYOUT_K: ParamSpec = param(
    "k",
    ParamType::Float,
    Value::Float(1.0),
    "Ideal edge length; sets the units of the positions.",
)
.within(Range::above(0.0));
const TROPHIC_MAX_ITER: ParamSpec = param(
    "max_iter",
    ParamType::Count,
    Value::UInt(1000),
    "Iteration cap for each strongly connected group of nodes; a run that reaches it before \
     converging says so in a notice. A graph without cycles takes none.",
)
.within(Range::at_least(1.0));
const TROPHIC_TOL: ParamSpec = param(
    "tol",
    ParamType::Float,
    Value::Float(1e-12),
    "Converged once every level is within tol times the largest level of the exact one, or as \
     near as rounding allows.",
)
.within(Range::at_least(0.0));
/// `sample` as a number of nodes (URSA-226), beside it on every function
/// that takes the two; [`FunctionSpec::resolve`] refuses both at once.
const SAMPLE_SIZE: ParamSpec = param(
    "sample_size",
    ParamType::OptionalCount,
    Value::Null,
    "Estimate from this many nodes: sample with a count in place of a fraction, so not with \
     sample. As many as the graph has, or more, is exact, as null is.",
)
.within(Range::at_least(1.0));
/// The way a node reaches others: an edge followed either way would only find
/// its connected component.
const REACHING_DIRECTION: ParamSpec = param(
    "direction",
    ParamType::Direction(&["out", "in"]),
    Value::Str("out"),
    "'out' for the nodes a node reaches, 'in' for the nodes that reach it.",
);
const REACHING_SAMPLE: ParamSpec = param(
    "sample",
    ParamType::OptionalFloat,
    Value::Null,
    "Estimate from which of this fraction of the nodes, evenly spaced, a node reaches; 1 is \
     always exact. NULL (the default) is exact, but on a graph so large that it could take \
     minutes an estimate from 4,096 nodes, with a notice.",
)
.within(Range::above_up_to(0.0, 1.0));
const XY: &[OutputSpec] = &[out("x", ColumnType::Float32), out("y", ColumnType::Float32)];

/// Every graph function, besides the traversals (`ursa-engine`'s `traversal`).
pub static FUNCTIONS: &[FunctionSpec] = &[
    FunctionSpec {
        name: "degree",
        family: Family::Algorithm,
        summary: "Per-node degree. Every edge counts, so parallel edges each count once. For \
                  the number of distinct neighbours, count them: count(DISTINCT dst) over the \
                  edge table grouped by src, or count(*) over hop(g, seeds => [id]), which \
                  reaches each neighbour once. With normalized => true, degree centrality: the \
                  degree over the number of other nodes, a DOUBLE, which parallel edges and \
                  self-loops can take past 1.",
        networkx: Some(
            "G.out_degree() (in: G.in_degree(); both: U.degree() on a simple graph; normalized: \
             nx.out_degree_centrality(G), nx.in_degree_centrality(G), nx.degree_centrality(U))",
        ),
        params: &[
            DIRECTION_ALL,
            param(
                "normalized",
                ParamType::Bool,
                Value::Bool(false),
                "Divide by the number of other nodes (degree centrality); the column is then a \
                 DOUBLE.",
            ),
        ],
        outputs: &[out("degree", ColumnType::UInt32)],
        shape: Shape::PerNode,
        build: |v| Call::Degree {
            direction: v.direction("direction"),
            normalized: v.bool("normalized"),
        },
    },
    FunctionSpec {
        name: "pagerank",
        family: Family::Algorithm,
        summary: "PageRank (pull-based fixpoint); a dangling node spreads its score to all nodes. Scores sum to 1 over every node and isolated nodes count too: with a vertex table more keys give lower scores.",
        networkx: Some(
            "nx.pagerank(G, alpha=damping, max_iter=max_iter, tol=tol / n) (in: \
             nx.pagerank(G.reverse()); both: nx.pagerank(U))",
        ),
        params: &[
            param(
                "damping",
                ParamType::Float,
                Value::Float(0.85),
                "Probability of following an edge.",
            )
            .within(Range::between(0.0, 1.0)),
            param(
                "max_iter",
                ParamType::Count,
                Value::UInt(100),
                "Iteration cap; a run that reaches it before converging says so in a notice.",
            )
            .within(Range::at_least(1.0)),
            param(
                "tol",
                ParamType::Float,
                Value::Float(1e-6),
                "Converged once an iteration changes the scores by less than tol in total (L1). \
                 NetworkX stops at node count × tol instead, looser as the graph grows; for \
                 its default scores pass tol => 1e-6 * <node count>. 0 runs max_iter iterations, \
                 without a notice.",
            )
            .within(Range::at_least(0.0)),
            WEIGHT,
            DTYPE,
            DIRECTION_ALL,
        ],
        outputs: &[out("pagerank", ColumnType::Float64)],
        shape: Shape::PerNode,
        build: |v| Call::PageRank {
            damping: v.float("damping"),
            max_iter: v.count("max_iter"),
            tol: v.float("tol"),
            direction: v.direction("direction"),
        },
    },
    FunctionSpec {
        name: "connected_components",
        family: Family::Algorithm,
        summary: "A component label per node: weak (ignoring direction) or strong.",
        networkx: Some("nx.connected_components(U) (strong: nx.strongly_connected_components(G))"),
        params: &[param(
            "mode",
            ParamType::Choice(&["weak", "strong"]),
            Value::Str("weak"),
            "'weak' ignores edge direction; 'strong' needs a path each way.",
        )],
        outputs: &[out("connected_components", ColumnType::UInt32)],
        shape: Shape::PerNode,
        build: |v| Call::ConnectedComponents {
            strong: v.str("mode") == "strong",
        },
    },
    FunctionSpec {
        name: "triangle_count",
        family: Family::Algorithm,
        summary: "Per-node triangle count, reading edges as undirected.",
        networkx: Some("nx.triangles(U)"),
        params: &[],
        outputs: &[out("triangle_count", ColumnType::UInt64)],
        shape: Shape::PerNode,
        build: |_| Call::TriangleCount,
    },
    FunctionSpec {
        name: "clustering_coefficient",
        family: Family::Algorithm,
        summary: "Local clustering coefficient, derived from the triangle counts. With a \
                  weight, the weighted form (Onnela et al.): each triangle counts by the cube \
                  root of the product of its three edge weights, each over the largest weight, \
                  so a node whose neighbours trade heavily with each other scores higher. A pair \
                  joined by several rows (or one each way) weighs its smallest. mode chooses a \
                  coefficient that respects direction instead.",
        networkx: Some(
            "nx.clustering(U) (weighted: nx.clustering(U, weight=w); mode => 'fagiolo': \
             nx.clustering(G))",
        ),
        params: &[
            WEIGHT,
            DTYPE,
            param(
                "mode",
                ParamType::Choice(CLUSTERING_MODES),
                Value::Str("undirected"),
                "'undirected' ignores direction. 'graphalytics', LDBC Graphalytics' LCC: of the \
                 ordered pairs of a node's neighbours, in or out, the share joined by an edge \
                 from the first to the second. 'fagiolo', NetworkX's on a DiGraph: the directed \
                 triangles through the node over the most its edges could close. The last two \
                 take no weight.",
            ),
        ],
        outputs: &[out("clustering_coefficient", ColumnType::Float64)],
        shape: Shape::PerNode,
        build: |v| Call::ClusteringCoefficient {
            mode: v.str("mode"),
        },
    },
    FunctionSpec {
        name: "betweenness",
        family: Family::Algorithm,
        summary: "Betweenness centrality (Brandes): the pairs of other nodes whose shortest \
                  paths run through the node, a pair split evenly over its shortest paths. \
                  Unnormalized by default. For the paths between two sets of nodes only, use \
                  betweenness_subset().",
        networkx: Some(
            "nx.betweenness_centrality(G, normalized=False, endpoints=False) \
             (in: on G.reverse(), the same exact values; both: \
             nx.betweenness_centrality(U, normalized=False)); normalized and endpoints as \
             NetworkX's",
        ),
        params: &[
            param(
                "sample",
                ParamType::OptionalFloat,
                Value::Null,
                "Estimate from this fraction of the sources; null is exact.",
            )
            .within(Range::above_up_to(0.0, 1.0)),
            SAMPLE_SIZE,
            WEIGHT_AS_DISTANCE,
            SEED,
            DTYPE,
            DIRECTION_ALL,
            NORMALIZED,
            param(
                "endpoints",
                ParamType::Bool,
                Value::Bool(false),
                "Count the two ends of a path as on it, so a node also scores the pairs it is \
                 one of.",
            ),
        ],
        outputs: &[out("betweenness", ColumnType::Float64)],
        shape: Shape::PerNode,
        build: |v| Call::Betweenness {
            sample: v.optional_float("sample"),
            sample_size: v.optional_count("sample_size"),
            seed: v.seed("seed"),
            direction: v.direction("direction"),
            normalized: v.bool("normalized"),
            endpoints: v.bool("endpoints"),
        },
    },
    FunctionSpec {
        name: "closeness",
        family: Family::Algorithm,
        summary: "Closeness centrality: the reachable nodes over the sum of their distances, \
                  scaled by the share of the other nodes reached (Wasserman-Faust), so a node \
                  that reaches few nodes scores low. A node that reaches nothing scores 0, and \
                  every node counts toward the share, isolated ones too: with a vertex table \
                  more keys give lower scores.",
        networkx: Some("nx.closeness_centrality(G.reverse()) (in: on G; both: on U)"),
        params: &[
            WEIGHT_AS_DISTANCE,
            DTYPE,
            DIRECTION_ALL,
            param(
                "wf_improved",
                ParamType::Bool,
                Value::Bool(true),
                "Scale by the share of the other nodes reached; false gives reachable / sum \
                 of distances, under which a node that reaches one neighbour scores 1.",
            ),
            param(
                "sample",
                ParamType::OptionalFloat,
                Value::Null,
                "Estimate from the distances to this fraction of the nodes, for a graph too \
                 large to search from every node; a notice states the error. null is exact.",
            )
            .within(Range::above_up_to(0.0, 1.0)),
            SAMPLE_SIZE,
            SEED,
        ],
        outputs: &[out("closeness", ColumnType::Float64)],
        shape: Shape::PerNode,
        build: |v| Call::Closeness {
            direction: v.direction("direction"),
            wf_improved: v.bool("wf_improved"),
            sample: v.optional_float("sample"),
            sample_size: v.optional_count("sample_size"),
            seed: v.seed("seed"),
        },
    },
    FunctionSpec {
        name: "harmonic",
        family: Family::Algorithm,
        summary: "Harmonic centrality: the sum of 1 / distance over the nodes reached, not \
                  normalised. An unreached node adds nothing, so it needs no correction on a \
                  disconnected graph; a node that reaches nothing scores 0.",
        networkx: Some("nx.harmonic_centrality(G.reverse()) (in: on G; both: on U)"),
        params: &[
            WEIGHT_AS_DISTANCE,
            DIRECTION_ALL,
            param(
                "sample",
                ParamType::OptionalFloat,
                Value::Null,
                "Estimate from the distances to this fraction of the nodes, scaled up to all of \
                 them, for a graph too large to search from every node; a notice states the \
                 error. null is exact.",
            )
            .within(Range::above_up_to(0.0, 1.0)),
            SAMPLE_SIZE,
            SEED,
        ],
        outputs: &[out("harmonic", ColumnType::Float64)],
        shape: Shape::PerNode,
        build: |v| Call::Harmonic {
            direction: v.direction("direction"),
            sample: v.optional_float("sample"),
            sample_size: v.optional_count("sample_size"),
            seed: v.seed("seed"),
        },
    },
    FunctionSpec {
        name: "label_propagation",
        family: Family::Algorithm,
        summary: "Community labels by label propagation: each node takes the label most of its \
                  neighbours hold, reading edges as undirected, until no label changes; a label \
                  is a node's number, and a node with no edge keeps its own. Given labels, the \
                  known labels of some nodes, it says what the network makes of the others: the \
                  column holds those labels, in their own type, NULL for a node no label reaches. \
                  With synchronous => true it is LDBC Graphalytics' CDLP, and a label is a \
                  node's id.",
        networkx: Some(
            "nx.community.label_propagation_communities(U) (weight: \
             nx.community.asyn_lpa_communities(U, weight=...)) (igraph, with labels: \
             U.community_label_propagation(initial=..., fixed=...))",
        ),
        params: &[
            param(
                "max_iter",
                ParamType::Count,
                Value::UInt(100),
                "Sweep cap; labels still changing when it is reached are said in a notice.",
            )
            .within(Range::at_least(1.0)),
            param(
                "weight",
                ParamType::Weight,
                Value::Null,
                "A non-negative weight per edge, a strength: what a neighbour's vote counts. Null \
                 counts each edge once.",
            ),
            SEED,
            param(
                "parallel",
                ParamType::Bool,
                Value::Bool(false),
                "Vote in parallel sub-rounds: faster on many cores, and the same labels on any \
                 thread count, but different labels from the serial default, with no NetworkX \
                 equivalent.",
            ),
            param(
                "fixed",
                ParamType::Bool,
                Value::Bool(true),
                "With labels: whether a node keeps the label it was given (true) or can be \
                 outvoted by its neighbours (false). Not read without labels.",
            ),
            param(
                "synchronous",
                ParamType::Bool,
                Value::Bool(false),
                "Every node takes, all at once, the label most of its neighbours held after the \
                 round before, the smallest id of a tie, for max_iter rounds or until none \
                 changes: LDBC Graphalytics' CDLP. A neighbour joined both ways votes twice. \
                 The column holds node ids. seed and parallel are not read, and labels cannot \
                 be given.",
            ),
        ],
        outputs: &[out("label_propagation", ColumnType::UInt32)],
        shape: Shape::PerNode,
        build: |v| Call::LabelPropagation {
            max_iter: v.count("max_iter"),
            seed: v.seed("seed"),
            parallel: v.bool("parallel"),
            fixed: v.bool("fixed"),
            synchronous: v.bool("synchronous"),
        },
    },
    FunctionSpec {
        name: "louvain",
        family: Family::Algorithm,
        summary: "Community labels by Louvain modularity optimization. A node with no edges is a community of its own: count communities of more than one member with GROUP BY louvain HAVING count(*) > 1. Louvain merges communities level by level; level gives an earlier, finer one. Given initial, it starts from those communities, and each keeps its number.",
        networkx: Some(
            "nx.community.louvain_communities(U) (level => n: \
             list(nx.community.louvain_partitions(U))[n]) (GDS, initial: seedProperty)",
        ),
        params: &[
            WEIGHT,
            param(
                "resolution",
                ParamType::Float,
                Value::Float(1.0),
                "Modularity resolution; larger gives smaller communities.",
            )
            .within(Range::above(0.0)),
            SEED,
            param(
                "parallel",
                ParamType::OptionalBool,
                Value::Null,
                "Move nodes in parallel sub-rounds: faster on many cores, and the same labels \
                 on any thread count, but different communities from the serial run, with no \
                 NetworkX equivalent. NULL, the default, is true for a graph of 10 million \
                 edges or more and false for a smaller one.",
            ),
            param(
                "level",
                ParamType::OptionalCount,
                Value::Null,
                "Which level of the hierarchy: 0 is the first and finest, and each level's \
                 communities are unions of the one before's. NULL is the last. Past the last is \
                 the last too, with a notice that says how many there are.",
            ),
        ],
        outputs: &[out("louvain", ColumnType::UInt32)],
        shape: Shape::PerNode,
        build: |v| Call::Louvain {
            resolution: v.float("resolution"),
            seed: v.seed("seed"),
            parallel: v.opt_bool("parallel"),
            level: v.optional_count("level"),
        },
    },
    FunctionSpec {
        name: "leiden",
        family: Family::Algorithm,
        summary: "Community labels by the Leiden algorithm: Louvain with a refinement phase, so \
                  every community is connected, where Louvain can leave one in pieces, and \
                  modularity is usually higher. Reads edges as undirected. A node with no edges \
                  is a community of its own, and no community spans two connected components. \
                  Score the result with modularity().",
        networkx: Some(
            "nx.community.leiden_communities(U, metric='modularity') (igraph: \
             U.community_leiden(objective_function='modularity'); GDS: gds.leiden)",
        ),
        params: &[
            WEIGHT,
            param(
                "resolution",
                ParamType::Float,
                Value::Float(1.0),
                "Larger gives smaller communities. For objective 'cpm', the edge density a \
                 community must exceed.",
            )
            .within(Range::above(0.0)),
            SEED,
            param(
                "objective",
                ParamType::Choice(&["modularity", "cpm"]),
                Value::Str("modularity"),
                "What to maximize: 'modularity', or 'cpm', the constant Potts model, which \
                 finds small communities however large the graph; it needs a resolution of its \
                 own, such as 0.05.",
            ),
        ],
        outputs: &[out("leiden", ColumnType::UInt32)],
        shape: Shape::PerNode,
        build: |v| Call::Leiden {
            resolution: v.float("resolution"),
            seed: v.seed("seed"),
            cpm: v.str("objective") == "cpm",
        },
    },
    FunctionSpec {
        name: "articulation_points",
        family: Family::Algorithm,
        summary: "Whether removing the node splits its connected component (a cut vertex), \
                  reading edges as undirected; with pieces, how many parts the component falls \
                  into without it (0 for a node with no edge, 1 if nothing is cut off), and \
                  stranded, how many of its other nodes are left outside the largest part. A \
                  node on a component of its own cuts nothing from the others.",
        networkx: Some(
            "nx.articulation_points(U) (pieces: how many of nx.biconnected_components(U) hold \
             the node)",
        ),
        params: &[],
        outputs: &[
            out("articulation_point", ColumnType::Boolean),
            out("pieces", ColumnType::UInt32),
            out("stranded", ColumnType::UInt32),
        ],
        shape: Shape::PerNode,
        build: |_| Call::ArticulationPoints,
    },
    FunctionSpec {
        name: "bridges",
        family: Family::Algorithm,
        summary: "The edges whose removal splits a connected component, reading edges as \
                  undirected: one (src, dst, edge) row per bridge, edge the row in the edge \
                  table of the first edge joining its two nodes, src and dst that row's, rows \
                  ordered by edge. A row each way between two nodes is one edge; two rows the \
                  same way are two edges, so neither is a bridge. A self-loop never is.",
        networkx: Some(
            "nx.bridges(U) with no repeated row (with them: \
             nx.bridges(nx.MultiDiGraph(rows).to_undirected()))",
        ),
        params: &[],
        outputs: &EDGE_KEYS,
        shape: Shape::PerEdge,
        build: |_| Call::Bridges,
    },
    FunctionSpec {
        name: "biconnected_components",
        family: Family::Algorithm,
        summary: "The biconnected component (block) of each edge, reading edges as undirected: \
                  the largest parts of the graph that no single node's removal splits. Two \
                  edges are in one block when a cycle that repeats no node runs through both; a \
                  bridge is a block of its own. One (src, dst, edge, component) row per edge, \
                  ordered by edge. component numbers the blocks from 0 in the order of their \
                  first rows. All the rows between two nodes, either way, are in one block, and \
                  a self-loop is in none: NULL. Edges are in one block each, nodes can be in \
                  several: an articulation point is in one for each of its pieces. For the nodes \
                  of the blocks, SELECT component, src AS id FROM ... UNION SELECT component, \
                  dst FROM ....",
        networkx: Some(
            "nx.biconnected_component_edges(U) (which edges share a component; a self-loop is \
             NULL)",
        ),
        params: &[],
        outputs: &[
            EDGE_KEYS[0],
            EDGE_KEYS[1],
            EDGE_KEYS[2],
            OutputSpec {
                name: "component",
                ty: ColumnType::UInt32,
                nullable: true,
            },
        ],
        shape: Shape::PerEdge,
        build: |_| Call::BiconnectedComponents,
    },
    FunctionSpec {
        name: "edge_betweenness",
        family: Family::Algorithm,
        summary: "Edge betweenness centrality (Brandes): for each edge, the pairs of \
                  nodes whose shortest paths run along it, a pair split evenly over its shortest \
                  paths. Unnormalized by default; for the paths between two sets of nodes only, \
                  use edge_betweenness_subset(). One (src, dst, edge, edge_betweenness) row per edge, ordered by edge. \
                  Every row is its own edge, so parallel rows share a pair; a self-loop scores \
                  0. With direction 'both', one row per pair of nodes joined either way, edge \
                  the first row joining them, as bridges names it.",
        networkx: Some(
            "nx.edge_betweenness_centrality(G, normalized=False) with no repeated row (in: on \
             G.reverse(), the same exact values; both: \
             nx.edge_betweenness_centrality(U, normalized=False)); normalized as NetworkX's",
        ),
        params: &[
            param(
                "sample",
                ParamType::OptionalFloat,
                Value::Null,
                "Estimate from this fraction of the sources; null is exact.",
            )
            .within(Range::above_up_to(0.0, 1.0)),
            SAMPLE_SIZE,
            WEIGHT_AS_DISTANCE,
            SEED,
            DIRECTION_ALL,
            NORMALIZED,
        ],
        outputs: &[
            EDGE_KEYS[0],
            EDGE_KEYS[1],
            EDGE_KEYS[2],
            out("edge_betweenness", ColumnType::Float64),
        ],
        shape: Shape::PerEdge,
        build: |v| Call::EdgeBetweenness {
            sample: v.optional_float("sample"),
            sample_size: v.optional_count("sample_size"),
            seed: v.seed("seed"),
            direction: v.direction("direction"),
            normalized: v.bool("normalized"),
        },
    },
    FunctionSpec {
        name: "spanning_tree",
        family: Family::Algorithm,
        summary: "The minimum spanning tree: the edges of least total weight that keep every \
                  connected component connected, reading edges as undirected; with objective \
                  'max', the maximum spanning tree, of greatest total weight. One (src, dst, \
                  edge, weight) row per edge chosen, ordered by edge. A graph in several \
                  components gets a tree for each (a spanning forest): as many edges as nodes \
                  less components. Ties go to the first row in the edge table; without a weight \
                  every edge weighs 1, so the tree is the first the table's order gives. Of \
                  parallel edges only the lightest can be chosen (max: the heaviest), and a \
                  self-loop never is.",
        networkx: Some(
            "nx.minimum_spanning_edges(nx.MultiGraph(rows), weight=w) (max: \
             nx.maximum_spanning_edges); the same total weight, and the same edges where no \
             two weights tie",
        ),
        params: &[
            param(
                "weight",
                ParamType::Weight,
                Value::Null,
                "A non-negative weight per edge: what the tree adds up, a cost to keep low or, \
                 with objective 'max', a strength to keep high; null is 1 per edge.",
            ),
            param(
                "objective",
                ParamType::Choice(&["min", "max"]),
                Value::Str("min"),
                "'min' (the least total weight) or 'max' (the greatest).",
            ),
        ],
        outputs: &[
            EDGE_KEYS[0],
            EDGE_KEYS[1],
            EDGE_KEYS[2],
            out("weight", ColumnType::Float64),
        ],
        shape: Shape::PerEdge,
        build: |v| Call::SpanningTree {
            maximum: v.str("objective") == "max",
        },
    },
    FunctionSpec {
        name: "core_number",
        family: Family::Algorithm,
        summary: "The largest k such that the node is in the k-core, the largest subgraph in \
                  which every node has k neighbours or more; reading edges as undirected, each \
                  neighbour counted once (unlike degree) and self-loops ignored. A node with no \
                  edge is 0.",
        networkx: Some("nx.core_number(U) with self-loops removed"),
        params: &[],
        outputs: &[out("core_number", ColumnType::UInt32)],
        shape: Shape::PerNode,
        build: |_| Call::CoreNumber,
    },
    FunctionSpec {
        name: "edge_support",
        family: Family::Algorithm,
        summary: "The number of triangles each edge is in, the common neighbours of its two \
                  ends, reading edges as undirected: one (src, dst, edge, support) row per pair \
                  of nodes joined either way, edge the first row joining them, src and dst that \
                  row's, as bridges names it, rows ordered by edge. Parallel rows are one edge, \
                  and a self-loop has no row. An edge in no triangle has support 0: a tie \
                  between two people with no friend in common. For the edges that hold together \
                  in dense groups, use truss_number().",
        networkx: Some("len(set(U[u]) & set(U[v])) for each edge (u, v), with self-loops removed"),
        params: &[],
        outputs: &[
            EDGE_KEYS[0],
            EDGE_KEYS[1],
            EDGE_KEYS[2],
            out("support", ColumnType::UInt32),
        ],
        shape: Shape::PerEdge,
        build: |_| Call::EdgeSupport,
    },
    FunctionSpec {
        name: "truss_number",
        family: Family::Algorithm,
        summary: "The largest k such that the edge is in the k-truss, the largest subgraph in \
                  which every edge is in k - 2 triangles or more, reading edges as undirected: \
                  one (src, dst, edge, truss_number) row per pair of nodes joined either way, \
                  as edge_support gives them. WHERE truss_number >= k is the k-truss, as \
                  core_number >= k is the k-core; a k-truss is inside the (k - 1)-core and is \
                  a tighter group, as its ties are backed by common neighbours. An edge in no \
                  triangle is 2.",
        networkx: Some("the largest k with the edge in nx.k_truss(U, k), self-loops removed"),
        params: &[],
        outputs: &[
            EDGE_KEYS[0],
            EDGE_KEYS[1],
            EDGE_KEYS[2],
            out("truss_number", ColumnType::UInt32),
        ],
        shape: Shape::PerEdge,
        build: |_| Call::TrussNumber,
    },
    FunctionSpec {
        name: "local_bridges",
        family: Family::Algorithm,
        summary: "The edges whose two ends have no common neighbour, reading edges as \
                  undirected, each with its span: the edges on a shortest path between its ends \
                  without it, at least 3. One (src, dst, edge, span) row per such edge, named \
                  and ordered as edge_support names it. The larger the span, the farther apart \
                  the two sides are without this tie. span is NULL where no other path is left: \
                  the edge is the only tie between two parts (parallel rows count as one edge, \
                  where bridges() counts two). Each edge takes a search from both its ends, so \
                  on a large graph with few triangles it is slow; edge_support() = 0 finds the \
                  edges without their spans.",
        networkx: Some("nx.local_bridges(U, with_span=True), its inf NULL"),
        params: &[],
        outputs: &[
            EDGE_KEYS[0],
            EDGE_KEYS[1],
            EDGE_KEYS[2],
            OutputSpec {
                name: "span",
                ty: ColumnType::UInt32,
                nullable: true,
            },
        ],
        shape: Shape::PerEdge,
        build: |_| Call::LocalBridges,
    },
    FunctionSpec {
        name: "strength",
        family: Family::Algorithm,
        summary: "Per-node strength, the weighted degree: the total weight of the node's edge \
                  rows in the direction (both: out and in, a self-loop twice, as degree counts \
                  it). Without a weight every row weighs 1, so it is degree as a number. On a \
                  route network with passengers as the weight, it is each airport's passengers.",
        networkx: Some(
            "G.out_degree(weight=w) (in: G.in_degree(weight=w); both: G.degree(weight=w)) with \
             no repeated row",
        ),
        params: &[WEIGHT, DTYPE, DIRECTION_ALL],
        outputs: &[out("strength", ColumnType::Float64)],
        shape: Shape::PerNode,
        build: |v| Call::Strength {
            direction: v.direction("direction"),
        },
    },
    FunctionSpec {
        name: "eigenvector",
        family: Family::Algorithm,
        summary: "Eigenvector centrality: a node is central when central nodes link to it. Each \
                  round a node sums its in-neighbours' scores (times the edge weight), plus its \
                  own, and the scores are scaled to unit length (L2), from the uniform vector: \
                  NetworkX's power iteration. On a directed graph that is not strongly connected \
                  most scores tend to 0; use direction => 'both' for the undirected view. Stops \
                  as pagerank does: once a round changes the scores by less than tol in total \
                  (L1), with a notice if max_iter comes first.",
        networkx: Some(
            "nx.eigenvector_centrality(G, max_iter=max_iter, tol=tol / n, weight=w) (in: on \
             G.reverse(); both: on U)",
        ),
        params: &[
            param(
                "max_iter",
                ParamType::Count,
                Value::UInt(1000),
                "Round cap; a run that reaches it before converging says so in a notice.",
            )
            .within(Range::at_least(1.0)),
            param(
                "tol",
                ParamType::Float,
                Value::Float(1e-6),
                "Converged once a round changes the scores by less than tol in total (L1). \
                 NetworkX's stop is node count × tol. 0 runs max_iter rounds, without a notice.",
            )
            .within(Range::at_least(0.0)),
            WEIGHT,
            DTYPE,
            DIRECTION_ALL,
        ],
        outputs: &[out("eigenvector", ColumnType::Float64)],
        shape: Shape::PerNode,
        build: |v| Call::Eigenvector {
            max_iter: v.count("max_iter"),
            tol: v.float("tol"),
            direction: v.direction("direction"),
        },
    },
    FunctionSpec {
        name: "katz",
        family: Family::Algorithm,
        summary: "Katz centrality: every walk into a node counts, a walk of k edges weighted \
                  alpha^k, plus 1 for the node itself; scaled to unit length (L2). Unlike \
                  eigenvector it gives every node a score on any graph. Converges only when alpha \
                  is below 1 / the largest eigenvalue of the adjacency; above it the scores grow \
                  every round, and the call stops early with a notice. Directions and the stop as \
                  eigenvector's.",
        networkx: Some(
            "nx.katz_centrality(G, alpha=alpha, beta=1, max_iter=max_iter, tol=tol / n, \
             weight=w) (in: on G.reverse(); both: on U)",
        ),
        params: &[
            param(
                "alpha",
                ParamType::Float,
                Value::Float(0.1),
                "Attenuation per step of a walk; below 1 / the largest eigenvalue.",
            )
            .within(Range::above(0.0)),
            param(
                "max_iter",
                ParamType::Count,
                Value::UInt(1000),
                "Round cap; a run that reaches it before converging says so in a notice.",
            )
            .within(Range::at_least(1.0)),
            param(
                "tol",
                ParamType::Float,
                Value::Float(1e-6),
                "Converged once a round changes the (unscaled) scores by less than tol in total \
                 (L1). NetworkX's stop is node count × tol. 0 runs max_iter rounds, without a \
                 notice.",
            )
            .within(Range::at_least(0.0)),
            WEIGHT,
            DTYPE,
            DIRECTION_ALL,
        ],
        outputs: &[out("katz", ColumnType::Float64)],
        shape: Shape::PerNode,
        build: |v| Call::Katz {
            alpha: v.float("alpha"),
            max_iter: v.count("max_iter"),
            tol: v.float("tol"),
            direction: v.direction("direction"),
        },
    },
    FunctionSpec {
        name: "fiedler",
        family: Family::Algorithm,
        summary: "The Fiedler vector: the unit eigenvector of the graph Laplacian's \
                  second-smallest eigenvalue, the graph's algebraic connectivity. Nodes that \
                  are near each other get near values, and the sign (fiedler > 0) splits the \
                  graph in two parts with few edges between them: spectral bisection. Reads \
                  edges as undirected; the rows between two nodes, either way, add up, and \
                  self-loops do not count. The first node, in the graph's node order, whose \
                  value is not small is positive. A graph in several connected components has a vector for each, \
                  with a notice, and a node alone has NULL. Where the second eigenvalue is \
                  repeated (a cycle, a square grid, a complete graph) the vector is one of \
                  many. The solver and its stop are algebraic_connectivity's.",
        networkx: Some(
            "nx.fiedler_vector(nx.MultiGraph(rows), weight=w), up to its sign, on a connected graph; \
             nx.spectral_bisection(..., weight=w) is fiedler > 0, and \
             nx.spectral_ordering(..., weight=w) is ORDER BY fiedler",
        ),
        params: &[WEIGHT, SPECTRAL_MAX_ITER, SPECTRAL_TOL, SEED],
        outputs: &[OutputSpec {
            name: "fiedler",
            ty: ColumnType::Float64,
            nullable: true,
        }],
        shape: Shape::PerNode,
        build: |v| Call::Fiedler {
            max_iter: v.count("max_iter"),
            tol: v.float("tol"),
            seed: v.seed("seed"),
        },
    },
    FunctionSpec {
        name: "robustness",
        family: Family::Algorithm,
        summary: "The attack curve: nodes are removed one at a time, and after each removal the \
                  largest connected piece left is measured, reading edges as undirected. removed \
                  is the node's place in the order (from 1), largest_component the size of the \
                  largest piece once it and every node before it are gone. Orders: 'degree' \
                  (most neighbours first, counted once), 'adaptive' (counted again after each \
                  removal) and 'random' (failures, by seed); ties go to the node first in the \
                  graph. avg(largest_component) / count(*) is the robustness index R.",
        networkx: None,
        params: &[
            param(
                "order",
                ParamType::Choice(&["degree", "adaptive", "random"]),
                Value::Str("degree"),
                "'degree' (highest first, degrees of the whole graph), 'adaptive' (degrees \
                 counted again on what is left after each removal) or 'random'.",
            ),
            SEED,
        ],
        outputs: &[
            out("removed", ColumnType::UInt32),
            out("largest_component", ColumnType::UInt32),
        ],
        shape: Shape::PerNode,
        build: |v| Call::Robustness {
            order: v.str("order"),
            seed: v.seed("seed"),
        },
    },
    FunctionSpec {
        name: "hits",
        family: Family::Algorithm,
        summary: "HITS hubs and authorities: a good authority is linked to by good hubs, and a \
                  good hub links to good authorities. Each round a node's authority sums the hub \
                  scores of the nodes linking to it, and its hub score the authorities it links \
                  to (each times the edge weight); hub scores are scaled to a maximum of 1. \
                  Edges are read as stored: on a route network a hub sends traffic out, an \
                  authority takes it in. Both columns sum to 1 (all 0 with no edge). Stops once \
                  a round changes the hub scores by less than tol in total (L1), with a notice \
                  if max_iter comes first.",
        networkx: Some("nx.hits(G, max_iter=max_iter, tol=tol) with weight attribute w"),
        params: &[
            param(
                "max_iter",
                ParamType::Count,
                Value::UInt(100),
                "Round cap; a run that reaches it before converging says so in a notice.",
            )
            .within(Range::at_least(1.0)),
            param(
                "tol",
                ParamType::Float,
                Value::Float(1e-8),
                "Converged once a round changes the hub scores by less than tol in total (L1), \
                 as NetworkX's hits stops. 0 runs max_iter rounds, without a notice.",
            )
            .within(Range::at_least(0.0)),
            WEIGHT,
        ],
        outputs: &[
            out("hub", ColumnType::Float64),
            out("authority", ColumnType::Float64),
        ],
        shape: Shape::PerNode,
        build: |v| Call::Hits {
            max_iter: v.count("max_iter"),
            tol: v.float("tol"),
        },
    },
    FunctionSpec {
        name: "avg_neighbor_degree",
        family: Family::Algorithm,
        summary: "The mean degree of a node's neighbours, in the direction: 'out' averages the \
                  out-degrees of the nodes it links to, 'in' the in-degrees of the nodes linking \
                  to it, 'both' the degrees in the undirected view. A neighbour counts once per \
                  edge row. With a weight, each neighbour's degree counts by the row's weight, \
                  over the node's strength (Barrat's weighted average nearest-neighbour degree): \
                  whether a small airport's passengers fly to hubs. 0 for a node with no \
                  neighbour.",
        networkx: Some(
            "nx.average_neighbor_degree(G, source='out', target='out', weight=w) (in: \
             source='in', target='in'; both: on U)",
        ),
        params: &[WEIGHT, DTYPE, DIRECTION_ALL],
        outputs: &[out("avg_neighbor_degree", ColumnType::Float64)],
        shape: Shape::PerNode,
        build: |v| Call::AvgNeighborDegree {
            direction: v.direction("direction"),
        },
    },
    FunctionSpec {
        name: "eccentricity",
        family: Family::Algorithm,
        summary: "The most edges on a shortest path from a node to any node it reaches, in the \
                  direction ('both' ignores it): how far the node is from the farthest part \
                  of the network it can get to. A node that reaches nothing has 0. The largest \
                  is the diameter; the smallest, over nodes that reach something, the radius, \
                  and the nodes that have it are the centre. Unweighted, one breadth-first \
                  search per node.",
        networkx: Some(
            "nx.eccentricity(G) on a strongly connected graph (both: nx.eccentricity(U) on a \
             connected one); elsewhere NetworkX raises, and this is igraph's \
             g.eccentricity(mode=...)",
        ),
        params: &[DIRECTION_ALL],
        outputs: &[out("eccentricity", ColumnType::UInt32)],
        shape: Shape::PerNode,
        build: |v| Call::Eccentricity {
            direction: v.direction("direction"),
        },
    },
    FunctionSpec {
        name: "node_reciprocity",
        family: Family::Algorithm,
        summary: "The share of a node's edges, in and out, that are reciprocated: twice the \
                  neighbours it is linked with both ways, over its in-degree plus its \
                  out-degree. 1 when every node it links to links back and no other does. NULL \
                  for a node with no edge. Parallel rows are one edge, and self-loops are left \
                  out. For the whole graph in one number, use reciprocity().",
        networkx: Some("nx.reciprocity(G, G.nodes) without self-loops"),
        params: &[],
        outputs: &[OutputSpec {
            name: "node_reciprocity",
            ty: ColumnType::Float64,
            nullable: true,
        }],
        shape: Shape::PerNode,
        build: |_| Call::NodeReciprocity,
    },
    FunctionSpec {
        name: "directed_triangles",
        family: Family::Algorithm,
        summary: "The directed triangles each node is in: cycles counts the 3-cycles (a to b to \
                  c and back to a), feed_forward the transitive ones (a to b to c, and a to c \
                  directly). A triangle is a set of three edges, one between each two of three \
                  nodes, so two nodes linked both ways make two of every triangle they close: \
                  three nodes all linked both ways are in 2 cycles and 6 feed-forward \
                  triangles. Each counts once at each of its three nodes, so sum / 3 is the \
                  number in the graph. Parallel rows are one edge, and self-loops are left out. \
                  triangle_count() ignores direction.",
        networkx: Some(
            "cycles: the 3-node cycles of nx.simple_cycles(G, length_bound=3) at each node",
        ),
        params: &[],
        outputs: &[
            out("cycles", ColumnType::UInt64),
            out("feed_forward", ColumnType::UInt64),
        ],
        shape: Shape::PerNode,
        build: |_| Call::DirectedTriangles,
    },
    FunctionSpec {
        name: "trophic_level",
        family: Family::Algorithm,
        summary: "Where a node sits in a hierarchy, which need not be free of cycles: 1 for a \
                  node with no incoming edge, and otherwise 1 more than the mean level of the \
                  nodes that point at it, each counted by the edge's weight. Without cycles or \
                  shortcuts it is the node's layer. NULL, with a notice, where there is no such \
                  number: on a cycle that no path enters from a node with no incoming edge, and \
                  on every node after one. Every row is an edge, so parallel rows count each \
                  time; a self-loop is an incoming edge too, which raises the node's level, and \
                  leaves it without one if it has no other; an edge of weight 0 is none.",
        networkx: Some(
            "nx.trophic_levels(G, weight=w), an edge weighing its rows' total; where that \
             raises, some levels are NULL",
        ),
        params: &[WEIGHT, TROPHIC_MAX_ITER, TROPHIC_TOL],
        outputs: &[OutputSpec {
            name: "trophic_level",
            ty: ColumnType::Float64,
            nullable: true,
        }],
        shape: Shape::PerNode,
        build: |v| Call::TrophicLevel {
            max_iter: v.count("max_iter"),
            tol: v.float("tol"),
        },
    },
    FunctionSpec {
        name: "reaching_centrality",
        family: Family::Algorithm,
        summary: "The share of the other nodes that a node reaches along edges ('in': that reach \
                  it), at any distance: 1 for one that reaches them all, 0 for one that reaches \
                  none. Every node counts, isolated ones too; self-loops and parallel edges \
                  change nothing. Unweighted. Quick where one strongly connected group holds \
                  much of the graph; on a large graph with few cycles (citations) the exact \
                  count grows with the square of its size, so there the default is an estimate, \
                  with a notice.",
        networkx: Some("nx.local_reaching_centrality(G, v) at each node v (in: on G.reverse())"),
        params: &[REACHING_SAMPLE, REACHING_DIRECTION],
        outputs: &[out("reaching_centrality", ColumnType::Float64)],
        shape: Shape::PerNode,
        build: |v| Call::ReachingCentrality {
            direction: v.direction("direction"),
            sample: v.optional_float("sample"),
        },
    },
    FunctionSpec {
        name: "constraint",
        family: Family::Algorithm,
        summary: "Burt's constraint: how far a node's ties all lead back to one group. Low for a \
                  broker, whose neighbours are not tied to each other; high for a node with few \
                  neighbours, or whose neighbours are tied together. Each neighbour v adds (p_v \
                  + the sum over their common neighbours q of p_q * q's share with v) squared, \
                  p_v being the share of the node's ties that is with v. The tie between two \
                  nodes is the rows each way added up: with a weight, their total weight; \
                  without one, 1 for a pair joined one way and 2 for one joined both ways, \
                  parallel rows counting once. Self-loops are left out. NULL for a node with no \
                  tie.",
        networkx: Some(
            "nx.constraint(G, weight=w) without self-loops, each edge weighing its rows' total; \
             its nan is NULL",
        ),
        params: &[WEIGHT],
        outputs: &[OutputSpec {
            name: "constraint",
            ty: ColumnType::Float64,
            nullable: true,
        }],
        shape: Shape::PerNode,
        build: |_| Call::Constraint,
    },
    FunctionSpec {
        name: "effective_size",
        family: Family::Algorithm,
        summary: "Burt's effective size of a node's network: its number of neighbours, less how \
                  redundant they are, being tied to each other. With all ties equal it is n - \
                  2t / n, for n neighbours with t ties between them: n for a broker between \
                  strangers, 1 in a clique. efficiency is effective_size over n, the share of \
                  the node's ties that are not redundant. Ties are weighed as constraint() \
                  weighs them, and self-loops are left out. Both columns are NULL for a node \
                  with no tie. For the whole graph's global efficiency, a different measure, use \
                  efficiency().",
        networkx: Some(
            "nx.effective_size(G, nodes=G, weight=w) without self-loops, each edge weighing its \
             rows' total; its nan is NULL",
        ),
        params: &[WEIGHT],
        outputs: &[
            OutputSpec {
                name: "effective_size",
                ty: ColumnType::Float64,
                nullable: true,
            },
            OutputSpec {
                name: "efficiency",
                ty: ColumnType::Float64,
                nullable: true,
            },
        ],
        shape: Shape::PerNode,
        build: |_| Call::EffectiveSize,
    },
    FunctionSpec {
        name: "local_efficiency",
        family: Family::Algorithm,
        summary: "How well a node's neighbours reach each other without it, reading edges as \
                  undirected: the mean of 1 / distance over the pairs of its neighbours, along \
                  paths through its neighbours only, a pair with no such path counting 0. 1 \
                  when they are all tied to each other, 0 when none are, and 0 for a node of \
                  fewer than two neighbours. At least clustering_coefficient(), which counts \
                  only the pairs at distance 1. avg() of it is the graph's local efficiency. \
                  Each node takes a search from every neighbour over the edges between them, so \
                  a graph with hubs of many thousand neighbours is slow.",
        networkx: Some(
            "nx.global_efficiency(U.subgraph(U[v])) at each node v; avg() is \
             nx.local_efficiency(U)",
        ),
        params: &[],
        outputs: &[out("local_efficiency", ColumnType::Float64)],
        shape: Shape::PerNode,
        build: |_| Call::LocalEfficiency,
    },
    FunctionSpec {
        name: "coloring",
        family: Family::Algorithm,
        summary: "A graph colouring: a color per node, numbered from 0, such that no edge joins \
                  two nodes of the same color, reading edges as undirected. Exams that share a \
                  student get different time slots, tasks that clash different workers. \
                  max(color) + 1 is the number of colors used, not always the fewest possible, \
                  which is hard to find. Greedy: the nodes are taken in the strategy's order, \
                  and each gets the smallest color no neighbour has yet. Parallel rows are one \
                  edge and self-loops are ignored; a node with no edge has color 0.",
        networkx: Some(
            "nx.greedy_color(U, strategy=strategy) with self-loops removed ('dsatur': \
             'saturation_largest_first'; 'smallest_last' may break ties otherwise) (igraph: \
             vertex_coloring_greedy; GDS: gds.k1coloring)",
        ),
        params: &[param(
            "strategy",
            ParamType::Choice(&["largest_first", "smallest_last", "dsatur"]),
            Value::Str("largest_first"),
            "'largest_first' (most neighbours first), 'smallest_last' (the last node is one with \
             the fewest neighbours, the one before it has the fewest among the rest, and so on; \
             at most the largest core_number + 1 colors) or 'dsatur' (next, the node with the \
             most distinct colors around it, then the most neighbours; often the fewest colors, \
             and 2 on a bipartite graph). Ties go to the node first in the graph.",
        )],
        // A label, not a quantity: a color is no more than another.
        outputs: &[out("color", ColumnType::UInt32)],
        shape: Shape::PerNode,
        build: |v| Call::Coloring {
            strategy: v.str("strategy"),
        },
    },
    FunctionSpec {
        name: "independent_set",
        family: Family::Algorithm,
        summary: "A maximal independent set: true for nodes no two of which share an edge, \
                  chosen so that no other node could be added, reading edges as undirected. \
                  Which jobs can run at once? Nodes are taken fewest neighbours first, ties by \
                  node order, or with a seed in a random order, and each joins unless a \
                  neighbour has. It is not always the largest such set, which is hard to find. \
                  The nodes left out are a vertex cover: every edge has an end among them. \
                  Parallel rows are one edge and self-loops are ignored; a node with no edge is \
                  in the set.",
        networkx: Some(
            "nx.maximal_independent_set(U, seed=seed), another such set (igraph: \
             maximal_independent_vertex_sets, all of them)",
        ),
        params: &[param(
            "seed",
            ParamType::Seed,
            Value::Null,
            "Take the nodes in a random order drawn from this seed; null takes those with the \
             fewest neighbours first, which tends to give a larger set.",
        )],
        outputs: &[out("independent_set", ColumnType::Boolean)],
        shape: Shape::PerNode,
        build: |v| Call::IndependentSet {
            seed: v.seed("seed"),
        },
    },
    FunctionSpec {
        name: "fastrp",
        family: Family::Algorithm,
        summary: "Node embeddings by fast random projection (FastRP, Chen et al. 2019; the \
                  algorithm of Neo4j GDS's gds.fastRP): a vector of `dimensions` floats per \
                  node, close in cosine similarity for nodes with similar neighbourhoods. Each \
                  node starts from a sparse random vector, and each iteration replaces it with \
                  the average of its neighbours'; the embedding is the weighted sum of the \
                  iterations, each scaled to length 1. A node with no neighbour in `direction` \
                  gets zeros. Compare embeddings of one call only: another seed or graph gives \
                  other axes.",
        networkx: None,
        params: &[
            param(
                "dimensions",
                ParamType::Count,
                Value::UInt(128),
                "The length of each embedding. More keep the graph's structure more exactly, \
                 and take proportionally more time and memory.",
            )
            .within(Range::between(1.0, 4096.0)),
            param(
                "iteration_weights",
                ParamType::NumberList,
                Value::List(NumberList::new(&[0.0, 1.0, 1.0])),
                "One weight per iteration, 1 to 16 of them: the first is that of the average \
                 over neighbours, the second over neighbours' neighbours, and so on; the list's \
                 length is the number of iterations.",
            ),
            param(
                "normalization_strength",
                ParamType::Float,
                Value::Float(0.0),
                "Scales each node's random vector by its degree to this power: below 0, \
                 high-degree neighbours count for less, above 0 for more.",
            )
            .within(Range::between(-5.0, 5.0)),
            WEIGHT,
            param(
                "direction",
                ParamType::Direction(ALL_DIRECTIONS),
                Value::Str("both"),
                "Average over out-neighbours, in-neighbours, or both (the undirected view).",
            ),
            SEED,
        ],
        outputs: &[out("embedding", ColumnType::Vector(128))],
        shape: Shape::PerNode,
        build: |v| Call::FastRp {
            dimensions: v.count("dimensions"),
            iteration_weights: v.list("iteration_weights"),
            normalization_strength: v.float("normalization_strength"),
            direction: v.direction("direction"),
            seed: v.seed("seed"),
        },
    },
    FunctionSpec {
        name: "layout_fa2",
        family: Family::Layout,
        summary: "ForceAtlas2 force-directed layout, coarse to fine by default: a coarsened graph \
                  first, then each finer level from its shape, in far fewer iterations of the \
                  graph itself. Positions are the same bits on any thread count.",
        networkx: None,
        params: &[
            param(
                "multilevel",
                ParamType::Bool,
                Value::Bool(true),
                "Lay out coarse to fine; false runs flat ForceAtlas2.",
            ),
            param(
                "iterations",
                ParamType::OptionalCount,
                Value::Null,
                "Flat: iterations to run (null is 300). Coarse to fine: iterations of the \
                 graph itself, coarser levels more (null schedules them by the graph's size).",
            ),
            param(
                "k",
                ParamType::Float,
                Value::Float(1.0),
                "Repulsion strength; scales the drawing rather than changing its shape.",
            )
            .within(Range::above(0.0)),
            param(
                "gravity",
                ParamType::Float,
                Value::Float(1.0),
                "Pull toward the origin, which keeps components in one picture.",
            )
            .within(Range::at_least(0.0)),
            param(
                "strong_gravity",
                ParamType::Bool,
                Value::Bool(false),
                "Gravity grows with distance, pulling a sprawling periphery in.",
            ),
            param(
                "lin_log",
                ParamType::Bool,
                Value::Bool(false),
                "LinLog attraction, ln(1 + d), for more distinct clusters; the same on one \
                 machine, not bit-identical across platforms.",
            ),
            param(
                "theta",
                ParamType::OptionalFloat,
                Value::Null,
                "Barnes-Hut opening angle, smaller more exact and slower; null is 1.0 coarse \
                 to fine, 0.5 flat.",
            )
            .within(Range::at_least(0.0)),
            param(
                "jitter_tolerance",
                ParamType::Float,
                Value::Float(1.0),
                "Swinging tolerated before the step size is cut; larger converges faster and \
                 shakes more.",
            )
            .within(Range::above(0.0)),
            param(
                "compact",
                ParamType::Bool,
                Value::Bool(false),
                "Draw in what lies far out, as the graph view's live drawing does: every node \
                 keeps its direction from the middle. A graph of under 200 nodes stays as it is.",
            ),
            SEED,
        ],
        outputs: XY,
        shape: Shape::PerNode,
        build: |v| Call::LayoutFa2 {
            multilevel: v.bool("multilevel"),
            iterations: v.optional_count("iterations"),
            k: v.float("k"),
            gravity: v.float("gravity"),
            strong_gravity: v.bool("strong_gravity"),
            lin_log: v.bool("lin_log"),
            theta: v.optional_float("theta"),
            jitter_tolerance: v.float("jitter_tolerance"),
            compact: v.bool("compact"),
            seed: v.seed("seed"),
        },
    },
    FunctionSpec {
        name: "layout_fr",
        family: Family::Layout,
        summary: "Fruchterman-Reingold force-directed layout.",
        networkx: None,
        params: &[
            param(
                "iterations",
                ParamType::Count,
                Value::UInt(300),
                "Simulation steps.",
            ),
            LAYOUT_K,
            param(
                "gravity",
                ParamType::Float,
                Value::Float(0.02),
                "Pull toward the origin, which keeps components together.",
            )
            .within(Range::at_least(0.0)),
            SEED,
        ],
        outputs: XY,
        shape: Shape::PerNode,
        build: |v| Call::LayoutFr {
            iterations: v.count("iterations"),
            k: v.float("k"),
            gravity: v.float("gravity"),
            seed: v.seed("seed"),
        },
    },
    FunctionSpec {
        name: "neighbors_agg",
        family: Family::Aggregation,
        summary: "A node attribute aggregated over each node's neighbours.",
        networkx: None,
        params: &[
            DIRECTION_ALL,
            param(
                "attribute",
                ParamType::Attribute,
                Value::Null,
                "The node attribute to aggregate.",
            ),
            param(
                "agg",
                ParamType::Choice(AGGS),
                Value::Str("mean"),
                "The aggregation; mean/sum/min/max need a numeric attribute.",
            ),
            DTYPE,
        ],
        outputs: &[OutputSpec {
            name: "neighbors_agg",
            ty: ColumnType::Float64,
            nullable: true,
        }],
        shape: Shape::PerNode,
        build: |v| Call::NeighborAgg {
            direction: v.direction("direction"),
            agg: match v.str("agg") {
                "sum" => AggKind::Sum,
                "min" => AggKind::Min,
                "max" => AggKind::Max,
                "count" => AggKind::Count,
                "n_unique" => AggKind::NUnique,
                _ => AggKind::Mean,
            },
        },
    },
    FunctionSpec {
        name: "density",
        family: Family::Statistic,
        summary: "Edges present over edges possible.",
        networkx: Some("nx.density(G) on a simple graph (both: nx.density(U))"),
        params: &[DIRECTION_ALL],
        outputs: &[out("density", ColumnType::Float64)],
        shape: Shape::OneRow,
        build: |v| Call::Density {
            direction: v.direction("direction"),
        },
    },
    FunctionSpec {
        name: "avg_path_length",
        family: Family::Statistic,
        summary: "Mean shortest-path length over reachable ordered pairs.",
        networkx: Some("nx.average_shortest_path_length(U) on a connected graph (both)"),
        params: &[
            param(
                "sample",
                ParamType::OptionalFloat,
                Value::Null,
                "Estimate from this fraction of the sources; null is exact.",
            )
            .within(Range::above_up_to(0.0, 1.0)),
            DIRECTION_ALL,
        ],
        outputs: &[out("avg_path_length", ColumnType::Float64)],
        shape: Shape::OneRow,
        build: |v| Call::AvgPathLength {
            sample: v.optional_float("sample"),
            direction: v.direction("direction"),
        },
    },
    FunctionSpec {
        name: "diameter",
        family: Family::Statistic,
        summary: "The longest shortest path over reachable ordered pairs. Exact by default when \
                  that takes at most 2^30 node and edge visits (every graph of up to 4,096 \
                  nodes and 258,000 edges); above that, a lower bound from 128 sources, with a \
                  notice. approximate => false is always exact, at the cost of a search from \
                  every node; approximate => true is always the bound.",
        networkx: Some("nx.diameter(U) on a connected graph (both)"),
        params: &[
            param(
                "approximate",
                ParamType::OptionalBool,
                Value::Null,
                "NULL (the default): exact when the graph is small enough, otherwise a lower \
                 bound, with a notice; false: always exact; true: always a lower bound from a \
                 bounded sample of sources, which may be below the true diameter.",
            ),
            DIRECTION_ALL,
        ],
        outputs: &[out("diameter", ColumnType::Int64)],
        shape: Shape::OneRow,
        build: |v| Call::Diameter {
            approximate: v.opt_bool("approximate"),
            direction: v.direction("direction"),
        },
    },
    FunctionSpec {
        name: "transitivity",
        family: Family::Statistic,
        summary: "The global clustering coefficient and the triangle count, reading edges as \
                  undirected: transitivity is three times the triangles over the connected \
                  triples (paths of two edges), 0 with no triangle; triangles counts each \
                  triangle once.",
        networkx: Some("nx.transitivity(U) and sum(nx.triangles(U).values()) // 3"),
        params: &[],
        outputs: &[
            out("transitivity", ColumnType::Float64),
            out("triangles", ColumnType::Int64),
        ],
        shape: Shape::OneRow,
        build: |_| Call::Transitivity,
    },
    FunctionSpec {
        name: "assortativity",
        family: Family::Statistic,
        summary: "Whether nodes link to nodes like themselves, from -1 to 1. On its own, by \
                  degree: the correlation of the degrees at the two ends of an \
                  edge. Positive when hubs link to hubs (social networks), \
                  negative when hubs link to small nodes (route and technological networks). \
                  Given a value per node (values or attribute), by that value: for numbers the \
                  correlation of the two ends' values, for categories (a country, a club) \
                  Newman's coefficient, 1 when every edge is inside a category and 0 when as \
                  many are as chance would put there. An edge with an end that has no value is \
                  left out, and a notice says how many were. \
                  'out' pairs each row's source (its out-degree) with its target (its \
                  in-degree); 'both' reads the graph as undirected. NULL when undefined: no \
                  edge, or every end of the same degree or value.",
        networkx: Some(
            "nx.degree_assortativity_coefficient(G) with no repeated row (both: \
             nx.degree_assortativity_coefficient(U)); with values, \
             nx.numeric_assortativity_coefficient(G, attribute) or \
             nx.attribute_assortativity_coefficient(G, attribute)",
        ),
        params: &[
            param(
                "direction",
                ParamType::Direction(&["out", "both"]),
                Value::Str("out"),
                "'out': source out-degree (or value) against target in-degree (or value); \
                 'both': the undirected view.",
            ),
            param(
                "kind",
                ParamType::Choice(&["auto", "numeric", "categorical"]),
                Value::Str("auto"),
                "What the node values are: 'numeric', 'categorical', or 'auto', numeric for a \
                 column of numbers and categorical for any other. Numbers that name a category \
                 (a department code) need 'categorical'.",
            ),
        ],
        outputs: &[OutputSpec {
            name: "assortativity",
            ty: ColumnType::Float64,
            nullable: true,
        }],
        shape: Shape::OneRow,
        build: |v| Call::Assortativity {
            direction: v.direction("direction"),
            kind: v.str("kind"),
        },
    },
    FunctionSpec {
        name: "algebraic_connectivity",
        family: Family::Statistic,
        summary: "How well the graph holds together: the second-smallest eigenvalue of its \
                  Laplacian L = D - A. 0 exactly when the graph is not connected, small when a \
                  few edges hold two large parts together, the number of nodes on a complete \
                  graph. Reads edges as undirected; the rows between two nodes, either way, \
                  add up, and self-loops do not count. fiedler is its eigenvector. Found by \
                  iteration (LOBPCG), which stops once the residual |Lx - ax| is at most tol \
                  times the eigenvalue a; a notice says so if max_iter comes first, and the \
                  value is then too large. NULL for a graph of fewer than two nodes.",
        networkx: Some("nx.algebraic_connectivity(nx.MultiGraph(rows), weight=w)"),
        params: &[WEIGHT, SPECTRAL_MAX_ITER, SPECTRAL_TOL, SEED],
        outputs: &[OutputSpec {
            name: "algebraic_connectivity",
            ty: ColumnType::Float64,
            nullable: true,
        }],
        shape: Shape::OneRow,
        build: |v| Call::AlgebraicConnectivity {
            max_iter: v.count("max_iter"),
            tol: v.float("tol"),
            seed: v.seed("seed"),
        },
    },
    FunctionSpec {
        name: "efficiency",
        family: Family::Statistic,
        summary: "Global efficiency: the mean of 1 / (shortest-path length) over every ordered \
                  pair of distinct nodes, an unreachable pair counting 0. 1 on a complete graph, \
                  0 with no edge. Unlike avg_path_length it is defined on a graph in pieces, so \
                  it measures what a closure costs: compare it with exclude => and without.",
        networkx: Some("nx.global_efficiency(U) (both)"),
        params: &[
            param(
                "sample",
                ParamType::OptionalFloat,
                Value::Null,
                "Estimate from this fraction of the sources; null is exact.",
            )
            .within(Range::above_up_to(0.0, 1.0)),
            DIRECTION_ALL,
        ],
        outputs: &[out("efficiency", ColumnType::Float64)],
        shape: Shape::OneRow,
        build: |v| Call::Efficiency {
            sample: v.optional_float("sample"),
            direction: v.direction("direction"),
        },
    },
    FunctionSpec {
        name: "reciprocity",
        family: Family::Statistic,
        summary: "The share of the edges whose reverse is an edge too: 1 when every link is \
                  returned, 0 when none is. An edge and its reverse both count, so of three \
                  edges with one pair among them it is 2/3. Parallel rows are one edge, and \
                  self-loops are left out. NULL with no edge. For each node, use \
                  node_reciprocity(); for the pairs behind the number, dyad_census().",
        networkx: Some("nx.overall_reciprocity(G) without self-loops"),
        params: &[],
        outputs: &[OutputSpec {
            name: "reciprocity",
            ty: ColumnType::Float64,
            nullable: true,
        }],
        shape: Shape::OneRow,
        build: |_| Call::Reciprocity,
    },
    FunctionSpec {
        name: "trophic_incoherence",
        family: Family::Statistic,
        summary: "How far a directed graph is from clean layers: the standard deviation, over \
                  its edges, of how many trophic levels an edge climbs. 0 when every edge climbs \
                  exactly one. Self-loops are left out before the levels are found; every other \
                  row counts once, its weight affecting only the levels. NULL when no edge is \
                  left, and, with a notice, when a node has no level (see trophic_level).",
        networkx: Some(
            "nx.trophic_incoherence_parameter(G, weight=w, cannibalism=False) with no repeated \
             row",
        ),
        params: &[WEIGHT, TROPHIC_MAX_ITER, TROPHIC_TOL],
        outputs: &[OutputSpec {
            name: "trophic_incoherence",
            ty: ColumnType::Float64,
            nullable: true,
        }],
        shape: Shape::OneRow,
        build: |v| Call::TrophicIncoherence {
            max_iter: v.count("max_iter"),
            tol: v.float("tol"),
        },
    },
    FunctionSpec {
        name: "flow_hierarchy",
        family: Family::Statistic,
        summary: "The share of the edges, or of their weight, that are on no cycle: 1 for a \
                  graph without cycles, 0 when every edge is on one. An edge is on a cycle when \
                  its two ends are in one strongly connected component, so a self-loop is, and \
                  parallel rows count each time. NULL when the graph has no edge, or none with \
                  a weight above 0.",
        networkx: Some("nx.flow_hierarchy(G, weight=w), G an nx.MultiDiGraph if rows repeat"),
        params: &[WEIGHT],
        outputs: &[OutputSpec {
            name: "flow_hierarchy",
            ty: ColumnType::Float64,
            nullable: true,
        }],
        shape: Shape::OneRow,
        build: |_| Call::FlowHierarchy,
    },
    FunctionSpec {
        name: "global_reaching_centrality",
        family: Family::Statistic,
        summary: "How unequal the nodes are in what they reach (Mones et al. 2012): the sum, \
                  over the nodes, of how far each one's reaching_centrality is below the \
                  largest, over the number of other nodes. 1 for a star whose centre points at \
                  every other node, 0 when all reach as many. Its cost and its sample are \
                  reaching_centrality's.",
        networkx: Some("nx.global_reaching_centrality(G) (in: on G.reverse())"),
        params: &[REACHING_SAMPLE, REACHING_DIRECTION],
        outputs: &[out("global_reaching_centrality", ColumnType::Float64)],
        shape: Shape::OneRow,
        build: |v| Call::GlobalReachingCentrality {
            direction: v.direction("direction"),
            sample: v.optional_float("sample"),
        },
    },
    FunctionSpec {
        name: "describe",
        family: Family::Statistic,
        summary: "A one-row summary: nodes, edges, density, mean degree, components.",
        networkx: Some("U.number_of_edges(), nx.density(U) and the mean degree (both)"),
        params: &[
            param(
                "full",
                ParamType::Bool,
                Value::Bool(true),
                "Count the weak components. false leaves n_components null, which saves the \
                 count on a very large graph.",
            ),
            DIRECTION_ALL,
            param(
                "nodes",
                ParamType::Choice(&["all", "touched"]),
                Value::Str("all"),
                "Describe every node, or only those at an end of a kept edge.",
            ),
        ],
        outputs: &[
            out("n_nodes", ColumnType::Int64),
            out("n_edges", ColumnType::Int64),
            out("density", ColumnType::Float64),
            out("avg_degree", ColumnType::Float64),
            OutputSpec {
                name: "n_components",
                ty: ColumnType::Int64,
                nullable: true,
            },
        ],
        shape: Shape::OneRow,
        build: |v| Call::Describe {
            full: v.bool("full"),
            direction: v.direction("direction"),
            touched: v.str("nodes") == "touched",
        },
    },
];
