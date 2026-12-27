//! The graph functions in SQL: which of `ursa_core::catalog`'s functions a
//! query can call, how a call's SQL arguments become a catalog [`Call`], and
//! the wording of every message about them.
//!
//! The catalog is the single source of truth for names, parameters, defaults,
//! accepted values and output types. This module only adds SQL's choices:
//!
//! - **Which functions.** Every catalog function: every algorithm, every
//!   statistic, the neighbour aggregation, and the force-directed layouts
//!   `layout_fa2` and `layout_fr` (#395), which return `(id, x, y)`.
//! - **Node values.** The neighbour aggregation (`neighbors_agg`) reads one
//!   value per node. SQL gives them as a query of `(id, value)` rows,
//!   `values => (SELECT id, age FROM people)` ([`VALUES`], a parameter only
//!   SQL has), or as an expression over the graph's node table, `attribute =>
//!   age` (the catalog's `attribute`). Either is planned as a child of the
//!   graph node, as a traversal's node ids are.
//! - **No `dtype`.** SQL has `CAST`; a call never narrows its own column.
//! - **`weight =>`** is an expression over the edge table's columns, planned by
//!   the relation planner as a column of the node's edge plan, not a literal
//!   resolved here.
//! - **Messages**, worded for SQL: `pagerank(damping =>) must be a number; got
//!   'high'`, and for a number outside the parameter's range (#416, declared
//!   once, in the catalog): `pagerank(damping =>) must be between 0 and 1; got
//!   -1`. An unknown parameter is answered with the one to use (#415): the
//!   closest name, or the name Ursa gives a role others name differently
//!   ([`OTHER_NAMES`]: `hop(n =>)` is `steps`), and never one whose type cannot
//!   take the value given ([`Given`]).
//! - **Direction values** are read in any case (`'BOTH'`); `'undirected'` is
//!   refused with a pointer to `'both'` ([`direction_arg`]).
//!
//! Every role has one name across the graph functions (#415): the nodes to
//! start from are `seeds`, a number of steps `steps`, and so on.
//! [`OTHER_NAMES`] lists, for each name, what other systems call it; the
//! registry test holds every parameter to it.

use std::fmt;

use datafusion::arrow::datatypes::DataType;
use datafusion::error::{DataFusionError, Result};
use ursa_core::catalog::{
    self, Arg, Call, ColumnType, Expected, FunctionSpec, OutputSpec, ParamError, ParamErrorKind,
    ParamSpec, ParamType, Range, Shape, Value,
};

use super::traversal::TraversalParam;

/// The multi-algorithm table function: `algorithms(g, degree(), c => louvain())`.
pub const ALGORITHMS: &str = "algorithms";

/// The function catalog as a table: `SELECT * FROM ursa_functions()`.
pub const URSA_FUNCTIONS: &str = "ursa_functions";

/// The catalog function called `name`.
pub fn lookup(name: &str) -> Option<&'static FunctionSpec> {
    catalog::lookup(name)
}

/// Every catalog function, in catalog order.
pub fn specs() -> impl Iterator<Item = &'static FunctionSpec> {
    catalog::FUNCTIONS.iter()
}

/// The names of the graph table functions: those of a graph
/// ([`names_over_a_graph`]), then the generators.
pub fn names() -> impl Iterator<Item = &'static str> {
    names_over_a_graph().chain(super::generator::GENERATORS.iter().map(|g| g.name))
}

/// The names of the table functions that take a graph: the catalog's, the
/// traversals, then `algorithms`.
pub fn names_over_a_graph() -> impl Iterator<Item = &'static str> {
    specs()
        .map(|s| s.name)
        .chain(super::traversal::TRAVERSALS.iter().map(|t| t.name))
        .chain([ALGORITHMS])
}

/// A DuckPGQ function name that Ursa runs as one of its own functions (#298):
/// `weakly_connected_component(pg, Student, know)` is
/// `connected_components(pg, Student, know, mode => 'weak')`, with DuckPGQ's
/// column name.
///
/// These are other systems' spellings, accepted so DuckPGQ's queries run
/// unchanged; they are not old names of Ursa's own (Ursa keeps none).
/// `ursa_functions()` lists each as a row of its own, with `same_as` naming
/// Ursa's function and `duckpgq` true.
#[derive(Debug)]
pub struct DuckPgqName {
    /// DuckPGQ's name.
    pub name: &'static str,
    /// The Ursa function it runs.
    pub function: &'static str,
    /// Parameters the name fixes, as `(name, value)`; a call cannot give them.
    pub fixed: &'static [(&'static str, &'static str)],
    /// The output column, DuckPGQ's name for it. Unquoted identifiers are
    /// folded to lower case, so DuckPGQ's `componentId` is `componentid`:
    /// a query that writes `componentId` unquoted finds it.
    pub column: &'static str,
}

/// DuckPGQ's names for Ursa's functions, where they differ. DuckPGQ's
/// `pagerank` has Ursa's name and column already.
pub const DUCKPGQ_NAMES: &[DuckPgqName] = &[
    DuckPgqName {
        name: "weakly_connected_component",
        function: "connected_components",
        fixed: &[("mode", "weak")],
        column: "componentid",
    },
    DuckPgqName {
        name: "strongly_connected_component",
        function: "connected_components",
        fixed: &[("mode", "strong")],
        column: "componentid",
    },
    DuckPgqName {
        name: "local_clustering_coefficient",
        function: "clustering_coefficient",
        fixed: &[],
        column: "local_clustering_coefficient",
    },
];

/// The graph functions DuckPGQ has under the same name, with the same output
/// column.
pub const DUCKPGQ_SAME: &[&str] = &["pagerank"];

/// DuckPGQ's name `name`, if Ursa runs it.
pub fn duckpgq(name: &str) -> Option<&'static DuckPgqName> {
    DUCKPGQ_NAMES.iter().find(|d| d.name == name)
}

impl DuckPgqName {
    /// The Ursa function this name runs.
    pub fn spec(&self) -> &'static FunctionSpec {
        lookup(self.function).expect("a DuckPGQ name runs a function SQL has")
    }

    /// The Ursa call it is, as written: `connected_components(<graph>, mode
    /// => 'weak')`.
    pub fn ursa_call(&self) -> String {
        let mut parts = vec!["<graph>".to_string()];
        parts.extend(self.fixed.iter().map(|(p, v)| format!("{p} => '{v}'")));
        format!("{}({})", self.function, parts.join(", "))
    }

    /// The `ursa_functions()` summary of the name.
    pub fn summary(&self) -> String {
        format!(
            "DuckPGQ's name for {}, with DuckPGQ's column name, {}. Values are Ursa's: {}",
            self.ursa_call(),
            self.column,
            self.spec().summary
        )
    }

    /// The message for a call that gives one of the parameters the name
    /// fixes, if `param` is one.
    pub fn fixed_param(&self, param: &str) -> Option<String> {
        self.fixed.iter().any(|(p, _)| *p == param).then(|| {
            format!(
                "{}() is DuckPGQ's name for {}, so it takes no '{param}'; for another \
                 {param}, call {}({param} => …)",
                self.name,
                self.ursa_call(),
                self.function
            )
        })
    }
}

/// DuckPGQ's scalar path functions, the plumbing of its `MATCH` over a CSR,
/// which Ursa does not have (#298), with what to write instead.
pub const DUCKPGQ_PATH_FUNCTIONS: &[&str] = &[
    "iterativelength",
    "shortestpath",
    "reachability",
    "cheapest_path_length",
];

/// The message for a call of DuckPGQ's scalar path function `name`, if it is
/// one.
pub fn duckpgq_path_function(name: &str) -> Option<String> {
    let name = name.to_ascii_lowercase();
    DUCKPGQ_PATH_FUNCTIONS.contains(&name.as_str()).then(|| {
        format!(
            "{name}() is DuckPGQ's internal path function over its CSR, which Ursa does not \
                 have. Find paths with GRAPH_TABLE (g MATCH p = ANY SHORTEST (a)-[e]->*(b) \
                 COLUMNS (path_length(p) AS len)), or the table function shortest_path(g, \
                 source => …, target => …)"
        )
    })
}

/// DuckPGQ's table functions that Ursa does not run under DuckPGQ's name, with
/// the Ursa function to call instead (URSA-145).
///
/// `dijkstra(graph, vertex_table, edge_table, weight, source)` came to DuckPGQ
/// in December 2026, outside its documentation, and returns every vertex
/// (NULL for one not reached) with a distance typed as the weight is. Ursa's
/// `distances` answers the same question but returns only the nodes reached,
/// as `FLOAT64`, so the name waits until DuckPGQ's signature settles.
pub const DUCKPGQ_REFUSED: &[(&str, &str)] = &[(
    "dijkstra",
    "dijkstra() is DuckPGQ's name, which Ursa does not run yet; for the cheapest \
     distance from one source, call distances(g, <vertex table>, <edge table>, source => …, \
     weight => <column>), which returns a row for each node it reaches",
)];

/// The message for a call of DuckPGQ's table function `name`, if Ursa refuses
/// it ([`DUCKPGQ_REFUSED`]).
pub fn duckpgq_refused(name: &str) -> Option<String> {
    let name = name.to_ascii_lowercase();
    DUCKPGQ_REFUSED
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, why)| why.to_string())
}

/// `describe`'s count of the edges left out of the graph because an endpoint
/// is NULL (#336) or not a key of its vertex table (#311).
pub const N_DROPPED_EDGES: OutputSpec = OutputSpec {
    name: "n_dropped_edges",
    ty: ColumnType::Int64,
    nullable: false,
};

/// `describe`'s count of the bytes of algorithm results the session keeps for
/// the graph (URSA-99, `super::result_cache`).
pub const RESULT_CACHE_BYTES: OutputSpec = OutputSpec {
    name: "result_cache_bytes",
    ty: ColumnType::Int64,
    nullable: false,
};

/// `articulation_points`' weight stranded (URSA-163): the total of the node
/// values over the nodes `stranded` counts. A column only when the call
/// gives node values.
pub const STRANDED_WEIGHT: OutputSpec = OutputSpec {
    name: "stranded_weight",
    ty: ColumnType::Float64,
    nullable: false,
};

/// The columns a call to `spec` returns in SQL, besides `id`: the catalog's,
/// then for `describe` [`N_DROPPED_EDGES`] and [`RESULT_CACHE_BYTES`], and for
/// `articulation_points` [`STRANDED_WEIGHT`]. An output's `field` indexes this list; past the
/// catalog's own, the engine computes it (`kernels`).
pub fn outputs(spec: &FunctionSpec) -> Vec<OutputSpec> {
    let mut outputs = spec.outputs.to_vec();
    if spec.name == "describe" {
        outputs.push(N_DROPPED_EDGES);
        outputs.push(RESULT_CACHE_BYTES);
    }
    if spec.name == "articulation_points" {
        outputs.push(STRANDED_WEIGHT);
    }
    outputs
}

/// Whether `spec` may be given node values. Unlike a neighbour
/// aggregation's, they are optional: `articulation_points`, whose
/// `stranded_weight` weighs what a cut vertex strands (URSA-163),
/// `robustness`, whose removal order they set, `assortativity`, which
/// compares them across each edge (URSA-190), and the functions that start
/// from labels ([`node_labels`]).
pub fn takes_node_weights(spec: &FunctionSpec) -> bool {
    matches!(
        spec.name,
        "articulation_points" | "robustness" | "assortativity"
    ) || node_labels(spec).is_some()
}

/// The optional parameter by which `spec` takes a label per node (URSA-193),
/// a query of node ids and labels: `label_propagation`'s known `labels` and
/// `louvain`'s `initial` communities. They go to the catalog's kernel as its
/// attribute.
pub fn node_labels(spec: &FunctionSpec) -> Option<&'static ParamSpec> {
    match spec.name {
        "label_propagation" => Some(&LABELS),
        "louvain" => Some(&INITIAL),
        _ => None,
    }
}

/// Whether `spec`'s parameter `name` gives it node values: a query, or an
/// expression over the node table.
pub fn is_node_values(spec: &FunctionSpec, name: &str) -> bool {
    sql_params(spec).any(|p| p.name == name && p.ty == ParamType::Attribute)
}

/// Whether `spec`'s optional node values go to the catalog's kernel as its
/// attribute (`robustness`: removal by score, highest first;
/// `assortativity`) rather than to a column of the engine's own.
pub fn kernel_takes_node_values(spec: &FunctionSpec) -> bool {
    matches!(spec.name, "robustness" | "assortativity")
}

/// Whether output `o` of `spec` is a column only when the call gives node
/// values ([`takes_node_weights`]).
pub fn needs_node_weights(o: &OutputSpec) -> bool {
    o.name == STRANDED_WEIGHT.name
}

/// Whether `spec` returns one row per node (an algorithm), as
/// opposed to one row for the whole graph (a statistic) or one per edge it
/// picks out (`bridges`).
pub fn is_per_node(spec: &FunctionSpec) -> bool {
    spec.shape == Shape::PerNode
}

/// Whether `spec` returns one row per edge it picks out (`bridges`), its
/// first columns the edge's keys `src`, `dst` and `edge`.
pub fn is_per_edge(spec: &FunctionSpec) -> bool {
    spec.shape == Shape::PerEdge
}

/// The SQL type of an output column of type `ty` over a graph whose node ids
/// are `id_type`: an edge's end ([`ColumnType::Node`]) is a node id, and an
/// edge ([`ColumnType::Edge`]) its row in the edge table, an `Int64` as
/// `induced_edges` and `edges(p)` number it (see `kernels`).
pub fn output_type(ty: ColumnType, id_type: &DataType) -> DataType {
    match ty {
        ColumnType::Node => id_type.clone(),
        ColumnType::Edge => DataType::Int64,
        ty => ty.data_type(),
    }
}

/// `neighbors_agg(values => (SELECT id, value FROM ...))`: the node values as
/// a query. SQL's alternative to the catalog's `attribute`, which in SQL is an
/// expression over the graph's node table.
pub const VALUES: ParamSpec = ParamSpec {
    name: "values",
    ty: ParamType::Attribute,
    default: Value::Null,
    range: Range::ANY,
    doc: "A query of two columns, node ids then values: the value of each node. Give this or \
          attribute.",
};

/// The SQL description of the catalog's `attribute` parameter.
const ATTRIBUTE_DOC: &str =
    "An expression over the graph's node table, the value of each node. Give this or values.";

/// The node values `articulation_points` may take (URSA-163).
const NODE_WEIGHTS: [ParamSpec; 2] = [
    ParamSpec {
        name: "values",
        ty: ParamType::Attribute,
        default: Value::Null,
        range: Range::ANY,
        doc: "A query of two columns, node ids then numbers: each node's weight (as its \
              passengers). Given, stranded_weight is the total weight of the nodes stranded. \
              Give this or attribute.",
    },
    ParamSpec {
        name: "attribute",
        ty: ParamType::Attribute,
        default: Value::Null,
        range: Range::ANY,
        doc: "An expression over the graph's node table, each node's weight; as values.",
    },
];

/// The node scores `robustness` may take, to remove nodes by.
const NODE_SCORES: [ParamSpec; 2] = [
    ParamSpec {
        name: "values",
        ty: ParamType::Attribute,
        default: Value::Null,
        range: Range::ANY,
        doc: "A query of two columns, node ids then numbers: each node's score (passengers, \
              pagerank). Given, nodes are removed highest score first, and order is not read; \
              a node with no score goes last. Give this or attribute.",
    },
    ParamSpec {
        name: "attribute",
        ty: ParamType::Attribute,
        default: Value::Null,
        range: Range::ANY,
        doc: "An expression over the graph's node table, each node's score; as values.",
    },
];

/// The node values `assortativity` may take (URSA-190).
const NODE_ATTRIBUTES: [ParamSpec; 2] = [
    ParamSpec {
        name: "values",
        ty: ParamType::Attribute,
        default: Value::Null,
        range: Range::ANY,
        doc: "A query of two columns, node ids then values: what to compare across each edge \
              in place of the degrees, a number or a category (see kind). Give this or \
              attribute.",
    },
    ParamSpec {
        name: "attribute",
        ty: ParamType::Attribute,
        default: Value::Null,
        range: Range::ANY,
        doc: "An expression over the graph's node table, each node's value; as values.",
    },
];

/// The labels `label_propagation` may take.
const LABELS: ParamSpec = ParamSpec {
    name: "labels",
    ty: ParamType::Attribute,
    default: Value::Null,
    range: Range::ANY,
    doc: "A query of two columns, node ids then labels (strings, numbers, booleans, dates or \
          times): the labels known for some nodes, at most one row each. Given, the other nodes \
          take the labels that reach them, and the column holds these labels, NULL for a node \
          none reaches. Ids not in the graph are skipped, with a notice.",
};

/// The communities `louvain` may start from.
const INITIAL: ParamSpec = ParamSpec {
    name: "initial",
    ty: ParamType::Attribute,
    default: Value::Null,
    range: Range::ANY,
    doc: "A query of two columns, node ids then communities (integers from 0, below 2^32), at \
          most one row each: the partition to start from, such as an earlier run's. A node not \
          in it starts alone. A community keeps the number most of its nodes came with. Ids not \
          in the graph are skipped, with a notice.",
};

/// The parameters that take a query of node ids and values.
const QUERIES: [&str; 3] = [VALUES.name, LABELS.name, INITIAL.name];

/// `neighbors_agg`'s `agg` in SQL, where `min` and `max` also take strings,
/// dates and times.
const AGG_DOC: &str = "The aggregation; mean and sum need numbers, and min and max take numbers, \
     strings, dates or times. count and n_unique return integers.";

/// The parameters a SQL call can name: all but `dtype`, in the catalog's
/// order, after [`VALUES`] for a function that reads node values.
pub fn sql_params(spec: &FunctionSpec) -> impl Iterator<Item = &'static ParamSpec> {
    let params: &'static [ParamSpec] = spec.params;
    let values = spec.reads_attribute().then_some(&VALUES);
    let weights: &'static [ParamSpec] = match spec.name {
        "articulation_points" => &NODE_WEIGHTS,
        "robustness" => &NODE_SCORES,
        "assortativity" => &NODE_ATTRIBUTES,
        _ => &[],
    };
    values
        .into_iter()
        .chain(params.iter().filter(|p| p.ty != ParamType::Dtype))
        .chain(weights.iter())
        .chain(node_labels(spec))
}

/// A parameter's one-line description, as SQL reads it.
pub fn sql_doc(p: &ParamSpec) -> &'static str {
    match (p.ty, p.name) {
        // The catalog's own (neighbors_agg's), not articulation_points'.
        (ParamType::Attribute, "attribute")
            if [&NODE_WEIGHTS, &NODE_SCORES, &NODE_ATTRIBUTES]
                .iter()
                .all(|own| p.doc != own[1].doc) =>
        {
            ATTRIBUTE_DOC
        }
        (ParamType::Choice(_), "agg") => AGG_DOC,
        _ => p.doc,
    }
}

/// How SQL writes a value of parameter `name`, of type `ty`: `number`,
/// `string`, `query` ...
pub fn sql_type(name: &str, ty: ParamType) -> &'static str {
    match ty {
        ParamType::Float => "number",
        ParamType::OptionalFloat => "number or NULL",
        ParamType::Count => "integer",
        ParamType::OptionalCount => "integer or NULL",
        ParamType::Seed => "integer or NULL",
        ParamType::Bool => "boolean",
        ParamType::OptionalBool => "boolean or NULL",
        ParamType::NumberList => "list of numbers",
        ParamType::Choice(_) | ParamType::Direction(_) | ParamType::Dtype => "string",
        ParamType::Attribute if QUERIES.contains(&name) => "query",
        ParamType::Weight | ParamType::Attribute => "expression",
    }
}

/// What an argument is, as written: what "did you mean" checks a suggested
/// parameter can take (#415), so `random_walk(sed => [0])` points to `seeds`,
/// not `random_seed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Given {
    Integer,
    /// A number that is not an integer.
    Number,
    String,
    Boolean,
    Null,
    /// A list literal, `[0, 1]`.
    List,
    /// A subquery, `(SELECT ...)`.
    Query,
    /// Any other expression.
    Expression,
}

impl Given {
    /// The shape of a literal.
    pub fn of_literal(literal: &Literal) -> Given {
        match literal {
            Literal::Number(n) if n.parse::<i128>().is_ok() => Given::Integer,
            Literal::Number(_) => Given::Number,
            Literal::String(_) => Given::String,
            Literal::Boolean(_) => Given::Boolean,
            Literal::Null => Given::Null,
            Literal::List(_) => Given::List,
        }
    }
}

/// Whether a parameter of type `ty`, called `name`, can take an argument
/// shaped `given`.
pub fn takes(name: &str, ty: ParamType, given: Given) -> bool {
    use Given::*;
    match ty {
        ParamType::Float => matches!(given, Integer | Number),
        ParamType::OptionalFloat => matches!(given, Integer | Number | Null),
        ParamType::Count => given == Integer,
        ParamType::OptionalCount | ParamType::Seed => matches!(given, Integer | Null),
        ParamType::Bool => given == Boolean,
        ParamType::OptionalBool => matches!(given, Boolean | Null),
        ParamType::NumberList => given == List,
        ParamType::Choice(_) | ParamType::Direction(_) | ParamType::Dtype => given == String,
        ParamType::Attribute if QUERIES.contains(&name) => given == Query,
        ParamType::Weight => matches!(given, Integer | Number | Null | Expression),
        ParamType::Attribute => !matches!(given, List | Query),
    }
}

/// The names other systems give a graph function's parameter, by the name
/// Ursa gives it (#415): one name per role. "did you mean" answers each with
/// Ursa's name, when the function has that parameter and it can take the value
/// given; none is accepted. The registry test refuses a parameter named after
/// another role's alternative.
pub const OTHER_NAMES: &[(&str, &[&str])] = &[
    (
        "seeds",
        &[
            "start",
            "starts",
            "start_nodes",
            "sources",
            "seed_nodes",
            "roots",
        ],
    ),
    (
        "steps",
        &[
            "n",
            "k",
            "hops",
            "max_hops",
            "depth",
            "max_depth",
            "length",
            "walk_length",
        ],
    ),
    ("random_seed", &["seed", "rng_seed", "random_state"]),
    ("source", &["src", "start_node", "from"]),
    ("target", &["targets", "dst", "end_node", "to"]),
    ("walks_per_node", &["walks", "num_walks", "n_walks"]),
    ("return_factor", &["p", "returnfactor", "return_param"]),
    ("in_out_factor", &["q", "inoutfactor", "in_out_param"]),
    (
        "restart",
        &["restart_probability", "restart_prob", "teleport"],
    ),
    ("damping", &["alpha", "damping_factor"]),
    (
        "probability",
        &["prob", "activation_probability", "propagation_probability"],
    ),
    (
        "runs",
        &["simulations", "n_runs", "num_runs", "monte_carlo"],
    ),
    // NetworkX calls this `k`, which already leads to `steps`.
    (
        "sample_size",
        &[
            "samples",
            "n_samples",
            "num_samples",
            "n_sources",
            "num_sources",
            "sampling_size",
        ],
    ),
    ("direction", &["dir", "orientation"]),
    ("weight", &["weights", "weight_column"]),
    (
        "max_distance",
        &["cutoff", "max_dist", "max_cost", "radius"],
    ),
    ("top_k", &["topk", "top_n"]),
    ("k", &["n_paths", "num_paths"]),
    ("max_paths", &["path_limit", "max_results"]),
    ("min_size", &["min", "min_nodes", "min_members"]),
    ("max_cliques", &["clique_limit"]),
    ("copies", &["n_copies", "replicates", "n_graphs"]),
    (
        "keep_reciprocal",
        &["keep_mutual", "preserve_reciprocity", "keep_dyads"],
    ),
    (
        "shuffle_reciprocal",
        &["shuffle_mutual", "swap_mutual", "swap_reciprocal"],
    ),
    ("min_similarity", &["similarity_cutoff", "min_score"]),
    ("pairs", &["ebunch", "node_pairs"]),
    ("metric", &["similarity_metric", "measure"]),
    ("strategy", &["method", "heuristic"]),
    ("communities", &["labels", "membership", "clusters"]),
    ("resolution", &["gamma", "resolution_parameter"]),
    ("labels", &["seed_property", "seed_labels", "known"]),
    (
        "initial",
        &["initial_membership", "initial_communities", "init"],
    ),
    (
        "dimensions",
        &["embedding_dimension", "embeddingdimension", "dim", "dims"],
    ),
    ("iteration_weights", &["iterationweights"]),
    ("normalization_strength", &["normalizationstrength", "beta"]),
    ("time", &["times", "ts", "timestamp", "time_column"]),
    ("departs", &["departure", "departure_time"]),
    ("arrives", &["arrival", "arrival_time"]),
    (
        "min_transfer",
        &["transfer", "transfer_time", "min_wait", "min_connection"],
    ),
    ("start", &["start_time", "since", "after"]),
    ("end", &["end_time", "until", "before"]),
];

/// The name to suggest for the unknown parameter `name` of a function whose
/// parameters are `params` (name, and whether it can take `given`): Ursa's
/// name for the role (see [`OTHER_NAMES`]), else the closest name. Neither
/// when no parameter that can take the value is close.
pub fn suggest<'a>(
    name: &str,
    given: Option<Given>,
    params: &[(&'a str, &dyn Fn(Given) -> bool)],
) -> Option<&'a str> {
    let fits = |takes: &dyn Fn(Given) -> bool| given.is_none_or(takes);
    let fitting: Vec<&'a str> = params
        .iter()
        .filter(|(_, takes)| fits(*takes))
        .map(|(n, _)| *n)
        .collect();
    OTHER_NAMES
        .iter()
        .filter(|(_, others)| others.contains(&name))
        .find_map(|(ours, _)| {
            // A limit on a role is `max_<role>`: max_flow(max_steps =>).
            fitting
                .iter()
                .find(|n| *n == ours || n.strip_prefix("max_") == Some(*ours))
                .copied()
        })
        .or_else(|| did_you_mean(name, fitting.iter().copied()))
}

/// The text after "has no parameter 'x'": the suggestion, then the list.
pub fn unknown_param_text(
    function: &str,
    name: &str,
    given: Option<Given>,
    params: &[(&str, &dyn Fn(Given) -> bool)],
) -> String {
    let names: Vec<&str> = params.iter().map(|(n, _)| *n).collect();
    let hint = suggest(name, given, params)
        .filter(|s| *s != name)
        .map(|s| format!("; did you mean '{s}'?"))
        .unwrap_or_else(|| ".".to_string());
    format!(
        "{function}() has no parameter '{name}'{hint} Its parameters are: {}",
        names.join(", ")
    )
}

/// A direction as written, read in any case (#415): `'BOTH'` is `'both'`.
/// `'undirected'`, the word of NetworkX, igraph and DuckPGQ, is refused with
/// a pointer to `'both'`, Ursa's one name for it.
pub fn direction_arg(function: &str, param: &str, text: &str) -> Result<String> {
    let lower = text.to_lowercase();
    if lower == "undirected" {
        return Err(plan(format!(
            "{function}({param} => '{}') is not supported; use 'both', which reads every edge \
             both ways (the undirected view)",
            text.replace('\'', "''")
        )));
    }
    Ok(lower)
}

/// A literal argument as written: a (possibly signed) number, a string, a
/// boolean, `NULL` or a list of these.
#[derive(Debug, Clone, PartialEq)]
pub enum Literal {
    /// The number's text, sign included, so it parses exactly as written.
    Number(String),
    String(String),
    Boolean(bool),
    Null,
    /// A list of literals, `[0.0, 1.0]`: only for a parameter that takes one
    /// ([`ParamType::NumberList`]).
    List(Vec<Literal>),
}

impl fmt::Display for Literal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Literal::Number(n) => write!(f, "{n}"),
            Literal::String(s) => write!(f, "'{}'", s.replace('\'', "''")),
            Literal::Boolean(b) => write!(f, "{b}"),
            Literal::Null => write!(f, "NULL"),
            Literal::List(items) => {
                let items: Vec<String> = items.iter().map(Literal::to_string).collect();
                write!(f, "[{}]", items.join(", "))
            }
        }
    }
}

impl Literal {
    /// The catalog's view of the literal: an integer if the text is one, else
    /// a float if it is one.
    fn to_arg(&self) -> Arg {
        match self {
            Literal::Number(n) => n
                .parse::<i128>()
                .map(Arg::Int)
                .or_else(|_| n.parse::<f64>().map(Arg::Float))
                .unwrap_or(Arg::Other),
            Literal::String(s) => Arg::Str(s.clone()),
            Literal::Boolean(b) => Arg::Bool(*b),
            Literal::Null => Arg::Null,
            Literal::List(items) => Arg::List(items.iter().map(Literal::to_arg).collect()),
        }
    }
}

/// Whether a call to `spec` with the arguments named `given` follows edges
/// out by default: it takes a `direction`, whose default is `'out'`, and was
/// given none. On an edge list that stores each undirected tie once, such a
/// call quietly answers the directed question (URSA-149). Not for a function
/// that takes no `'both'`: it is about directed graphs (`reaching_centrality`).
pub fn assumes_out<'a>(spec: &FunctionSpec, mut given: impl Iterator<Item = &'a str>) -> bool {
    spec.param("direction").is_some_and(|p| {
        matches!(p.default, catalog::Value::Str("out")) && p.ty.choices().contains(&"both")
    }) && !given.any(|name| name == "direction")
}

/// The notice for calls that followed out-edges by default on `graph`, whose
/// edges look stored once per undirected tie ([`assumes_out`]):
/// `density() followed out-edges, the default direction, and no edge of club
/// is stored both ways; if its edges are undirected, pass direction =>
/// 'both'`.
pub fn one_way_notice(graph: &str, functions: &[&str]) -> String {
    let calls: Vec<String> = functions.iter().map(|f| format!("{f}()")).collect();
    let calls = match calls.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    };
    format!(
        "{calls} followed out-edges, the default direction, and no edge of {graph} is stored \
         both ways; if its edges are undirected, pass direction => 'both'"
    )
}

/// Resolve the literal arguments of a call to `spec` (names already
/// normalized; `weight` already taken out by the caller) to a [`Call`].
pub fn resolve(spec: &'static FunctionSpec, args: &[(String, Literal)]) -> Result<Call> {
    if spec.narrows() {
        if let Some((name, _)) = args.iter().find(|(n, _)| n == "dtype") {
            let column = spec.outputs.first().map_or(spec.name, |o| o.name);
            return Err(plan(format!(
                "{}() has no parameter '{name}' in SQL; cast its column instead, for example \
                 CAST({column} AS REAL)",
                spec.name
            )));
        }
    }
    // A direction in any case (#415).
    let mut read = Vec::with_capacity(args.len());
    for (name, literal) in args {
        let literal = match (spec.param(name).map(|p| p.ty), literal) {
            (Some(ParamType::Direction(_)), Literal::String(text)) => {
                Literal::String(direction_arg(spec.name, name, text)?)
            }
            (_, other) => other.clone(),
        };
        read.push((name.as_str(), literal));
    }
    spec.resolve(read.iter().map(|(n, l)| (*n, l.to_arg())))
        .map(|resolved| resolved.call)
        .map_err(|e| param_error(spec, &e, args))
}

/// A catalog [`ParamError`] in SQL's words.
fn param_error(spec: &FunctionSpec, e: &ParamError, args: &[(String, Literal)]) -> DataFusionError {
    let (f, p) = (spec.name, e.param.as_str());
    let given = || {
        args.iter()
            .find(|(n, _)| n == p)
            .map_or(Literal::Null, |(_, l)| l.clone())
    };
    match e.kind {
        ParamErrorKind::Unknown => {
            let given = args
                .iter()
                .find(|(n, _)| n == p)
                .map(|(_, l)| Given::of_literal(l));
            unknown_param(spec, p, given, &[])
        }
        ParamErrorKind::Duplicate => plan(format!("{f}() was given '{p}' more than once")),
        ParamErrorKind::Expected(want) => plan(format!(
            "{f}({p} =>) must be {}; got {}",
            expected_text(want),
            given()
        )),
        ParamErrorKind::OutOfRange(range) => plan(format!(
            "{f}({p} =>) must be {}; got {}",
            range_text(&range).unwrap_or_else(|| "a number".into()),
            given()
        )),
        ParamErrorKind::NotOneOf(options) => {
            let options: Vec<String> = options.iter().map(|o| format!("'{o}'")).collect();
            plan(format!(
                "{f}({p} => {}) is not supported; use one of {}",
                given(),
                options.join(", ")
            ))
        }
        ParamErrorKind::NotWith(other) => plan(format!(
            "{f}() takes {other} =>, a fraction of the nodes, or {p} =>, a number of them, not \
             both"
        )),
        ParamErrorKind::Expression => plan(format!(
            "{f}({p} =>) takes an expression over the edge table's columns; got {}",
            given()
        )),
    }
}

/// What a parameter expected, in SQL's words.
pub(crate) fn expected_text(want: Expected) -> &'static str {
    match want {
        Expected::Number => "a number",
        Expected::FiniteNumber => "a finite number",
        Expected::Count => "a non-negative integer below 2^32",
        Expected::CountOrNull => "a non-negative integer below 2^32, or NULL",
        Expected::Seed => "a non-negative integer or NULL",
        Expected::NumberOrNull => "a number or NULL",
        Expected::Bool => "a boolean",
        Expected::BoolOrNull => "a boolean or NULL",
        Expected::NumberList => "a list of 1 to 16 numbers, such as [0.0, 1.0, 1.0]",
    }
}

/// The numbers a parameter accepts, in words: `between 0 and 1`, `above 0 and
/// at most 1`, `at least 1`; `None` for a parameter with no limit. The text of
/// the `range` field of `ursa_functions()` and of the error for a value
/// outside it (#416).
pub fn range_text(range: &Range) -> Option<String> {
    range.describe()
}

/// "pagerank() has no parameter 'dampng'; did you mean 'damping'? ...":
/// `given` is the argument's shape, if known, so the suggestion can take it.
/// `also` are the parameters the call takes besides the function's own, such
/// as [`super::partition::CALL_PARAMS`]; none for a call inside
/// `algorithms()`, which takes them itself.
pub fn unknown_param(
    spec: &FunctionSpec,
    name: &str,
    given: Option<Given>,
    also: &[&TraversalParam],
) -> DataFusionError {
    let params: Vec<&ParamSpec> = sql_params(spec).collect();
    if params.is_empty() && also.is_empty() {
        return plan(format!(
            "{}() takes no parameters besides the graph; got '{name}'",
            spec.name
        ));
    }
    // The paths between two sets are a function of their own (URSA-192).
    let subset = match spec.name {
        "betweenness" => Some("betweenness_subset"),
        "edge_betweenness" => Some("edge_betweenness_subset"),
        _ => None,
    };
    if let Some(subset) = subset {
        if ["source", "sources", "target", "targets"].contains(&name) {
            return plan(format!(
                "{}() has no parameter '{name}': it counts the paths between every pair of \
                 nodes; for those from one set of nodes to another, use {subset}(<graph>, \
                 source => [<id>, ...], target => [<id>, ...])",
                spec.name
            ));
        }
    }
    // `connected_components` says which way edges count with `mode` (#415).
    if name == "direction" {
        if let Some(mode) = spec.param("mode") {
            let choices: Vec<String> = mode.ty.choices().iter().map(|c| format!("'{c}'")).collect();
            return plan(format!(
                "{}() has no parameter 'direction'; use mode => {} ('weak' ignores edge \
                 direction, 'strong' needs a path each way)",
                spec.name,
                choices.join(" or ")
            ));
        }
    }
    let takers: Vec<Box<dyn Fn(Given) -> bool>> = params
        .iter()
        .map(|p| {
            let (n, ty) = (p.name, p.ty);
            Box::new(move |g| takes(n, ty, g)) as Box<dyn Fn(Given) -> bool>
        })
        .chain(also.iter().map(|p| {
            let p = **p;
            Box::new(move |g| p.takes(g)) as Box<dyn Fn(Given) -> bool>
        }))
        .collect();
    let names = params.iter().map(|p| p.name);
    let entries: Vec<(&str, &dyn Fn(Given) -> bool)> = names
        .chain(also.iter().map(|p| p.name))
        .zip(&takers)
        .map(|(name, t)| (name, t.as_ref()))
        .collect();
    plan(unknown_param_text(spec.name, name, given, &entries))
}

/// A catalog value as SQL writes it: `NULL`, `'out'`, `30`, `0.85`, `1e-6`.
pub fn sql_value(value: &Value) -> String {
    match value {
        Value::Null => "NULL".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::UInt(u) => u.to_string(),
        Value::Float(f) => format!("{f:?}"),
        Value::Str(s) => format!("'{s}'"),
        Value::List(list) => {
            let numbers = list.as_slice().iter();
            let numbers: Vec<String> = numbers.map(|x| format!("{x:?}")).collect();
            format!("[{}]", numbers.join(", "))
        }
    }
}

/// The parameters of `spec` at their defaults: `damping => 0.85, ...`. Node
/// values are shown as the query they take, and `attribute`, its
/// alternative, is left out.
fn defaults(spec: &FunctionSpec) -> Vec<String> {
    let optional = takes_node_weights(spec);
    sql_params(spec)
        .filter_map(|p| match (p.ty, p.name) {
            // Optional node values: NULL, none.
            (ParamType::Attribute, query) if optional && QUERIES.contains(&query) => {
                Some(format!("{query} => NULL"))
            }
            (ParamType::Attribute, "values") => Some(format!("{} => {VALUES_QUERY}", p.name)),
            (ParamType::Attribute, _) => None,
            _ => Some(format!("{} => {}", p.name, sql_value(&p.default))),
        })
        .collect()
}

/// The form of a `values =>` argument, for messages.
pub const VALUES_QUERY: &str = "(SELECT id, value FROM ...)";

/// `pagerank(<graph>, damping => 0.85, ...)`: the call with every parameter at
/// its default, for messages.
pub fn signature(spec: &FunctionSpec) -> String {
    let mut parts = vec!["<graph>".to_string()];
    parts.extend(defaults(spec));
    format!("{}({})", spec.name, parts.join(", "))
}

/// `pagerank(damping => 0.85, ...)`: a call as written inside `algorithms()`.
pub fn nested_signature(spec: &FunctionSpec) -> String {
    format!("{}({})", spec.name, defaults(spec).join(", "))
}

/// The call as SQL would spell it, every literal parameter shown, and the
/// weight when there is one: for `EXPLAIN`.
pub fn display_call(call: &Call, weight: Option<&str>) -> String {
    let values = call.values();
    let parts: Vec<String> = sql_params(call.spec())
        .filter_map(|p| {
            if p.ty == ParamType::Weight {
                return weight.map(|w| format!("{} => {w}", p.name));
            }
            values
                .iter()
                .find(|(q, _)| q.name == p.name)
                .map(|(_, v)| format!("{} => {}", p.name, sql_value(v)))
        })
        .collect();
    format!("{}({})", call.name(), parts.join(", "))
}

/// A plan error.
pub(crate) fn plan(message: String) -> DataFusionError {
    DataFusionError::Plan(message)
}

/// The closest of `candidates` to `name`, if one is close enough to be a typo
/// (the graph DDL's rule, so every "did you mean" agrees).
pub fn did_you_mean<'a>(
    name: &str,
    candidates: impl IntoIterator<Item = &'a str>,
) -> Option<&'a str> {
    super::closest_name(name, candidates)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ursa_core::catalog::Value;
    use ursa_core::Direction;

    fn call(name: &str, args: &[(&str, Literal)]) -> Result<Call> {
        let args: Vec<(String, Literal)> = args
            .iter()
            .map(|(n, v)| (n.to_string(), v.clone()))
            .collect();
        resolve(lookup(name).unwrap(), &args)
    }

    fn num(n: &str) -> Literal {
        Literal::Number(n.into())
    }

    fn s(v: &str) -> Literal {
        Literal::String(v.into())
    }

    fn message(r: Result<Call>) -> String {
        crate::user_message(&r.unwrap_err())
    }

    #[test]
    fn defaults_are_the_catalogs() {
        assert_eq!(
            call("pagerank", &[]).unwrap(),
            Call::PageRank {
                damping: 0.85,
                max_iter: 100,
                tol: 1e-6,
                direction: Direction::Out
            }
        );
        assert_eq!(
            call("degree", &[]).unwrap(),
            Call::Degree {
                direction: Direction::Out,
                normalized: false
            }
        );
        assert_eq!(
            call("connected_components", &[]).unwrap(),
            Call::ConnectedComponents { strong: false }
        );
        assert_eq!(
            call("louvain", &[]).unwrap(),
            Call::Louvain {
                resolution: 1.0,
                seed: None,
                parallel: None,
                level: None,
            }
        );
        assert_eq!(call("triangle_count", &[]).unwrap(), Call::TriangleCount);
        assert_eq!(
            call("diameter", &[]).unwrap(),
            Call::Diameter {
                approximate: None,
                direction: Direction::Out
            }
        );
    }

    #[test]
    fn reads_arguments() {
        assert_eq!(
            call(
                "pagerank",
                &[
                    ("damping", num("0.9")),
                    ("max_iter", num("100")),
                    ("tol", num("1e-10")),
                    ("direction", s("both"))
                ]
            )
            .unwrap(),
            Call::PageRank {
                damping: 0.9,
                max_iter: 100,
                tol: 1e-10,
                direction: Direction::Both
            }
        );
        // An integer is a number: a float parameter takes an int.
        assert!(call("pagerank", &[("damping", num("1"))]).is_ok());
        // The ends of a range that are values (#416), and a NULL where the
        // type takes one.
        for (function, param, value) in [
            ("pagerank", "damping", num("0")),
            ("pagerank", "max_iter", num("1")),
            ("pagerank", "tol", num("0")),
            ("betweenness", "sample", num("1")),
            ("betweenness", "sample", num("1e-9")),
            ("betweenness", "sample", Literal::Null),
            ("avg_path_length", "sample", num("1.0")),
            ("layout_fa2", "gravity", num("0")),
            ("layout_fa2", "theta", num("0")),
            ("layout_fa2", "theta", Literal::Null),
            ("layout_fa2", "iterations", num("0")),
            ("layout_fr", "iterations", num("0")),
        ] {
            assert!(
                call(function, &[(param, value)]).is_ok(),
                "{function} {param}"
            );
        }
        assert_eq!(
            call("louvain", &[("seed", num("7")), ("resolution", num("0.5"))]).unwrap(),
            Call::Louvain {
                resolution: 0.5,
                seed: Some(7),
                parallel: None,
                level: None,
            }
        );
        assert_eq!(
            call("louvain", &[("seed", Literal::Null)]).unwrap(),
            call("louvain", &[]).unwrap()
        );
        assert_eq!(
            call("connected_components", &[("mode", s("strong"))]).unwrap(),
            Call::ConnectedComponents { strong: true }
        );
        assert_eq!(
            call("diameter", &[("approximate", Literal::Boolean(false))]).unwrap(),
            Call::Diameter {
                approximate: Some(false),
                direction: Direction::Out
            }
        );
        assert_eq!(
            call("diameter", &[("approximate", Literal::Null)]).unwrap(),
            call("diameter", &[]).unwrap()
        );
        assert_eq!(
            call("betweenness", &[("sample", Literal::Null)]).unwrap(),
            call("betweenness", &[]).unwrap()
        );
    }

    #[test]
    fn explains_bad_arguments() {
        assert_eq!(
            message(call("pagerank", &[("dampng", num("0.9"))])),
            "pagerank() has no parameter 'dampng'; did you mean 'damping'? Its parameters are: \
             damping, max_iter, tol, weight, direction"
        );
        assert_eq!(
            message(call("pagerank", &[("color", num("1"))])),
            "pagerank() has no parameter 'color'. Its parameters are: damping, max_iter, tol, \
             weight, direction"
        );
        assert_eq!(
            message(call("triangle_count", &[("direction", s("both"))])),
            "triangle_count() takes no parameters besides the graph; got 'direction'"
        );
        assert_eq!(
            message(call(
                "pagerank",
                &[("damping", num("0.9")), ("damping", num("0.8"))]
            )),
            "pagerank() was given 'damping' more than once"
        );
        assert_eq!(
            message(call("pagerank", &[("damping", s("high"))])),
            "pagerank(damping =>) must be a number; got 'high'"
        );
        assert_eq!(
            message(call("pagerank", &[("damping", num("1e999"))])),
            "pagerank(damping =>) must be a finite number; got 1e999"
        );
        assert_eq!(
            message(call("pagerank", &[("max_iter", num("-1"))])),
            "pagerank(max_iter =>) must be a non-negative integer below 2^32; got -1"
        );
        assert_eq!(
            message(call("pagerank", &[("max_iter", num("2.5"))])),
            "pagerank(max_iter =>) must be a non-negative integer below 2^32; got 2.5"
        );
        assert_eq!(
            message(call("pagerank", &[("max_iter", num("4294967296"))])),
            "pagerank(max_iter =>) must be a non-negative integer below 2^32; got 4294967296"
        );
        assert_eq!(
            message(call("pagerank", &[("max_iter", Literal::Null)])),
            "pagerank(max_iter =>) must be a non-negative integer below 2^32; got NULL"
        );
        assert_eq!(
            message(call("louvain", &[("seed", num("-3"))])),
            "louvain(seed =>) must be a non-negative integer or NULL; got -3"
        );
        assert_eq!(
            message(call("betweenness", &[("sample", s("half"))])),
            "betweenness(sample =>) must be a number or NULL; got 'half'"
        );
        // A number outside the parameter's range (#416): the range, and the
        // value as written.
        for (function, param, value, range) in [
            ("pagerank", "damping", "-1", "between 0 and 1"),
            ("pagerank", "damping", "1.5", "between 0 and 1"),
            ("pagerank", "max_iter", "0", "at least 1"),
            ("pagerank", "tol", "-1", "at least 0"),
            ("label_propagation", "max_iter", "0", "at least 1"),
            ("betweenness", "sample", "2", "above 0 and at most 1"),
            ("betweenness", "sample", "-1", "above 0 and at most 1"),
            ("betweenness", "sample", "0", "above 0 and at most 1"),
            ("avg_path_length", "sample", "5", "above 0 and at most 1"),
            ("louvain", "resolution", "-1", "above 0"),
            ("louvain", "resolution", "0.0", "above 0"),
            ("layout_fa2", "k", "0", "above 0"),
            ("layout_fa2", "gravity", "-0.5", "at least 0"),
            ("layout_fa2", "theta", "-1", "at least 0"),
            ("layout_fa2", "jitter_tolerance", "0", "above 0"),
            ("layout_fr", "k", "-2", "above 0"),
            ("layout_fr", "gravity", "-1e-3", "at least 0"),
        ] {
            assert_eq!(
                message(call(function, &[(param, num(value))])),
                format!("{function}({param} =>) must be {range}; got {value}")
            );
        }
        assert_eq!(
            message(call("diameter", &[("approximate", num("1"))])),
            "diameter(approximate =>) must be a boolean or NULL; got 1"
        );
        assert_eq!(
            message(call("pagerank", &[("direction", s("up"))])),
            "pagerank(direction => 'up') is not supported; use one of 'out', 'in', 'both'"
        );
        assert_eq!(
            message(call("degree", &[("direction", s("sideways"))])),
            "degree(direction => 'sideways') is not supported; use one of 'out', 'in', 'both'"
        );
        assert_eq!(
            message(call("connected_components", &[("mode", num("1"))])),
            "connected_components(mode => 1) is not supported; use one of 'weak', 'strong'"
        );
        assert_eq!(
            message(call("closeness", &[("dtype", s("f32"))])),
            "closeness() has no parameter 'dtype' in SQL; cast its column instead, for example \
             CAST(closeness AS REAL)"
        );
        assert_eq!(
            message(call("degree", &[("dtype", s("f32"))])),
            "degree() has no parameter 'dtype'. Its parameters are: direction, normalized"
        );
    }

    /// #415: a direction in any case; 'undirected' pointed to 'both'; 'in'
    /// for pagerank and betweenness.
    #[test]
    fn directions_in_any_case() {
        for (function, text, want) in [
            ("pagerank", "BOTH", Direction::Both),
            ("pagerank", "In", Direction::In),
            ("betweenness", "in", Direction::In),
            ("degree", "Out", Direction::Out),
        ] {
            let got = call(function, &[("direction", s(text))]).unwrap();
            let direction = got
                .values()
                .into_iter()
                .find(|(p, _)| p.name == "direction")
                .map(|(_, v)| v);
            assert_eq!(
                direction,
                Some(Value::Str(ursa_core::catalog::direction_name(want))),
                "{function} {text}"
            );
        }
        assert_eq!(
            message(call("closeness", &[("direction", s("Undirected"))])),
            "closeness(direction => 'Undirected') is not supported; use 'both', which reads \
             every edge both ways (the undirected view)"
        );
        assert_eq!(
            message(call("degree", &[("direction", s("Sideways"))])),
            "degree(direction => 'Sideways') is not supported; use one of 'out', 'in', 'both'"
        );
    }

    /// #415: "did you mean" names the parameter to use for a role others name
    /// differently, and never one whose type cannot take the value.
    #[test]
    fn suggestions_fit_the_value() {
        assert_eq!(
            message(call("pagerank", &[("alpha", num("0.5"))])),
            "pagerank() has no parameter 'alpha'; did you mean 'damping'? Its parameters are: \
             damping, max_iter, tol, weight, direction"
        );
        // 'dampng' is close to 'damping', but a string is no damping factor.
        assert_eq!(
            message(call("pagerank", &[("dampng", s("high"))])),
            "pagerank() has no parameter 'dampng'. Its parameters are: damping, max_iter, tol, \
             weight, direction"
        );
        assert_eq!(
            message(call("connected_components", &[("direction", s("both"))])),
            "connected_components() has no parameter 'direction'; use mode => 'weak' or \
             'strong' ('weak' ignores edge direction, 'strong' needs a path each way)"
        );
        let spec = lookup("louvain").unwrap();
        assert_eq!(
            crate::user_message(&unknown_param(spec, "sed", Some(Given::Integer), &[])),
            "louvain() has no parameter 'sed'; did you mean 'seed'? Its parameters are: weight, \
             resolution, seed, parallel, level, initial"
        );
        assert_eq!(
            crate::user_message(&unknown_param(spec, "sed", Some(Given::List), &[])),
            "louvain() has no parameter 'sed'. Its parameters are: weight, resolution, seed, \
             parallel, level, initial"
        );
    }

    /// #415, item 6: one name per role across the graph functions. A new
    /// function that calls its start nodes `start`, its step count `n` or
    /// `max_hops`, or uses a name for two kinds of value, fails here.
    #[test]
    fn one_name_per_role() {
        use super::super::generator::GENERATORS;
        use super::super::traversal::{TraversalParamType, TRAVERSALS};
        // What a value of each parameter is, NULL aside.
        let kind = |name: &str, ty: ParamType| sql_type(name, ty).trim_end_matches(" or NULL");
        let mut params: Vec<(&str, &str, &str)> = Vec::new();
        for spec in specs() {
            for p in sql_params(spec) {
                params.push((spec.name, p.name, kind(p.name, p.ty)));
            }
        }
        for spec in TRAVERSALS.iter().chain(GENERATORS) {
            for p in spec.params {
                let k = match p.ty {
                    TraversalParamType::Nodes | TraversalParamType::WeightedNodes => "node ids",
                    TraversalParamType::Node => "node id",
                    TraversalParamType::Pairs | TraversalParamType::Labels => "query",
                    TraversalParamType::Integers => "list of integers",
                    TraversalParamType::Time => "expression",
                    TraversalParamType::TimeBound => "time",
                    TraversalParamType::Wait => "number or interval",
                    TraversalParamType::Param(ty) => kind(p.name, ty),
                };
                params.push((spec.name, p.name, k));
            }
        }
        // `seed` (the algorithms' and layouts' random seed) and
        // `random_walk`'s `random_seed`, renamed apart from `seeds` (#415), are
        // one role under two names until the algorithms' name is decided.
        // `katz(alpha =>)` is the attenuation of a walk per step, the name
        // NetworkX and igraph give it there, and not PageRank's damping,
        // which NetworkX also calls alpha.
        // `k_shortest_paths(k =>)` is the k of its name, a number of paths;
        // the `k` that others write for `steps` is k-hop's.
        const SPLIT: &[(&str, &str)] = &[
            ("seed", "random_seed"),
            ("alpha", "damping"),
            ("k", "steps"),
            // `label_propagation(labels =>)` is the labels known for some
            // nodes, and `modularity(communities =>)` a division of them all.
            ("labels", "communities"),
            // The generators' `n`, `m`, `k` and `p` are the letters their
            // models are written with, G(n, p); `p` is also what others call
            // node2vec's return factor, and `n` a number of steps.
            ("n", "steps"),
            ("p", "return_factor"),
            // `sir(beta =>, gamma =>)` are the rates of infection and of
            // recovery, the letters the SIR model is written with.
            ("beta", "normalization_strength"),
            ("gamma", "resolution"),
        ];
        // `describe(nodes => 'touched')` chooses which nodes to describe;
        // `induced_edges(nodes => [...])` is the node set. Both are the nodes
        // the call is about, given two ways.
        // `k` is the letter each algorithm is known by: the k of the k
        // shortest paths, and the repulsion of a force layout.
        const TWO_KINDS: &[&str] = &["nodes", "k"];
        // A path runs from one node to another; a flow runs from a set of
        // sources to a set of targets, one id being a set of one.
        const ONE_OR_MORE: &[&str] = &["source", "target"];
        let widens =
            |k: &str, l: &str| matches!((k, l), ("node id", "node ids") | ("node ids", "node id"));
        // One kind of value per name.
        for (f, name, k) in &params {
            for (g, other, l) in &params {
                assert!(
                    name != other
                        || k == l
                        || TWO_KINDS.contains(name)
                        || (ONE_OR_MORE.contains(name) && widens(k, l)),
                    "{f}({name}) takes {k} but {g}({other}) takes {l}"
                );
            }
        }
        for (ours, others) in OTHER_NAMES {
            let kinds: Vec<&str> = params
                .iter()
                .filter(|(_, n, _)| n == ours)
                .map(|(_, _, k)| *k)
                .collect();
            assert!(!kinds.is_empty(), "no function has a parameter '{ours}'");
            // No parameter of the same kind goes by another name of the role.
            for (f, name, k) in &params {
                if SPLIT.contains(&(*name, *ours)) {
                    continue;
                }
                assert!(
                    !(others.contains(name) && kinds.contains(k)),
                    "{f}({name}) is what the other functions call '{ours}'"
                );
            }
        }
        // Each role's alternatives point to one name.
        for (i, (ours, others)) in OTHER_NAMES.iter().enumerate() {
            for (theirs, alternatives) in &OTHER_NAMES[i + 1..] {
                for name in *others {
                    assert!(
                        !alternatives.contains(name),
                        "'{name}' points to both '{ours}' and '{theirs}'"
                    );
                }
            }
        }
    }

    #[test]
    fn suggests_names() {
        assert_eq!(did_you_mean("pagerenk", names()), Some("pagerank"));
        assert_eq!(did_you_mean("closenes", names()), Some("closeness"));
        assert_eq!(did_you_mean("algorithm", names()), Some("algorithms"));
        assert_eq!(
            did_you_mean("shortest_paths", names()),
            Some("shortest_path")
        );
        assert_eq!(did_you_mean("random_walks", names()), Some("random_walk"));
        assert_eq!(did_you_mean("dijkstra", names()), None);
        assert_eq!(did_you_mean("neighbor_agg", names()), Some("neighbors_agg"));
    }

    #[test]
    fn neighbors_agg_takes_values_or_an_attribute() {
        let spec = lookup("neighbors_agg").unwrap();
        let params: Vec<&str> = sql_params(spec).map(|p| p.name).collect();
        assert_eq!(params, ["values", "direction", "attribute", "agg"]);
        assert_eq!(
            signature(spec),
            "neighbors_agg(<graph>, values => (SELECT id, value FROM ...), direction => 'out', \
             agg => 'mean')"
        );
        assert_eq!(
            call(
                "neighbors_agg",
                &[("agg", s("n_unique")), ("direction", s("both"))]
            )
            .unwrap(),
            Call::NeighborAgg {
                direction: Direction::Both,
                agg: ursa_core::algo::AggKind::NUnique
            }
        );
        assert_eq!(
            message(call("neighbors_agg", &[("agg", s("median"))])),
            "neighbors_agg(agg => 'median') is not supported; use one of 'mean', 'sum', 'min', \
             'max', 'count', 'n_unique'"
        );
    }

    #[test]
    fn there_are_no_trivial_layouts() {
        for name in ["layout_random", "layout_circle"] {
            assert!(lookup(name).is_none(), "{name} is not a function");
            assert!(names().all(|n| n != name));
            assert!(specs().all(|s| s.name != name));
        }
        for name in ["layout_fa2", "layout_fr"] {
            assert!(lookup(name).is_some(), "{name} is in SQL");
            assert!(names().any(|n| n == name));
        }
        // No suggestion leads to a removed name.
        for typo in ["layout_randm", "layout_circl"] {
            let suggestion = did_you_mean(typo, names());
            assert!(
                !matches!(suggestion, Some("layout_random" | "layout_circle")),
                "{typo}: {suggestion:?}"
            );
        }
        assert_eq!(did_you_mean("layout_frr", names()), Some("layout_fr"));
    }

    #[test]
    fn signatures_show_defaults() {
        assert_eq!(
            signature(lookup("pagerank").unwrap()),
            "pagerank(<graph>, damping => 0.85, max_iter => 100, tol => 1e-6, weight => NULL, \
             direction => 'out')"
        );
        assert_eq!(
            nested_signature(lookup("louvain").unwrap()),
            "louvain(weight => NULL, resolution => 1.0, seed => NULL, parallel => NULL, \
             level => NULL, initial => NULL)"
        );
    }

    #[test]
    fn explain_spells_the_call() {
        let pagerank = call("pagerank", &[]).unwrap();
        assert_eq!(
            display_call(&pagerank, None),
            "pagerank(damping => 0.85, max_iter => 100, tol => 1e-6, direction => 'out')"
        );
        assert_eq!(
            display_call(&pagerank, Some("w")),
            "pagerank(damping => 0.85, max_iter => 100, tol => 1e-6, weight => w, \
             direction => 'out')"
        );
        assert_eq!(
            display_call(&call("louvain", &[]).unwrap(), None),
            "louvain(resolution => 1.0, seed => NULL, parallel => NULL, level => NULL)"
        );
        assert_eq!(
            display_call(&call("triangle_count", &[]).unwrap(), None),
            "triangle_count()"
        );
    }
}
