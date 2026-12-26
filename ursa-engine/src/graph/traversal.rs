//! The traversals in SQL: `hop`, `shortest_path`, `distances`, `random_walk`,
//! `induced_edges`, `max_flow`, `max_flow_edges`, `min_cut`,
//! `node_connectivity`, `min_node_cut`, `global_min_cut`,
//! `personalized_pagerank`, `node_similarity`, `topological_sort`, `find_cycle`,
//! `longest_path`, `k_shortest_paths`, `all_shortest_paths`,
//! `bipartite_projection`, `bipartite_sets`, `max_matching`, `modularity`,
//! `community_stats`, `mixing_matrix`, `rich_club`, `dyad_census`,
//! `triad_census`, `betweenness_subset`, `edge_betweenness_subset`,
//! `group_betweenness`, `maximal_cliques`, `rewire`, `temporal_reach`,
//! `earliest_arrival`, `cascade`, `cascade_size`, `sir`,
//! `influence_maximization`, `voterank`, `closeness_top_k`,
//! `harmonic_top_k` and `brokerage_roles`.
//!
//! A traversal returns rows of its own (reached pairs, path edges, walk
//! steps), not one row per node, and some of its parameters are sets of node
//! ids rather than literals. So the traversals are not in
//! `ursa_core::catalog`, whose specs, [`ursa_core::catalog::Call`]s and
//! [`ursa_core::catalog::Evaluator`] describe per-node columns and one-row
//! statistics; they are specified here: names, defaults, checks and output
//! columns, one name per role (#415). `tests/parity.rs` holds `hop`,
//! `shortest_path` and `random_walk` to a recorded reference fixture.
//!
//! The literal parameters use the catalog's [`ParamType`]s and are checked by
//! the catalog's rules (a count is a non-negative integer below 2^32, a seed a
//! non-negative integer or NULL, a direction one of the listed names). The
//! node-id parameters are planned by the relation planner as child plans of
//! the traversal node (see `relation`), and their values are cast to the
//! graph's id type: literals as they are planned, a subquery's values when
//! the node runs ([`not_node_ids`] words the error for both).
//!
//! The kernels are `ursa_core::algo`'s. `hop` names its columns `(seed, id,
//! distance)` (#328).
//!
//! A literal node id that names no node of the graph is an error (#416):
//! `hop(seeds =>): 99 is not a node of graph 'pg'`. Ids from a subquery are
//! the data's, so one that is not a node is skipped, and a notice says how
//! many were ([`TraversalSpec::strict_ids`]; `induced_edges`, whose node set
//! may name anything, skips them always, and says so only when none is a
//! node). A call given no node at all, NULL or an empty list or query, returns
//! what it does for an empty set, and a notice says that none was given
//! ([`Traversal::without`], URSA-244).
//!
//! `tests/traversals.rs` holds `induced_edges` (#432) to the join it stands
//! for, and `distances` (URSA-128), the distance from one source to every
//! node it reaches, to NetworkX's values; `max_flow` and `min_cut`
//! (URSA-130) are the maximum flow between two nodes and the edges that
//! bound it, and `max_flow_edges` the flow on each edge. `topological_sort`,
//! `find_cycle` and `longest_path` (URSA-183) are for dependency graphs: the
//! first and last need a graph without cycles, and are an error on any other.
//! `k_shortest_paths` and `all_shortest_paths` (URSA-184) return several paths
//! in `shortest_path`'s columns, `path` numbering them.
//! `bipartite_projection`, `bipartite_sets` and `max_matching` (URSA-186) are
//! for two-mode graphs; the last two are an error on a graph that is not
//! bipartite.
//!
//! `node_similarity`'s (URSA-181) node parameters are optional: one not given,
//! or NULL, is a child plan of no rows, and [`Traversal::given`] tells the
//! call which were, as an empty `seeds` is not the same as none.
//!
//! `modularity` and `community_stats` (URSA-182) read a label per node, a
//! child plan of two columns whose second may be of any type
//! ([`NodeLabels`]), and score that division of the graph.
//!
//! `mixing_matrix` and `rich_club` (URSA-190) are statistics of the whole
//! graph with several rows, a shape the catalog does not have, and the first
//! returns values of the type it was given. `mixing_matrix` reads a value per
//! node as `modularity` reads its labels, from a query (`values`) or from an
//! expression over the graph's node table (`attribute`), which the relation
//! planner turns into that query. `assortativity`, one row of one number, stays
//! in the catalog, whose functions can take node values already
//! (`robustness`).
//!
//! `min_node_cut`, `node_connectivity` and `global_min_cut` (URSA-188) are the
//! other minimum cuts: of nodes between two sets, whose size is what
//! `node_connectivity` returns, as `max_flow` is what `min_cut` adds up to;
//! and of edges, between any two parts of the whole graph. The last takes no
//! nodes, but an excluded node must not count as a part of its own, and a
//! catalog kernel is not told of one.
//!
//! `dyad_census` and `triad_census` (URSA-189) are whole-graph statistics of
//! several rows too, one per type of pair or triple, always all of them.
//!
//! `betweenness_subset`, `edge_betweenness_subset` and `group_betweenness`
//! (URSA-192) are betweenness of the paths between two sets of nodes, and of
//! a set taken as one. They are here, not options of the catalog's
//! `betweenness`, because a catalog call is a few literals that key a memo
//! and can be nested in `algorithms()`, and has no node sets.
//!
//! `maximal_cliques` (URSA-187) returns a row per clique and member, neither
//! per node nor per edge, so it is here too. Past its `max_cliques` it is an
//! error, not a part of the answer with a notice: which cliques a part holds
//! would mean nothing, and the largest could be missing.
//!
//! `rewire` (URSA-194) returns the edges of another graph: this one's with
//! their ends swapped at random. A call without a seed draws one when it is
//! planned, as the generators do ([`super::generator`]), so the plan names the
//! one graph it stands for. With `copies` it is several, numbered in a first
//! column that the call has only then ([`Traversal::schema`]).
//!
//! `temporal_reach` and `earliest_arrival` (URSA-197) read a time per edge row
//! as other functions read a weight: an expression over the edge table, whose
//! values may be numbers, dates, timestamps or times of day and come back in
//! their own type ([`OutputType::Time`]). The constants they are compared
//! with ([`TraversalParamType::TimeBound`], [`TraversalParamType::Wait`]) are
//! of that type, so the relation planner reads them once it knows it
//! ([`super::times`]) and gives them to [`Traversal::set_constant`]. One that
//! comes from a query, or from the row of a `LATERAL` join, is a child of the
//! node instead, read and given to it when the call runs (URSA-232).
//!
//! `cascade`, `cascade_size`, `sir` and `influence_maximization` (URSA-198)
//! simulate something moving through the graph, from seeds or to find them;
//! the first and the last draw the same edges for one seed. `voterank` ranks
//! spreaders without a simulation, and returns only those it elects.
//!
//! `closeness_top_k` and `harmonic_top_k` (URSA-218) return the first rows of
//! the catalog's `closeness` and `harmonic`, ordered, without scoring every
//! node. They are not an option of those, whose rows are one per node.
//!
//! `brokerage_roles` (URSA-232) returns a row per node, but reads a group per
//! node as `modularity` reads its communities, so it is here.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use datafusion::arrow::array::{Array, ArrayRef, AsArray, Float64Array, Int64Array};
use datafusion::arrow::array::{StringArray, UInt32Array};
use datafusion::arrow::buffer::{NullBuffer, ScalarBuffer};
use datafusion::arrow::compute::{cast, take};
use datafusion::arrow::datatypes::{DataType, Field, Float64Type, Schema};
use datafusion::arrow::error::ArrowError;
use datafusion::arrow::record_batch::RecordBatch;
use datafusion::arrow::row::{Row, RowConverter, SortField};
use datafusion::common::ScalarValue;
use datafusion::error::{DataFusionError, Result};
use ursa_core::algo::{
    all_shortest_paths, betweenness_subset, bipartite_projection, bipartite_sets, brokerage_roles,
    cascade, cascade_sizes, closeness_top_k, community_totals, distances_from_set_masked,
    dyad_census, earliest_arrival, edge_betweenness_subset, edge_rows, find_cycle, global_min_cut,
    group_betweenness, harmonic_top_k, induced_edges, influence_maximization,
    k_hop_distances_masked, k_hop_from_set_masked, k_shortest_paths, longest_path,
    max_flow_between, max_flow_edges_between, max_flow_value_between, max_matching,
    max_matching_between, maximal_cliques, min_node_cut, mixing_matrix, nearest_seeds_masked,
    node_similarity, pair_similarity, personalized_pagerank, personalized_pagerank_per_seed,
    random_walk_with, rewire_copies, rich_club, shortest_path_masked,
    shortest_path_weighted_with_cost_masked, sir, symmetric_view, symmetric_view_weighted,
    temporal_reach, topological_sort, triad_census, undirected_edge_rows, voterank, without_nodes,
    Chance, Cyclic, FlowError, NotBipartite, OutOfMemory, PageRankParams, ProjectionMetric,
    RewireEdges, SimilarityLimits, SimilarityMetric, Timetable, TooManyCliques, WalkOptions,
    GLOBAL_CUT_MAX_WORK, TRIADS,
};
use ursa_core::algo::{brokerage_roles_by_chance, RolesByChance};
use ursa_core::catalog::{
    direction_name, parse_direction, Caveat, Expected, ParamType, Range, Value, ALL_DIRECTIONS,
};
use ursa_core::{Direction, EdgeMask, IdMap, Topology};

use super::exclude::Masked;
use super::exec::sql_text;
use super::functions::{
    direction_arg, expected_text, plan, range_text, sql_value, takes, unknown_param_text, Given,
    Literal, VALUES_QUERY,
};
use super::id_batches::{as_type, concat_wide, Column, GraphRows, Ids};
use super::projection::Columns;
use super::provenance;
use super::times;

/// What a traversal parameter takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TraversalParamType {
    /// Node ids: a list literal (`[0, 1]`), a scalar subquery returning one
    /// column (`(SELECT id FROM ...)`), or one id.
    Nodes,
    /// One node id: a literal or a scalar subquery returning at most one row.
    Node,
    /// Node ids, as [`TraversalParamType::Nodes`], or a query of two columns,
    /// the ids then a non-negative weight for each
    /// ([`WEIGHTED_NODES_QUERY`]).
    WeightedNodes,
    /// Pairs of node ids: a subquery returning two columns
    /// (`(SELECT a, b FROM ...)`).
    Pairs,
    /// A label for each node: a subquery returning two columns, node ids then
    /// labels of any type (`(SELECT id, louvain FROM louvain(g))`).
    Labels,
    /// A list of non-negative integers, `[100, 50]` (a generator's block
    /// sizes).
    Integers,
    /// A time per edge: an expression over the edge table
    /// ([`super::times`]).
    Time,
    /// One value of the type of the edges' times, one end of the window of
    /// the edges a path may take: a constant, or a query of one value.
    TimeBound,
    /// One length of time, given as a [`Self::TimeBound`] is: a number, or an
    /// interval where the times are dates or timestamps.
    Wait,
    /// A literal or a weight expression, as a catalog function's parameter.
    Param(ParamType),
}

/// One parameter of a traversal, besides the graph.
#[derive(Debug, Clone, Copy)]
pub struct TraversalParam {
    pub name: &'static str,
    pub ty: TraversalParamType,
    /// The value when the argument is not given; `None` if it must be given.
    pub default: Option<Value>,
    /// The numbers a numeric parameter accepts, as a catalog function's
    /// ([`Range`]); [`Range::ANY`] otherwise.
    pub range: Range,
    /// One line on what it does.
    pub doc: &'static str,
}

impl TraversalParam {
    /// The parameter, accepting only numbers in `range`.
    pub(super) const fn within(mut self, range: Range) -> TraversalParam {
        self.range = range;
        self
    }

    /// Whether the parameter is a node id, or a set of them or of pairs of
    /// them.
    pub fn takes_nodes(&self) -> bool {
        self.columns() > 0
    }

    /// How many columns the parameter's child plan has, of node ids (and
    /// their labels, for [`TraversalParamType::Labels`]): 0 for a parameter
    /// that takes none. The fewest, where it may have a column more
    /// ([`Self::columns_given`]).
    pub fn columns(&self) -> usize {
        match self.ty {
            TraversalParamType::Nodes
            | TraversalParamType::WeightedNodes
            | TraversalParamType::Node => 1,
            TraversalParamType::Pairs | TraversalParamType::Labels => 2,
            TraversalParamType::Integers
            | TraversalParamType::Time
            | TraversalParamType::TimeBound
            | TraversalParamType::Wait
            | TraversalParamType::Param(_) => 0,
        }
    }

    /// How many columns are read of a child plan that has `given`:
    /// [`Self::columns`], and the weights of
    /// [`TraversalParamType::WeightedNodes`] if they are there.
    pub fn columns_given(&self, given: usize) -> usize {
        match (self.ty, given) {
            (TraversalParamType::WeightedNodes, 2) => 2,
            _ => self.columns(),
        }
    }

    /// Whether the parameter can take an argument shaped `given`: node ids
    /// are a list (for several), a query, an id or an expression.
    pub fn takes(&self, given: Given) -> bool {
        match self.ty {
            TraversalParamType::Nodes | TraversalParamType::WeightedNodes => {
                given != Given::Number && given != Given::Boolean
            }
            TraversalParamType::Node => {
                !matches!(given, Given::Number | Given::Boolean | Given::List)
            }
            TraversalParamType::Pairs | TraversalParamType::Labels => given == Given::Query,
            TraversalParamType::Integers => given == Given::List,
            TraversalParamType::Time => matches!(given, Given::Expression | Given::Null),
            TraversalParamType::TimeBound => !matches!(given, Given::List | Given::Boolean),
            TraversalParamType::Wait => {
                !matches!(given, Given::List | Given::Boolean | Given::String)
            }
            TraversalParamType::Param(ty) => takes(self.name, ty, given),
        }
    }

    /// Whether the parameter is the weight expression.
    pub fn is_weight(&self) -> bool {
        self.ty == TraversalParamType::Param(ParamType::Weight)
    }

    /// Whether the parameter is the edges' times, or a constant they are
    /// compared with.
    pub fn is_time(&self) -> bool {
        matches!(
            self.ty,
            TraversalParamType::Time | TraversalParamType::TimeBound | TraversalParamType::Wait
        )
    }

    /// Whether the parameter is an expression over the graph's node table,
    /// the other way to give a parameter of labels.
    pub fn is_attribute(&self) -> bool {
        self.ty == TraversalParamType::Param(ParamType::Attribute)
    }

    /// What messages call what a node is given by a
    /// [`TraversalParamType::Labels`]: a label, a value for
    /// `values` or a group for `groups`.
    pub fn label_word(&self) -> &'static str {
        match self.name {
            "values" => "value",
            "groups" => "group",
            _ => "label",
        }
    }

    /// The form of a [`TraversalParamType::Labels`] argument, for messages.
    pub fn labels_query(&self) -> &'static str {
        match self.name {
            "values" => VALUES_QUERY,
            _ => LABELS_QUERY,
        }
    }

    /// The parameter as a signature shows it: its default, or a placeholder
    /// for a required one.
    pub fn shown_default(&self) -> String {
        match (self.default, self.ty) {
            // `values`, which `attribute` can stand in for.
            (_, TraversalParamType::Labels) => self.labels_query().to_string(),
            (Some(v), _) => sql_value(&v),
            // A flow's ends and a distance's source are one node, or several
            // (URSA-164, URSA-180).
            (None, TraversalParamType::Nodes) if matches!(self.name, "source" | "target") => {
                "<id>".to_string()
            }
            (None, TraversalParamType::Nodes | TraversalParamType::WeightedNodes) => {
                "[<id>, ...]".to_string()
            }
            (None, TraversalParamType::Node) => "<id>".to_string(),
            (None, TraversalParamType::Pairs) => PAIRS_QUERY.to_string(),
            (None, TraversalParamType::Integers) => "[<integer>, ...]".to_string(),
            (None, TraversalParamType::Time) => "<column>".to_string(),
            (None, TraversalParamType::Param(ParamType::Float)) => "<number>".to_string(),
            (None, _) => "<integer>".to_string(),
        }
    }
}

/// The type of a traversal's output column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputType {
    /// A node id, of the graph's id type (`Int64` or `Utf8`).
    Id,
    /// A label the call was given, of its query's type
    /// ([`TraversalParamType::Labels`]).
    Label,
    /// A time, of the type of the edges' times the call was given
    /// ([`TraversalParamType::Time`]).
    Time,
    /// The name of what the row counts (`triad_census`' `triad`).
    Utf8,
    Int64,
    Float64,
}

impl OutputType {
    /// The Arrow type, for a graph whose node ids are `id_type` and a call
    /// given labels or times of type `given_type`.
    pub fn data_type(&self, id_type: &DataType, given_type: Option<&DataType>) -> DataType {
        match self {
            OutputType::Id => id_type.clone(),
            OutputType::Label | OutputType::Time => given_type.cloned().unwrap_or(DataType::Null),
            OutputType::Utf8 => DataType::Utf8,
            OutputType::Int64 => DataType::Int64,
            OutputType::Float64 => DataType::Float64,
        }
    }
}

/// One output column of a traversal.
#[derive(Debug, Clone, Copy)]
pub struct TraversalOutput {
    pub name: &'static str,
    pub ty: OutputType,
    /// What the column is, as its field's `ursa.role` says (see
    /// [`super::provenance`]); `None` for a column with no role.
    pub role: Option<&'static str>,
    /// Whether the column can be null: `distances`' `predecessor`, null for a
    /// source, and a score of communities that is undefined.
    pub nullable: bool,
}

/// One traversal.
#[derive(Debug)]
pub struct TraversalSpec {
    pub name: &'static str,
    /// One line on what it returns.
    pub summary: &'static str,
    /// The NetworkX call it matches, as `docs/semantics.md` pins it.
    pub networkx: Option<&'static str>,
    /// The parameters besides the graph, in SQL's order: the node ids first.
    pub params: &'static [TraversalParam],
    pub outputs: &'static [TraversalOutput],
    /// Whether a literal node id that is not a node of the graph is an error
    /// (#416). Ids from a subquery are skipped either way, with a notice.
    pub strict_ids: bool,
}

impl TraversalSpec {
    /// The parameter called `name`.
    pub fn param(&self, name: &str) -> Option<&'static TraversalParam> {
        let params: &'static [TraversalParam] = self.params;
        params.iter().find(|p| p.name == name)
    }

    /// The parameters that take node ids, in order: each is one child plan of
    /// the traversal node.
    pub fn node_params(&self) -> impl Iterator<Item = &'static TraversalParam> {
        let params: &'static [TraversalParam] = self.params;
        params.iter().filter(|p| p.takes_nodes())
    }

    /// The directions the traversal accepts; empty for one without a
    /// `direction` parameter.
    pub fn directions(&self) -> &'static [&'static str] {
        self.params
            .iter()
            .find_map(|p| match p.ty {
                TraversalParamType::Param(ParamType::Direction(d)) => Some(d),
                _ => None,
            })
            .unwrap_or(&[])
    }

    /// Whether the traversal takes a `weight`.
    pub fn weighted(&self) -> bool {
        self.params.iter().any(TraversalParam::is_weight)
    }

    /// Whether the traversal takes the edges' times.
    pub fn takes_times(&self) -> bool {
        self.params.iter().any(TraversalParam::is_time)
    }

    /// Every column a call can have, in the order a call gives them, each with
    /// what a call must be given to have it (`None`: every call has it), as
    /// `ursa_functions()` lists them. [`Traversal::outputs`] and
    /// [`Traversal::schema`] give a call's own.
    pub fn listed_outputs(&self) -> Vec<(TraversalOutput, Option<&'static str>)> {
        let (all, given) = match self.name {
            "personalized_pagerank" => (PER_SEED_PAGERANK, "with per_seed => true"),
            "brokerage_roles" => (EXPECTED_BROKERAGE, "with expected => true"),
            // Its spec has the column that `copies` adds.
            "rewire" => {
                let listed = self.outputs.iter();
                return listed
                    .map(|o| (*o, (o.name == "copy").then_some("with copies")))
                    .collect();
            }
            _ => (self.outputs, ""),
        };
        all.iter()
            .map(|o| {
                let always = self.outputs.iter().any(|own| own.name == o.name);
                (*o, (!always).then_some(given))
            })
            .collect()
    }

    /// The schema of the columns `outputs`, a call's own
    /// ([`Traversal::outputs`]), over `graph`, whose node ids are `id_type` and
    /// whose nodes are the keys of the vertex table `vertices` (its element
    /// name), if it has one, and whose edges are the edge table `edges`.
    /// `given_type` is the type of the labels or the times the call was
    /// given, if it takes them.
    /// Each field says what it is ([`super::provenance`]): a node key
    /// carries the vertex table as its label, an edge row the edge table.
    pub fn schema(
        outputs: &[TraversalOutput],
        graph: &str,
        vertices: Option<&str>,
        edges: &str,
        id_type: &DataType,
        given_type: Option<&DataType>,
    ) -> Schema {
        Schema::new(
            outputs
                .iter()
                .map(|o| {
                    let field = Field::new(o.name, o.ty.data_type(id_type, given_type), o.nullable);
                    let label = match (o.ty, o.role) {
                        (OutputType::Id, _) => vertices,
                        (_, Some(provenance::ROLE_EDGE)) => Some(edges),
                        _ => None,
                    };
                    match o.role {
                        Some(role) => provenance::field(field, role, graph, label),
                        None => field,
                    }
                })
                .collect::<Vec<_>>(),
        )
    }

    /// `hop(<graph>, seeds => [<id>, ...], steps => 1, direction => 'out',
    /// per_seed => true)`: the call with every parameter at its default, for messages.
    /// `attribute`, the alternative to `values`, is left out. A generator has
    /// no graph.
    pub fn signature(&self) -> String {
        let mut parts = match super::generator::lookup(self.name) {
            Some(_) => vec![],
            None => vec!["<graph>".to_string()],
        };
        parts.extend(
            self.params
                .iter()
                .filter(|p| !p.is_attribute())
                .map(|p| format!("{} => {}", p.name, p.shown_default())),
        );
        format!("{}({})", self.name, parts.join(", "))
    }
}

pub(super) const fn param(
    name: &'static str,
    ty: TraversalParamType,
    default: Option<Value>,
    doc: &'static str,
) -> TraversalParam {
    TraversalParam {
        name,
        ty,
        default,
        range: Range::ANY,
        doc,
    }
}

pub(super) const fn out(
    name: &'static str,
    ty: OutputType,
    role: Option<&'static str>,
) -> TraversalOutput {
    TraversalOutput {
        name,
        ty,
        role,
        nullable: false,
    }
}

/// [`out`], of a column that can be null.
const fn nullable(
    name: &'static str,
    ty: OutputType,
    role: Option<&'static str>,
) -> TraversalOutput {
    let mut o = out(name, ty, role);
    o.nullable = true;
    o
}

const DIRECTION: TraversalParam = param(
    "direction",
    TraversalParamType::Param(ParamType::Direction(ALL_DIRECTIONS)),
    Some(Value::Str("out")),
    "Follow out-edges, in-edges, or both (the undirected view).",
);

/// The direction of a function over a directed acyclic graph, where an edge
/// read both ways would be a cycle.
const DAG_DIRECTION: TraversalParam = param(
    "direction",
    TraversalParamType::Param(ParamType::Direction(&["out", "in"])),
    Some(Value::Str("out")),
    "'out': an edge's source comes before its destination (source is needed by destination). \
     'in': its destination comes first (source depends on destination).",
);
/// The form of a `pairs =>` argument, for messages.
pub const PAIRS_QUERY: &str = "(SELECT a, b FROM ...)";

/// The form of a `communities =>` argument, for messages.
pub const LABELS_QUERY: &str = "(SELECT id, label FROM ...)";

/// The two-column form of a `seeds =>` that takes weights, for messages.
pub const WEIGHTED_NODES_QUERY: &str = "(SELECT id, weight FROM ...)";

/// Every traversal.
pub static TRAVERSALS: &[TraversalSpec] = &[
    TraversalSpec {
        name: "hop",
        summary: "The nodes within steps of each seed: one (seed, id, distance) row per seed \
                  and node reached, distance the fewest steps from the seed to it. A seed is not \
                  its own row, and a repeated seed counts once. With per_seed => false the \
                  seeds act as one source, in one search however many they are: one row per \
                  node reached, distance the fewest steps from any seed and seed the nearest \
                  one (of several, the first in the graph's node order); no seed is a row, not \
                  even one another seed reaches. The rows come in no particular order; use \
                  ORDER BY for one.",
        networkx: Some(
            "nx.single_source_shortest_path_length(G, seed, cutoff=steps), the seed left out \
             (in: on G.reverse(); both: on U); per_seed => false: \
             nx.multi_source_dijkstra_path_length(G, seeds, cutoff=steps, weight=None), the \
             seeds left out",
        ),
        params: &[
            param(
                "seeds",
                TraversalParamType::Nodes,
                None,
                "The nodes to start from: a list, a query of one column, or one id.",
            ),
            param(
                "steps",
                TraversalParamType::Param(ParamType::Count),
                Some(Value::UInt(1)),
                "How many steps to take.",
            ),
            DIRECTION,
            param(
                "per_seed",
                TraversalParamType::Param(ParamType::Bool),
                Some(Value::Bool(true)),
                "Whether each seed is searched from on its own; false reads the seeds as one \
                 source, one row per node reached.",
            ),
        ],
        outputs: &[
            out("seed", OutputType::Id, Some(provenance::ROLE_SEED)),
            out("id", OutputType::Id, Some(provenance::ROLE_NODE)),
            out(
                "distance",
                OutputType::Int64,
                Some(provenance::ROLE_DISTANCE),
            ),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "shortest_path",
        summary: "One shortest path from source to target: one row per edge, in order, with its \
                  0-based position (step) and the cost from source to its end. No path, no \
                  rows; nor when source is target, as a path of no edges has no edge rows (to \
                  ask whether a path exists, use GRAPH_TABLE and path_length(p)).",
        networkx: Some(
            "nx.shortest_path(G, source, target) (weighted: nx.dijkstra_path(G, source, target, \
             weight=...))",
        ),
        params: &[
            param(
                "source",
                TraversalParamType::Node,
                None,
                "The node the path starts at: an id, or a query of one value.",
            ),
            param(
                "target",
                TraversalParamType::Node,
                None,
                "The node the path ends at: an id, or a query of one value.",
            ),
            param(
                "weight",
                TraversalParamType::Param(ParamType::Weight),
                Some(Value::Null),
                "A non-negative weight per edge for the least-cost path; null is the fewest \
                 edges.",
            ),
            DIRECTION,
        ],
        outputs: &[
            out("src", OutputType::Id, Some(provenance::ROLE_SRC)),
            out("dst", OutputType::Id, Some(provenance::ROLE_DST)),
            out("step", OutputType::Int64, Some(provenance::ROLE_STEP)),
            out("cost", OutputType::Float64, None),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "distances",
        summary: "The distance from source to every node it reaches: one (id, distance, hops, \
                  predecessor) row per node, the source included at distance 0. distance is \
                  the least total weight of a path, or without a weight its number of edges; \
                  hops is the number of edges on the path chosen and predecessor the node \
                  before the last (NULL for the source). Of several shortest paths, the one of \
                  fewest edges, then the one whose predecessor comes first in the graph's node \
                  order. Several sources act as one: each is a row at distance 0 and every \
                  other node is measured from the nearest, which its predecessors lead back to. \
                  A node not reached, or farther than max_distance, has no row. Rows \
                  are ordered by distance, then hops.",
        networkx: Some(
            "nx.single_source_dijkstra_path_length(G, source, cutoff=max_distance, \
             weight=...) (unweighted: nx.single_source_shortest_path_length; several sources: \
             nx.multi_source_dijkstra_path_length)",
        ),
        params: &[
            param(
                "source",
                TraversalParamType::Nodes,
                None,
                "The node to measure from: an id, or several (a list or a query of one column) \
                 read as one source, each node measured from the nearest.",
            ),
            param(
                "weight",
                TraversalParamType::Param(ParamType::Weight),
                Some(Value::Null),
                "A non-negative weight per edge, summed along a path; null counts the edges.",
            ),
            DIRECTION,
            param(
                "max_distance",
                TraversalParamType::Param(ParamType::OptionalFloat),
                Some(Value::Null),
                "The farthest distance to return, inclusive; null is no limit.",
            )
            .within(Range::at_least(0.0)),
        ],
        outputs: &[
            out("id", OutputType::Id, Some(provenance::ROLE_NODE)),
            // A per-node number, as an algorithm's: `hop`'s distance role is
            // a whole number of steps from a seed.
            out(
                "distance",
                OutputType::Float64,
                Some(provenance::ROLE_METRIC),
            ),
            out("hops", OutputType::Int64, None),
            TraversalOutput {
                nullable: true,
                ..out("predecessor", OutputType::Id, None)
            },
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "random_walk",
        summary: "Random walks from each seed: one (walk_id, step, id, start) row per step, step \
                  0 the seed and start the seed its walk began at. A repeated seed counts once: walks_per_node is how many walks start at \
                  each. Each step follows one of the node's edges, an out-edge unless direction \
                  says otherwise, all as likely, or with a weight in proportion to it; parallel \
                  edges add up and an edge of weight 0 is never taken. return_factor and \
                  in_out_factor are node2vec's p and q: from node v, reached from t, a step to x \
                  weighs the edge's weight times 1 / return_factor if x is t, 1 if x is a \
                  neighbour of t (one the walk could step to from t: t -> x for 'out', x -> t \
                  for 'in', either for 'both', whatever its weight), and 1 / in_out_factor \
                  otherwise. With restart, each step \
                  jumps back to the seed with that probability instead: a row like any other, \
                  whose id is the seed, after which the walk has no previous node. A walk stops \
                  early at a node with no edge to follow. For GDS's gds.randomWalk, igraph's \
                  random_walk(weights=, mode=) and node2vec.",
        networkx: None,
        params: &[
            param(
                "seeds",
                TraversalParamType::Nodes,
                None,
                "The nodes to start walks at: a list, a query of one column, or one id.",
            ),
            param(
                "steps",
                TraversalParamType::Param(ParamType::Count),
                None,
                "How many steps each walk takes at most.",
            ),
            param(
                "walks_per_node",
                TraversalParamType::Param(ParamType::Count),
                Some(Value::UInt(1)),
                "How many walks start at each seed.",
            ),
            param(
                "random_seed",
                TraversalParamType::Param(ParamType::Seed),
                Some(Value::Null),
                "Seed for the deterministic random stream; null is a fixed default.",
            ),
            param(
                "weight",
                TraversalParamType::Param(ParamType::Weight),
                Some(Value::Null),
                "A non-negative weight per edge: a step takes an edge with probability in \
                 proportion to it; null makes every edge as likely.",
            ),
            DIRECTION,
            param(
                "return_factor",
                TraversalParamType::Param(ParamType::Float),
                Some(Value::Float(1.0)),
                "node2vec's p: above 1, a walk steps straight back to the node it came from less \
                 often; below 1, more often.",
            )
            .within(Range::above(0.0)),
            param(
                "in_out_factor",
                TraversalParamType::Param(ParamType::Float),
                Some(Value::Float(1.0)),
                "node2vec's q: above 1, a walk stays nearer the node it came from; below 1, it \
                 moves away, to nodes that are not its neighbours, more often.",
            )
            .within(Range::above(0.0)),
            param(
                "restart",
                TraversalParamType::Param(ParamType::Float),
                Some(Value::Float(0.0)),
                "Probability that a step jumps back to the walk's seed instead of following an \
                 edge.",
            )
            .within(Range::at_least_below(0.0, 1.0)),
        ],
        outputs: &[
            out("walk_id", OutputType::Int64, Some(provenance::ROLE_WALK)),
            out("step", OutputType::Int64, Some(provenance::ROLE_STEP)),
            out("id", OutputType::Id, Some(provenance::ROLE_NODE)),
            // No role: with a seed's, the graph view would draw each row as
            // an edge from the start, not the nodes walked.
            out("start", OutputType::Id, None),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "induced_edges",
        summary: "The graph's edges whose two ends are both in nodes: one (src, dst, edge) row \
                  per edge, in the direction the graph stores it, edge its row in the edge \
                  table. Read from the index, in time proportional to the nodes' degrees. \
                  Parallel edges are separate rows; rows are ordered by edge.",
        networkx: Some("G.subgraph(nodes).edges()"),
        params: &[param(
            "nodes",
            TraversalParamType::Nodes,
            None,
            "The nodes whose edges to return: a list, a query of one column, or one id.",
        )],
        outputs: &[
            out("src", OutputType::Id, Some(provenance::ROLE_SRC)),
            out("dst", OutputType::Id, Some(provenance::ROLE_DST)),
            out("edge", OutputType::Int64, Some(provenance::ROLE_EDGE)),
        ],
        strict_ids: false,
    },
    TraversalSpec {
        name: "max_flow",
        summary: "The maximum flow from source to target: one row, max_flow, the most that can \
                  be sent when every edge carries at most its capacity. Without a capacity each \
                  edge carries 1, so the flow is the number of paths that share no edge. \
                  Parallel edges add their capacities; a self-loop carries nothing. min_cut \
                  gives the edges that limit it, max_flow_edges the flow on each edge. With direction 'both' an edge carries up to its \
                  capacity either way. No row if source or target is not in the graph. \
                  Several sources or targets act as one: the flow may leave any source and \
                  reach any target. With max_steps, only paths of at most that many edges carry \
                  flow (1: direct edges; 2: also through one other node; 3: through two). From 4 \
                  on that is a linear program, solved exactly, and the flow can be a fraction \
                  when every capacity is whole; one too large to solve is an error.",
        networkx: Some(
            "nx.maximum_flow_value(G, source, target, capacity=...) (both: on U, a row each \
             way between two nodes adding up)",
        ),
        params: FLOW_PARAMS,
        outputs: &[out(
            "max_flow",
            OutputType::Float64,
            Some(provenance::ROLE_METRIC),
        )],
        strict_ids: true,
    },
    TraversalSpec {
        name: "max_flow_edges",
        summary: "A maximum flow from source to target, edge by edge: one (src, dst, edge, \
                  capacity, flow) row per edge that carries flow, edge its row in the edge \
                  table, ordered by edge. src and dst are the edge's ends the way the flow \
                  runs: as stored for direction 'out', reversed for 'in', and for 'both' \
                  whichever way the edge's net flow goes. Each flow is above 0 and at most the \
                  capacity; what enters a node leaves it, except at source and target; the \
                  flows out of source sum to max_flow. No edge carries flow both ways and no \
                  cycle of edges carries flow, so every row is on a route from source to \
                  target. Many flows are maximum; this is one, the same every run. Takes \
                  several sources or targets and max_steps as max_flow does; within max_steps, \
                  each path's edges carry its flow, filled in edge order. From max_steps => 4 \
                  on, flows can be fractions, a cycle can carry flow, and for 'both' an edge \
                  used each way is two rows, together within its capacity.",
        networkx: Some(
            "nx.maximum_flow(G, source, target, capacity=...)[1]: its positive entries (the \
             flow is maximum, the split among edges may differ)",
        ),
        params: FLOW_PARAMS,
        outputs: &[
            out("src", OutputType::Id, Some(provenance::ROLE_SRC)),
            out("dst", OutputType::Id, Some(provenance::ROLE_DST)),
            out("edge", OutputType::Int64, Some(provenance::ROLE_EDGE)),
            out("capacity", OutputType::Float64, None),
            out("flow", OutputType::Float64, None),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "min_cut",
        summary: "A minimum cut between source and target: the edges whose removal leaves no \
                  path from source to target, of least total capacity. One (src, dst, edge, \
                  capacity) row per edge, in the direction the graph stores it, edge its row in \
                  the edge table; rows are ordered by edge, and their capacities sum to \
                  max_flow. Of the minimum cuts, the one nearest the target, as NetworkX picks \
                  it: its edges enter the nodes that still reach the target once the maximum \
                  flow is sent. Edges of capacity 0 that cross it are rows too. Takes several \
                  sources or targets and max_steps as max_flow does; within max_steps => 2, the \
                  cut is the direct edges and, for each node in between, the edges on its \
                  lighter side (the side nearer the target on a tie); within 3, the cut nearest \
                  the target of the flow over paths of at most three edges. From 4 on the edges \
                  that break every such path are a different, NP-hard problem: an error.",
        networkx: Some(
            "nx.minimum_cut(G, source, target, capacity=...): the edges from its first set to \
             its second",
        ),
        params: FLOW_PARAMS,
        outputs: &[
            out("src", OutputType::Id, Some(provenance::ROLE_SRC)),
            out("dst", OutputType::Id, Some(provenance::ROLE_DST)),
            out("edge", OutputType::Int64, Some(provenance::ROLE_EDGE)),
            out("capacity", OutputType::Float64, None),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "node_connectivity",
        summary: "How many nodes must go to cut source off from target: one row, \
                  node_connectivity, the fewest nodes other than source and target whose \
                  removal leaves no path from source to target. It is also the number of paths \
                  from source to target that share no node in between, as max_flow without a \
                  capacity is the number that share no edge; min_node_cut gives the nodes. 0 if \
                  there is no path. Takes several sources or targets, which act as one: the cut \
                  separates every source from every target. An edge from a source straight to a \
                  target is an error, as no node is in between. No row if source or target is \
                  not in the graph.",
        networkx: Some(
            "nx.node_connectivity(G, source, target) where no edge joins them (both: on U)",
        ),
        params: NODE_CUT_PARAMS,
        outputs: &[out(
            "node_connectivity",
            OutputType::Int64,
            Some(provenance::ROLE_METRIC),
        )],
        strict_ids: true,
    },
    TraversalSpec {
        name: "min_node_cut",
        summary: "A minimum node cut between source and target: the fewest nodes, other than \
                  source and target, whose removal leaves no path from source to target. One \
                  (id) row per node, in the graph's node order; as many as node_connectivity, \
                  and none if there is no path. Of the minimum cuts, the one nearest the target, \
                  as for min_cut. Takes several sources or targets, which act as one: the cut \
                  separates every source from every target, and none of them is in it. An edge \
                  from a source straight to a target is an error, as no node is in between.",
        networkx: Some(
            "nx.minimum_node_cut(G, source, target): the same size, which nodes may differ \
             (both: on U; empty where an edge joins them)",
        ),
        params: NODE_CUT_PARAMS,
        outputs: &[out("id", OutputType::Id, Some(provenance::ROLE_NODE))],
        strict_ids: true,
    },
    TraversalSpec {
        name: "global_min_cut",
        summary: "The minimum cut of the whole graph, reading edges as undirected: the lightest \
                  set of edges whose removal splits it in two (Stoer-Wagner). One (id, side, \
                  cut_weight) row per node, in the graph's node order: side is 0 for the first \
                  node and the nodes on its side, 1 for the others, and cut_weight, the same in \
                  every row, the total weight of the edges between the sides. Without a weight \
                  that is their number, the graph's edge connectivity: how many edges must fail \
                  before it falls apart. Every row is an edge, so parallel and reciprocal rows \
                  add up, as in min_cut with direction 'both'; a self-loop is in no cut. A graph \
                  in several components has a cut of 0, the first node's component against the \
                  rest. Several cuts can be minimum; this is one, the same every run. A graph of \
                  one node has no cut: cut_weight is NULL. A very large graph with no lightly \
                  connected part can take too long, and is an error.",
        networkx: Some(
            "nx.stoer_wagner(U, weight=...), each edge of U weighing the sum of the rows between \
             its ends: the same weight, the sides may differ (NetworkX raises on a graph in \
             several components)",
        ),
        params: &[param(
            "weight",
            TraversalParamType::Param(ParamType::Weight),
            Some(Value::Null),
            "A non-negative weight per edge: what cutting it costs; null is 1 per edge.",
        )],
        outputs: &[
            out("id", OutputType::Id, Some(provenance::ROLE_NODE)),
            out("side", OutputType::Int64, Some(provenance::ROLE_CATEGORY)),
            TraversalOutput {
                name: "cut_weight",
                ty: OutputType::Float64,
                role: None,
                nullable: true,
            },
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "personalized_pagerank",
        summary: "PageRank whose random jumps land only on the seeds: one (id, \
                  personalized_pagerank) row per node, in the graph's node order, the scores \
                  summing to 1. A node's score is how much of a random walk from the seeds ends \
                  up there, so it ranks the nodes by how close they are to the seeds in the \
                  network: the airports most in reach of Denver, the accounts nearest a set of \
                  known ones. Each seed weighs the same, a repeated one once, unless seeds is a \
                  query of two columns, ids then weights: the jumps then land on each seed in \
                  proportion to its weight. A dangling node's score goes back to the seeds, \
                  shared the same way. With a weight, an edge carries its share of its source's \
                  out-strength. 'both' reads the graph as undirected (a pair joined by several \
                  rows weighs the least of them). Stops once an iteration changes the scores by \
                  less than tol in total, or at max_iter with a notice. Seeds not in the graph \
                  give every node 0. With per_seed => true each seed is a run of its own, as if \
                  it were the only one: a seed column comes first, and there is one row per seed \
                  and node, the seeds in the order given and each one's scores summing to 1.",
        networkx: Some(
            "nx.pagerank(G, alpha=damping, personalization={s: 1 for s in seeds}, \
             max_iter=max_iter, tol=tol / n, weight=...) (in: on G.reverse(); both: on U; \
             weighted seeds: personalization={s: w for s, w in seeds})",
        ),
        params: &[
            param(
                "seeds",
                TraversalParamType::WeightedNodes,
                None,
                "The nodes the walk restarts from: a list, a query of one column, or one id; or \
                 a query of two columns, node ids then a non-negative weight for each, such as \
                 (SELECT id, weight FROM ...). A repeated seed's weights add up.",
            ),
            param(
                "damping",
                TraversalParamType::Param(ParamType::Float),
                Some(Value::Float(0.85)),
                "Probability of following an edge rather than jumping back to a seed.",
            )
            .within(Range::between(0.0, 1.0)),
            param(
                "max_iter",
                TraversalParamType::Param(ParamType::Count),
                Some(Value::UInt(100)),
                "Iteration cap; a run that reaches it before converging says so in a notice.",
            )
            .within(Range::at_least(1.0)),
            param(
                "tol",
                TraversalParamType::Param(ParamType::Float),
                Some(Value::Float(1e-6)),
                "Converged once an iteration changes the scores by less than tol in total (L1), \
                 as pagerank's tol. 0 runs max_iter iterations, without a notice.",
            )
            .within(Range::at_least(0.0)),
            param(
                "weight",
                TraversalParamType::Param(ParamType::Weight),
                Some(Value::Null),
                "A non-negative weight per edge: an edge's share of its source's score is its \
                 share of the source's out-strength; null counts each edge once.",
            ),
            DIRECTION,
            param(
                "per_seed",
                TraversalParamType::Param(ParamType::Bool),
                Some(Value::Bool(false)),
                "Whether each seed has a result of its own, the one it has as the only seed; the \
                 columns are then seed, id and personalized_pagerank, with a row for every node \
                 for each seed.",
            ),
        ],
        outputs: &PAGERANK_OUTPUTS,
        strict_ids: true,
    },
    TraversalSpec {
        name: "topological_sort",
        summary: "The nodes of a directed acyclic graph in dependency order: one (id, position, \
                  layer) row per node, ordered by position (from 0), every edge running from an \
                  earlier node to a later one. layer is 0 for a node no edge enters, else one \
                  more than the largest layer among the nodes with an edge into it, so the nodes \
                  of a layer do not depend on each other. Nodes go by layer, then by the graph's \
                  node order. With direction 'in' edges are read as 'depends on': an edge's \
                  destination comes before its source. A graph with a cycle, a self-loop \
                  included, has no such order and is an error; find_cycle gives a cycle.",
        networkx: Some(
            "nx.topological_generations(G): layer; nx.topological_sort(G) is a valid order too, \
             ties aside (in: on G.reverse())",
        ),
        params: &[DAG_DIRECTION],
        outputs: &[
            out("id", OutputType::Id, Some(provenance::ROLE_NODE)),
            out("position", OutputType::Int64, None),
            out("layer", OutputType::Int64, Some(provenance::ROLE_METRIC)),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "find_cycle",
        summary: "One cycle of directed edges: one (src, dst, edge, step) row per edge, in order, \
                  each edge starting where the one before ends and the last ending where the \
                  first starts; edge is its row in the edge table and step its 0-based position. \
                  No rows if the graph has none, that is, if it is a directed acyclic graph. A \
                  self-loop is a cycle of one edge, and a -> b with b -> a one of two. A graph \
                  can have many cycles; this is one, the same every run, and no shorter one \
                  passes through the node it starts at. With a source, only a cycle source \
                  reaches: through source itself if there is one.",
        networkx: Some(
            "nx.find_cycle(G, source) (a cycle, not always the same one; NetworkX raises \
             NetworkXNoCycle where this has no rows); no rows: \
             nx.is_directed_acyclic_graph(G)",
        ),
        params: &[param(
            "source",
            TraversalParamType::Node,
            Some(Value::Null),
            "Look only for a cycle that can be reached from this node: an id, or a query of one \
             value. Null looks in the whole graph.",
        )],
        outputs: &[
            out("src", OutputType::Id, Some(provenance::ROLE_SRC)),
            out("dst", OutputType::Id, Some(provenance::ROLE_DST)),
            out("edge", OutputType::Int64, Some(provenance::ROLE_EDGE)),
            out("step", OutputType::Int64, Some(provenance::ROLE_STEP)),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "longest_path",
        summary: "The longest path of a directed acyclic graph (its critical path): one row per \
                  edge, in order, with its 0-based position (step) and the cost from the path's \
                  start to its end, as shortest_path's. The longest is the one of greatest total \
                  weight, or without a weight of the most edges. Of several, one of the most \
                  edges, then the one whose end, and each predecessor back from it, comes first \
                  in the graph's node order. Of parallel edges the heaviest counts. No rows if \
                  the graph has no edges. With direction 'in' the path runs against the edges. A \
                  graph with a cycle is an error; find_cycle gives a cycle.",
        networkx: Some(
            "nx.dag_longest_path(G, weight=...) (unweighted: weight=None); the last cost is \
             nx.dag_longest_path_length",
        ),
        params: &[
            param(
                "weight",
                TraversalParamType::Param(ParamType::Weight),
                Some(Value::Null),
                "A non-negative weight per edge, summed along a path; null counts the edges.",
            ),
            DAG_DIRECTION,
        ],
        outputs: &[
            out("src", OutputType::Id, Some(provenance::ROLE_SRC)),
            out("dst", OutputType::Id, Some(provenance::ROLE_DST)),
            out("step", OutputType::Int64, Some(provenance::ROLE_STEP)),
            out("cost", OutputType::Float64, None),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "node_similarity",
        summary: "How alike two nodes are by the neighbours they share: one (id, other, \
                  similarity, shared) row per pair, shared the number of neighbours in common. \
                  For each node (or each of seeds) the others it shares a neighbour with, the \
                  most similar first, ties in the graph's node order; or with pairs, one row \
                  per pair given, whatever it scores. metric is the score: 'jaccard' (shared \
                  over the neighbours of either), 'overlap' (over the fewer neighbours of the \
                  two), 'cosine' (over the square root of the product of the two numbers of \
                  neighbours), 'common_neighbors' (shared itself), 'adamic_adar' and \
                  'resource_allocation' (the sum over the shared neighbours of 1 / ln(degree) \
                  and of 1 / degree, the degree being the number of nodes that have it as a \
                  neighbour), or 'preferential_attachment' (the product of the two numbers of \
                  neighbours). Two nodes without neighbours score 0. A neighbour counts once \
                  however many rows join it, and a self-loop is none. Every pair can be a row, \
                  so a call needs top_k, a min_similarity above 0, seeds or pairs. A pair is a \
                  row from each of its ends.",
        networkx: Some(
            "nx.jaccard_coefficient(U, pairs), nx.adamic_adar_index, \
             nx.resource_allocation_index, nx.preferential_attachment and \
             len(nx.common_neighbors(U, a, b)) (both; NetworkX has no directed form)",
        ),
        params: &[
            param(
                "seeds",
                TraversalParamType::Nodes,
                Some(Value::Null),
                "The nodes to find similar nodes for: a list, a query of one column, or one id; \
                 null is every node.",
            ),
            param(
                "pairs",
                TraversalParamType::Pairs,
                Some(Value::Null),
                "The pairs to score: a query of two columns of node ids. Not with seeds, top_k, \
                 min_similarity or degree_cutoff.",
            ),
            param(
                "metric",
                TraversalParamType::Param(ParamType::Choice(SimilarityMetric::NAMES)),
                Some(Value::Str("jaccard")),
                "The score.",
            ),
            param(
                "top_k",
                TraversalParamType::Param(ParamType::OptionalCount),
                Some(Value::Null),
                "At most this many others per node, the most similar first; null is no limit.",
            )
            .within(Range::at_least(1.0)),
            param(
                "min_similarity",
                TraversalParamType::Param(ParamType::OptionalFloat),
                Some(Value::Null),
                "Only pairs that score at least this; null is every pair that scores above 0.",
            )
            .within(Range::at_least(0.0)),
            param(
                "degree_cutoff",
                TraversalParamType::Param(ParamType::OptionalCount),
                Some(Value::Null),
                "Leave out the pairs that share only hubs, neighbours that more than this many \
                 nodes have, and save the time spent on them. The other pairs keep their full \
                 score. Null cuts none.",
            )
            .within(Range::at_least(1.0)),
            param(
                "weight",
                TraversalParamType::Param(ParamType::Weight),
                Some(Value::Null),
                "A non-negative weight per edge, for 'jaccard' (the lesser weights over the \
                 greater), 'overlap' and 'cosine'; null counts each neighbour once. Parallel \
                 rows add up; for 'both' the least of a pair's rows counts.",
            ),
            param(
                "direction",
                TraversalParamType::Param(ParamType::Direction(ALL_DIRECTIONS)),
                Some(Value::Str("out")),
                "Compare the nodes by the nodes they point to, by the nodes that point to them, \
                 or by both (the undirected view).",
            ),
        ],
        outputs: &[
            out("id", OutputType::Id, Some(provenance::ROLE_NODE)),
            out("other", OutputType::Id, Some(provenance::ROLE_NODE)),
            out(
                "similarity",
                OutputType::Float64,
                Some(provenance::ROLE_METRIC),
            ),
            out("shared", OutputType::Int64, None),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "k_shortest_paths",
        summary: "The k shortest paths from source to target that repeat no node, best first: one \
                  row per edge, path the path's 0-based rank, step the edge's 0-based position \
                  on it and cost the cost from source to the edge's end, as shortest_path's. \
                  Rows are ordered by path, then step. The shortest is the one of least total \
                  weight, or without a weight of the fewest edges; of equal ones, the one of \
                  fewest edges, then the one whose nodes come first in the graph's node order, \
                  compared from the source on. A path is its nodes: parallel edges are one \
                  step, at the least of their weights. Fewer than k paths if there are fewer; \
                  no rows if there is none, or if source is target.",
        networkx: Some(
            "itertools.islice(nx.shortest_simple_paths(G, source, target, weight=...), k) (in: \
             on G.reverse(); both: on U; equal paths may come in another order)",
        ),
        params: &[
            PATH_SOURCE,
            PATH_TARGET,
            param(
                "k",
                TraversalParamType::Param(ParamType::Count),
                Some(Value::UInt(3)),
                "How many paths to return, at most.",
            )
            .within(Range::at_least(1.0)),
            PATH_WEIGHT,
            DIRECTION,
        ],
        outputs: PATHS_OUTPUTS,
        strict_ids: true,
    },
    TraversalSpec {
        name: "all_shortest_paths",
        summary: "Every shortest path from source to target: all those of the least total \
                  weight, or without a weight of the fewest edges, in k_shortest_paths' rows \
                  and order; count(DISTINCT path) is how many there are. Weights are summed \
                  from the source on, and two paths are equally short when their sums are \
                  exactly equal as floating-point numbers. There can be very many: at \
                  max_paths it stops, with a notice that says how many there are. No rows if \
                  there is no path, or if source is target.",
        networkx: Some(
            "nx.all_shortest_paths(G, source, target, weight=...) (in: on G.reverse(); both: \
             on U)",
        ),
        params: &[
            PATH_SOURCE,
            PATH_TARGET,
            PATH_WEIGHT,
            DIRECTION,
            param(
                "max_paths",
                TraversalParamType::Param(ParamType::Count),
                Some(Value::UInt(1000)),
                "The most paths to return; a result that leaves some out says so in a notice.",
            )
            .within(Range::at_least(1.0)),
        ],
        outputs: PATHS_OUTPUTS,
        strict_ids: true,
    },
    TraversalSpec {
        name: "bipartite_projection",
        summary: "A two-mode graph (authors and papers, customers and products) projected onto \
                  one side: one (src, dst, weight, shared) row per pair of nodes that share a \
                  neighbour, shared the number they share, so the result is an edge table to \
                  create a graph over. direction chooses the side: for edges stored left -> \
                  right, 'out' joins the sources that point to the same destination (the left \
                  side) and 'in' the destinations the same source points to (the right side). \
                  In a graph whose edges go between two vertex tables, naming one of them \
                  chooses it: bipartite_projection(<graph>, <vertex table>, <edge table>). \
                  metric is the weight: 'count' (shared itself), 'jaccard' (shared over the \
                  neighbours of either), 'overlap' (over the fewer neighbours of the two) or \
                  'newman' (the sum over the shared neighbours of 1 / (degree - 1), so a paper \
                  by many authors ties each pair of them less). Each pair is one row, src before \
                  dst in the graph's node order, ordered by src, then dst. A neighbour of degree \
                  d makes d * (d - 1) / 2 pairs, so on a graph with hubs set min_shared or \
                  degree_cutoff. A neighbour counts once however many rows join it, and a \
                  self-loop is none.",
        networkx: Some(
            "nx.bipartite.weighted_projected_graph(B, nodes) (jaccard: \
             nx.bipartite.overlap_weighted_projected_graph; overlap: the same with \
             jaccard=False; newman: nx.bipartite.collaboration_weighted_projected_graph): its \
             edges, nodes being one side",
        ),
        params: &[
            param(
                "metric",
                TraversalParamType::Param(ParamType::Choice(ProjectionMetric::NAMES)),
                Some(Value::Str("count")),
                "The weight of a pair.",
            ),
            param(
                "min_shared",
                TraversalParamType::Param(ParamType::Count),
                Some(Value::UInt(1)),
                "Only pairs that share at least this many neighbours.",
            )
            .within(Range::at_least(1.0)),
            param(
                "degree_cutoff",
                TraversalParamType::Param(ParamType::OptionalCount),
                Some(Value::Null),
                "Leave out the pairs that share only hubs, neighbours joined to more than this \
                 many nodes, and save the time spent on them. The other pairs keep their full \
                 weight. Null cuts none.",
            )
            .within(Range::at_least(1.0)),
            param(
                "direction",
                TraversalParamType::Param(ParamType::Direction(&["out", "in"])),
                Some(Value::Str("out")),
                "'out' joins the nodes that point to the same node (the sources' side); 'in' \
                 those the same node points to (the destinations' side).",
            ),
        ],
        outputs: &[
            out("src", OutputType::Id, Some(provenance::ROLE_SRC)),
            out("dst", OutputType::Id, Some(provenance::ROLE_DST)),
            out("weight", OutputType::Float64, Some(provenance::ROLE_METRIC)),
            out("shared", OutputType::Int64, None),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "bipartite_sets",
        summary: "The two sides of a bipartite graph: one (id, side) row per node, in the \
                  graph's node order, side 0 or 1, every edge joining a node of side 0 and one \
                  of side 1; reading edges as undirected. The first node of each connected \
                  component in node order is on side 0, so a node without edges is too, and in \
                  a graph of several components the same side of two of them can have different \
                  numbers. A graph with a cycle of an odd number of edges, a self-loop included, \
                  has no two sides and is an error that names a node on one. Where the edges go \
                  between two vertex tables, those are the sides: 0 for every row of the \
                  source's, 1 for every row of the destination's.",
        networkx: Some(
            "nx.bipartite.color(U) (which side is 0 may differ in each component); \
             nx.bipartite.sets(U) when U is connected; the error: not nx.is_bipartite(U)",
        ),
        params: &[],
        outputs: &[
            out("id", OutputType::Id, Some(provenance::ROLE_NODE)),
            out("side", OutputType::Int64, Some(provenance::ROLE_CATEGORY)),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "max_matching",
        summary: "A maximum matching of a bipartite graph: as many edges as possible, no two of \
                  which share a node, so each node is paired with at most one other; reading \
                  edges as undirected (Hopcroft-Karp). One (src, dst, edge) row per edge, as the \
                  graph stores it, edge its row in the edge table (the first, of several between \
                  two nodes), ordered by edge. Many matchings can be maximum; this is one, the \
                  same every run. Every edge counts the same: a matching of least or greatest \
                  total weight (the assignment problem) is not supported. A graph that is not \
                  bipartite is an error, as for bipartite_sets.",
        networkx: Some(
            "nx.bipartite.hopcroft_karp_matching(U, top_nodes): the same size, which edges may \
             differ",
        ),
        params: &[],
        outputs: &[
            out("src", OutputType::Id, Some(provenance::ROLE_SRC)),
            out("dst", OutputType::Id, Some(provenance::ROLE_DST)),
            out("edge", OutputType::Int64, Some(provenance::ROLE_EDGE)),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "modularity",
        summary: "How good a division of the nodes into communities is, wherever it came from: \
                  one (modularity, n_communities, coverage) row. modularity is the share of the \
                  edge weight inside communities, less resolution times the share expected if \
                  the edges were placed at random between nodes of the same degrees: 0 is no \
                  better than chance, and 1 the limit. coverage is the share inside, unadjusted. \
                  Reads edges as undirected: every row counts, and rows both ways add up. A \
                  node without a label (not in the query, or NULL) is a community of its own, \
                  counted in n_communities; a label for an id not in the graph is skipped. Both \
                  scores are NULL for a graph without edge weight.",
        networkx: Some(
            "nx.community.modularity(nx.MultiGraph(rows), communities, weight=..., \
             resolution=...) (coverage: nx.community.partition_quality(...)[0], unweighted)",
        ),
        params: &[
            COMMUNITIES,
            COMMUNITY_WEIGHT,
            param(
                "resolution",
                TraversalParamType::Param(ParamType::Float),
                Some(Value::Float(1.0)),
                "Weight of the share expected by chance: give the resolution the communities \
                 were found with to score what the algorithm maximized.",
            )
            .within(Range::at_least(0.0)),
        ],
        outputs: &[
            nullable("modularity", OutputType::Float64, None),
            out("n_communities", OutputType::Int64, None),
            nullable("coverage", OutputType::Float64, None),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "community_stats",
        summary: "The communities of a division of the nodes, wherever it came from: one \
                  (community, size, internal_weight, cut_weight, conductance) row per label, in \
                  the graph's order of their first nodes. size is the number of nodes, \
                  internal_weight the weight of the edges with both ends inside, cut_weight of \
                  those with one end inside, and conductance cut_weight over the summed degrees \
                  of the community or of the rest of the graph, whichever is less: 0 is cut off \
                  from the rest, 1 has no edge inside. Reads edges as undirected: every row \
                  counts, and rows both ways add up. A node without a label (not in the query, \
                  or NULL) is in no row, and its edges to a community count as cut; a label for \
                  an id not in the graph is skipped. conductance is NULL for a community \
                  without edges, or when no edge leaves room for a rest.",
        networkx: Some(
            "nx.conductance(nx.MultiGraph(rows), S, weight=...), nx.cut_size(..., S) and \
             G.subgraph(S).size(weight=...) for each community S",
        ),
        params: &[COMMUNITIES, COMMUNITY_WEIGHT],
        outputs: &[
            out("community", OutputType::Label, Some(provenance::ROLE_CATEGORY)),
            out("size", OutputType::Int64, None),
            out("internal_weight", OutputType::Float64, None),
            out("cut_weight", OutputType::Float64, None),
            nullable("conductance", OutputType::Float64, None),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "mixing_matrix",
        summary: "Who links to whom, by a value of the nodes (a country, a club, an age band): \
                  one (source_value, target_value, edges, share) row per ordered pair of values \
                  that an edge joins, ordered by the two values. share is the pair's part of all \
                  the edges counted, and sums to 1. 'out' counts every edge row, from its \
                  source's value to its target's. 'both' reads the graph as undirected and each \
                  edge from both ends, so the matrix is symmetric and an edge between two nodes \
                  of one value counts twice, as in NetworkX. An edge with an end that has no \
                  value (not in the query, or NULL) is left out, and a notice says how many \
                  were. assortativity sums the matrix up in one number.",
        networkx: Some(
            "nx.attribute_mixing_matrix(G, attribute) (both: U); share: with normalized=True",
        ),
        params: &[
            param(
                "values",
                TraversalParamType::Labels,
                Some(Value::Null),
                "A query of two columns, node ids then values of any type, at most one row per \
                 node: the value of each node. Give this or attribute.",
            ),
            param(
                "attribute",
                TraversalParamType::Param(ParamType::Attribute),
                Some(Value::Null),
                "An expression over the graph's node table, the value of each node. Give this or \
                 values.",
            ),
            param(
                "direction",
                TraversalParamType::Param(ParamType::Direction(&["out", "both"])),
                Some(Value::Str("out")),
                "'out': each edge row, from source to target; 'both': the undirected view, each \
                 edge from both ends.",
            ),
        ],
        outputs: &[
            out("source_value", OutputType::Label, None),
            out("target_value", OutputType::Label, None),
            out("edges", OutputType::Int64, None),
            out("share", OutputType::Float64, None),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "rich_club",
        summary: "Whether the best-connected nodes are connected to each other: one (degree, \
                  nodes, edges, rich_club) row per degree from 0. nodes is how many nodes have \
                  more neighbours than degree, edges how many edges join two of them, and \
                  rich_club the share of their pairs that are joined, 2 * edges / (nodes * \
                  (nodes - 1)): 1 when they all know each other. The rows end where fewer than \
                  two nodes are left. Reads the graph as undirected: one edge per pair of \
                  nodes, self-loops dropped. Not normalized: it rises with degree in a random \
                  graph too, so compare it with a graph of the same degrees before calling it \
                  a club.",
        networkx: Some("nx.rich_club_coefficient(U, normalized=False)"),
        params: &[],
        outputs: &[
            out("degree", OutputType::Int64, None),
            out("nodes", OutputType::Int64, None),
            out("edges", OutputType::Int64, None),
            out("rich_club", OutputType::Float64, None),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "dyad_census",
        summary: "How the pairs of nodes are linked: three (dyad, pairs) rows, 'mutual' for the \
                  pairs with an edge each way, 'asymmetric' for those with an edge one way \
                  only and 'null' for those with none, always in that order. They sum to n * \
                  (n - 1) / 2, every pair of the graph's nodes, isolated ones too. Parallel \
                  rows are one edge, and self-loops are left out. reciprocity() is the same as \
                  one number, 2 * mutual / (2 * mutual + asymmetric). As igraph's \
                  g.dyad_census(); NetworkX has none.",
        networkx: None,
        params: &[],
        outputs: &[
            out("dyad", OutputType::Utf8, None),
            out("pairs", OutputType::Int64, None),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "triad_census",
        summary: "How the triples of nodes are linked: one (triad, triads) row for each of the \
                  16 ways three nodes can be, always all of them and in the standard order. \
                  triad is the type's MAN name: how many of the three pairs are mutual, \
                  asymmetric (an edge one way) and null, then D (down), U (up), T (transitive) \
                  or C (cyclic) where that leaves a choice. '030C' is a 3-cycle, '030T' a \
                  feed-forward triangle, '003' three nodes with no edge. triads sums to every \
                  triple of the graph's nodes, isolated ones too. Parallel rows are one edge, \
                  and self-loops are left out. A count too large for an Int64 is NULL, with a \
                  notice that says it: that of '003' on a sparse graph of 3.8 million nodes or \
                  more.",
        networkx: Some("nx.triadic_census(G)"),
        params: &[],
        outputs: &[
            out("triad", OutputType::Utf8, None),
            nullable("triads", OutputType::Int64, None),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "betweenness_subset",
        summary: "Betweenness centrality of the shortest paths from one set of nodes to another: \
                  one (id, betweenness_subset) row per node, in the graph's node order, the \
                  number of (source, target) pairs whose shortest paths run through the node, a \
                  pair split evenly over its shortest paths. It answers which nodes lie between \
                  two groups, such as the airports between Europe and South America, with one \
                  search per source, where betweenness makes one per node. A path's own ends do \
                  not count, but a source or target inside another pair's path does. A repeated \
                  id counts once, and a node may be in both sets. With direction 'both' a pair \
                  counts one half, as NetworkX has it: with every node in both sets that is \
                  betweenness, and with two sets that share no node, twice the score is the \
                  number of pairs.",
        networkx: Some(
            "nx.betweenness_centrality_subset(G, sources, targets, normalized=False, \
             weight=...) (in: on G.reverse(); both: on U)",
        ),
        params: &[SUBSET_SOURCE, SUBSET_TARGET, LENGTH, DIRECTION],
        outputs: &[
            out("id", OutputType::Id, Some(provenance::ROLE_NODE)),
            out(
                "betweenness_subset",
                OutputType::Float64,
                Some(provenance::ROLE_METRIC),
            ),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "edge_betweenness_subset",
        summary: "Edge betweenness centrality of the shortest paths from one set of nodes to \
                  another: one (src, dst, edge, edge_betweenness_subset) row per edge, ordered \
                  by edge, the number of (source, target) pairs whose shortest paths run along \
                  it, a pair split evenly over its shortest paths. One search per source. Rows \
                  are as edge_betweenness gives them: parallel rows share a pair, a self-loop \
                  scores 0, and with direction 'both' there is one row per pair of nodes joined \
                  either way, and a pair counts one half, as in betweenness_subset.",
        networkx: Some(
            "nx.edge_betweenness_centrality_subset(G, sources, targets, normalized=False, \
             weight=...) (in: on G.reverse(); both: on U) where the edges into a node carry \
             equally many shortest paths; elsewhere NetworkX splits a path that goes on past \
             the node evenly over those edges, not over the paths",
        ),
        params: &[SUBSET_SOURCE, SUBSET_TARGET, LENGTH, DIRECTION],
        outputs: &[
            out("src", OutputType::Id, Some(provenance::ROLE_SRC)),
            out("dst", OutputType::Id, Some(provenance::ROLE_DST)),
            out("edge", OutputType::Int64, Some(provenance::ROLE_EDGE)),
            out(
                "edge_betweenness_subset",
                OutputType::Float64,
                Some(provenance::ROLE_METRIC),
            ),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "group_betweenness",
        summary: "Betweenness centrality of a set of nodes taken as one: one (group_betweenness) \
                  row, the number of pairs of nodes outside the set whose shortest paths run \
                  through any node of it, a pair counting the share of its shortest paths that \
                  do. A path through two of the set counts once, so it is not the sum of their \
                  betweenness. With normalized => true, the share of all pairs outside the set. \
                  One search per node outside the set. 0 for an empty set.",
        networkx: Some(
            "nx.group_betweenness_centrality(G, nodes, normalized=False, weight=...) (in: on \
             G.reverse(), the same values; both: on U)",
        ),
        params: &[
            param(
                "nodes",
                TraversalParamType::Nodes,
                None,
                "The set: a list, a query of one column, or one id.",
            ),
            LENGTH,
            DIRECTION,
            param(
                "normalized",
                TraversalParamType::Param(ParamType::Bool),
                Some(Value::Bool(false)),
                "Divide by the number of pairs of nodes outside the set.",
            ),
        ],
        outputs: &[out("group_betweenness", OutputType::Float64, None)],
        strict_ids: true,
    },
    TraversalSpec {
        name: "maximal_cliques",
        summary: "The maximal cliques: the groups of nodes that are all joined to each other and \
                  that no other node is joined to all of. One (clique, size, id) row per member, \
                  clique numbering the cliques from 0 and size its number of members, for \
                  cliques of min_size nodes or more. Cliques overlap, so a node can be in many. \
                  They are numbered in the graph's node order: by first member, then by second, \
                  and so on; the members of one are in that order too. Reads the graph as \
                  undirected: one edge per pair of nodes, self-loops dropped. There can be \
                  exponentially many in a dense graph, so more than max_cliques is an error, \
                  never a part of the list. For dense groups that need not be complete, use \
                  truss_number() or core_number().",
        networkx: Some("nx.find_cliques(U) (igraph: U.maximal_cliques(min=min_size))"),
        params: &[
            param(
                "min_size",
                TraversalParamType::Param(ParamType::Count),
                Some(Value::UInt(3)),
                "The fewest nodes a clique has: 2 adds the edges in no triangle, 1 the nodes \
                 with no edge.",
            )
            .within(Range::at_least(1.0)),
            param(
                "max_cliques",
                TraversalParamType::Param(ParamType::Count),
                Some(Value::UInt(1_000_000)),
                "The most cliques to return; a graph with more is an error.",
            )
            .within(Range::at_least(1.0)),
        ],
        outputs: &[
            out("clique", OutputType::Int64, None),
            out("size", OutputType::Int64, None),
            out("id", OutputType::Id, Some(provenance::ROLE_NODE)),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "rewire",
        summary: "The graph's edges with their ends swapped at random, every node keeping its \
                  degree: a null model, to ask whether a statistic is more than the degrees \
                  alone would give. One (src, dst) row per edge of the new graph; with copies => \
                  N, one (copy, src, dst) row per edge of each of N new graphs. Each attempt \
                  picks two edges a - b and c - d and makes them a - d and c - b, unless that \
                  would make a self-loop or an edge there is already. It starts from the simple \
                  graph: parallel rows are one edge and self-loops are left out, so the result \
                  has neither. Nodes with no edge have no row; define the new graph over the \
                  same vertex table to keep them.",
        networkx: Some(
            "nx.directed_edge_swap(G, nswap) (both: nx.double_edge_swap(U, nswap)), which count \
             the swaps made, not tried, and make other draws; igraph's Graph.rewire(n) counts \
             as Ursa does",
        ),
        params: &[
            param(
                "swaps",
                TraversalParamType::Param(ParamType::OptionalCount),
                Some(Value::Null),
                "How many swaps to try, refused ones included; null is 10 for each edge, igraph's \
                 default. 0 changes nothing.",
            ),
            param(
                "direction",
                TraversalParamType::Param(ParamType::Direction(&["out", "both"])),
                Some(Value::Str("out")),
                "'out': edges are directed, and each node keeps its out-degree and its \
                 in-degree. 'both': edges are undirected, one for each pair of nodes joined \
                 either way, and each node keeps its number of neighbours.",
            ),
            param(
                "keep_reciprocal",
                TraversalParamType::Param(ParamType::Bool),
                Some(Value::Bool(false)),
                "Leave two nodes with an edge each way as they are, and make no other such pair, \
                 so that reciprocity stays the same. Only the other edges are swapped, and \
                 counted by swaps. Needs direction 'out'.",
            ),
            param(
                "shuffle_reciprocal",
                TraversalParamType::Param(ParamType::Bool),
                Some(Value::Bool(false)),
                "Swap pairs of nodes with an edge each way as wholes, with each other, and the                  other edges with each other: each node keeps its number of such pairs, its                  other out-edges and its other in-edges, but not whom they join. a - b and                  c - d are swapped only if a and d, and c and b, are not joined either way. One                  attempt in four at the other edges turns the middle of a path of three round                  instead, a -> b -> c -> d into a -> c -> b -> d, or a cycle of three. swaps                  counts all these attempts, picked in proportion to the edges and the pairs,                  a pair once: null is 10 for each. Needs direction 'out', and not                  keep_reciprocal, which leaves the pairs where they are.",
            ),
            param(
                "copies",
                TraversalParamType::Param(ParamType::OptionalCount),
                Some(Value::Null),
                "How many graphs to make, in parallel, each with its number, from 1, in a first \
                 column copy. Copy i is the graph that seed + i - 1 gives. Null is one graph and \
                 no such column.",
            )
            .within(Range::at_least(1.0)),
            param(
                "seed",
                TraversalParamType::Param(ParamType::Seed),
                Some(Value::Null),
                "Seed of the random draws: one seed gives the same edges on any number of \
                 threads. Null draws a new seed each time the statement is planned, which \
                 EXPLAIN shows.",
            ),
        ],
        outputs: &[
            // Only with `copies` ([`Traversal::schema`]).
            out("copy", OutputType::Int64, None),
            out("src", OutputType::Id, Some(provenance::ROLE_SRC)),
            out("dst", OutputType::Id, Some(provenance::ROLE_DST)),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "temporal_reach",
        summary: "The nodes a path that respects time reaches from the seeds: each edge has a \
                  time, and a path takes its edges in an order whose times never decrease (two \
                  edges at the same time can follow each other). One (id, arrival, hops, \
                  predecessor) row per node: arrival is the earliest time a path reaches it, of \
                  the type of time, hops the number of edges on that path and predecessor the \
                  node before the last. Each seed is a row too, at arrival start (NULL without \
                  one) with 0 hops and a NULL predecessor; several act as one source. The path \
                  chosen reaches every node on its way at that node's own arrival, so the \
                  predecessors trace it; of several, the one of fewest edges, then the one whose \
                  predecessor comes first in the graph's node order. A node no such path reaches \
                  has no row. Rows are ordered by arrival, then hops.",
        networkx: None,
        params: &[
            param(
                "seeds",
                TraversalParamType::Nodes,
                None,
                "The nodes to start from: a list, a query of one column, or one id.",
            ),
            param(
                "time",
                TraversalParamType::Time,
                None,
                "Each edge's time: an expression over the edge table that gives a number, a \
                 date, a timestamp or a time of day, never NULL.",
            ),
            WINDOW_START,
            WINDOW_END,
            TIME_DIRECTION,
        ],
        outputs: &[
            out("id", OutputType::Id, Some(provenance::ROLE_NODE)),
            nullable("arrival", OutputType::Time, None),
            out("hops", OutputType::Int64, None),
            nullable("predecessor", OutputType::Id, None),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "earliest_arrival",
        summary: "The path that reaches target from source earliest, over edges with times: one \
                  (src, dst, edge, step, departure, arrival) row per edge, in order. An edge \
                  leaves at departs and arrives at arrives, or does both at time; each edge \
                  after the first departs at least min_transfer after the one before arrives. \
                  edge is the edge's row in the edge table, step its 0-based position, and \
                  departure and arrival its times, in their own type. Of several such paths, the \
                  one temporal_reach's predecessors would trace, and of parallel edges the first \
                  row. No rows if no path respects the times, nor when source is target. A path \
                  may wait at a node for as long as it needs.",
        networkx: None,
        params: &[
            param(
                "source",
                TraversalParamType::Node,
                None,
                "The node the path starts at: an id, or a query of one value.",
            ),
            param(
                "target",
                TraversalParamType::Node,
                None,
                "The node the path ends at: an id, or a query of one value.",
            ),
            param(
                "time",
                TraversalParamType::Time,
                Some(Value::Null),
                "Each edge's time, if an edge takes none to cross: an expression over the edge \
                 table that gives a number, a date, a timestamp or a time of day, never NULL. \
                 Give this, or departs and arrives.",
            ),
            param(
                "departs",
                TraversalParamType::Time,
                Some(Value::Null),
                "When each edge leaves its start, as time.",
            ),
            param(
                "arrives",
                TraversalParamType::Time,
                Some(Value::Null),
                "When each edge reaches its end, as time; never before it departs.",
            ),
            param(
                "min_transfer",
                TraversalParamType::Wait,
                Some(Value::UInt(0)),
                "The least wait at a node between one edge's arrival and the next one's \
                 departure: a number, or an INTERVAL where the times are dates or timestamps; \
                 or a query of one value. None is needed at the source.",
            ),
            WINDOW_START,
            WINDOW_END,
            TIME_DIRECTION,
        ],
        outputs: &[
            out("src", OutputType::Id, Some(provenance::ROLE_SRC)),
            out("dst", OutputType::Id, Some(provenance::ROLE_DST)),
            out("edge", OutputType::Int64, Some(provenance::ROLE_EDGE)),
            out("step", OutputType::Int64, Some(provenance::ROLE_STEP)),
            out("departure", OutputType::Time, None),
            out("arrival", OutputType::Time, None),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "cascade",
        summary: "What spreads from the seeds under the independent cascade model, simulated: one \
                  (id, reached_share, mean_step) row per node, in the graph's node order. The \
                  seeds are active at step 0; a node that became active tries each of its edges \
                  once, in the next step, and each succeeds with probability, or with the \
                  edge's own weight. reached_share is the share of the runs in which the node \
                  became active, mean_step the mean step at which it did, over those runs: 0 and \
                  NULL for a node no run reached, 1 and 0 for a seed. Parallel edges are a \
                  chance each; self-loops do nothing. With direction 'both' an edge carries \
                  either way. cascade_size() returns how many nodes the same runs reach.",
        networkx: None,
        params: &[
            SPREAD_SEEDS,
            PROBABILITY,
            PROBABILITY_WEIGHT,
            DIRECTION,
            RUNS,
            SPREAD_SEED,
        ],
        outputs: &[
            out("id", OutputType::Id, Some(provenance::ROLE_NODE)),
            out(
                "reached_share",
                OutputType::Float64,
                Some(provenance::ROLE_METRIC),
            ),
            nullable("mean_step", OutputType::Float64, None),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "cascade_size",
        summary: "How many nodes the runs of cascade() reach, seeds included: one (mean_size, \
                  stddev_size, min_size, max_size) row. The runs are cascade()'s for the same \
                  arguments, so mean_size is the sum of its reached_share. stddev_size is the \
                  sample standard deviation over the runs, NULL for one run; the standard error \
                  of mean_size is stddev_size / sqrt(runs).",
        networkx: None,
        params: &[
            SPREAD_SEEDS,
            PROBABILITY,
            PROBABILITY_WEIGHT,
            DIRECTION,
            RUNS,
            SPREAD_SEED,
        ],
        outputs: &[
            out("mean_size", OutputType::Float64, None),
            nullable("stddev_size", OutputType::Float64, None),
            out("min_size", OutputType::Int64, None),
            out("max_size", OutputType::Int64, None),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "sir",
        summary: "An SIR epidemic from the seeds in discrete time, simulated: one (step, \
                  susceptible, infected, recovered) row per step from 0 to steps, the number of \
                  nodes in each state after the step, averaged over the runs. The seeds are \
                  infected at step 0 and every other node susceptible. In a step, each node that \
                  was infected when it began tries each of its edges to a susceptible node, \
                  infecting it with probability beta; then each of those same nodes recovers \
                  with probability gamma, for good. A node infected in a step neither infects \
                  nor recovers before the next. Parallel edges are a chance each; self-loops do \
                  nothing. With direction 'both' an edge carries either way.",
        networkx: None,
        params: &[
            SPREAD_SEEDS,
            param(
                "beta",
                TraversalParamType::Param(ParamType::Float),
                None,
                "Probability that an infected node infects a susceptible neighbour in a step, \
                 along each edge between them.",
            )
            .within(Range::between(0.0, 1.0)),
            param(
                "gamma",
                TraversalParamType::Param(ParamType::Float),
                None,
                "Probability that an infected node recovers in a step: it is infected for 1 / \
                 gamma steps on average. 0 is the SI model, with no recovery.",
            )
            .within(Range::between(0.0, 1.0)),
            param(
                "steps",
                TraversalParamType::Param(ParamType::Count),
                None,
                "How many steps to simulate.",
            )
            .within(Range::between(0.0, 1e6)),
            DIRECTION,
            RUNS,
            SPREAD_SEED,
        ],
        outputs: &[
            out("step", OutputType::Int64, Some(provenance::ROLE_STEP)),
            out("susceptible", OutputType::Float64, None),
            out("infected", OutputType::Float64, None),
            out("recovered", OutputType::Float64, None),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "influence_maximization",
        summary: "The k nodes to seed so that an independent cascade reaches the most nodes: one \
                  (rank, id, marginal_gain, expected_spread) row per node chosen, ordered by \
                  rank, from 1. Greedy, by CELF: each node is the one that adds the most to \
                  those before it, marginal_gain the nodes it adds and expected_spread the nodes \
                  they all reach together, themselves included. That is at least 63% of what the \
                  best k nodes reach. Spread is measured on the runs of cascade() with the same \
                  seed, drawn once for every choice, so a gain never exceeds the one before and \
                  expected_spread is the mean_size of cascade_size() from those nodes. A tie \
                  goes to the first in the graph's node order. Fewer than k rows when the graph \
                  has fewer nodes.",
        networkx: None,
        params: &[
            param(
                "k",
                TraversalParamType::Param(ParamType::Count),
                Some(Value::UInt(10)),
                "How many nodes to choose.",
            )
            .within(Range::at_least(1.0)),
            PROBABILITY,
            PROBABILITY_WEIGHT,
            DIRECTION,
            RUNS,
            SPREAD_SEED,
        ],
        outputs: &[
            out("rank", OutputType::Int64, None),
            out("id", OutputType::Id, Some(provenance::ROLE_NODE)),
            out(
                "marginal_gain",
                OutputType::Float64,
                Some(provenance::ROLE_METRIC),
            ),
            out("expected_spread", OutputType::Float64, None),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "voterank",
        summary: "Spreaders far apart from each other, by the VoteRank election: one (rank, id) \
                  row per node elected, ordered by rank, from 1. In each round every node votes \
                  for its neighbours with its voting ability, 1 at first; the node with the most \
                  votes is elected, votes no more, and lowers the ability of the nodes that \
                  voted for it by 1 / the average degree. A tie goes to the first in the graph's \
                  node order. With direction 'out' the nodes a node points at vote for it, with \
                  'in' those that point at it. Parallel edges are one; a self-loop is a vote for \
                  oneself, two with 'both'. Ends early, with fewer than k rows, when no node \
                  gets a vote. No simulation and no random draws.",
        networkx: Some("nx.voterank(G, number_of_nodes=k) (in: on G.reverse(); both: on U)"),
        params: &[
            param(
                "k",
                TraversalParamType::Param(ParamType::OptionalCount),
                Some(Value::UInt(10)),
                "How many nodes to elect; null is as many as get a vote.",
            )
            .within(Range::at_least(1.0)),
            DIRECTION,
        ],
        outputs: &[
            out("rank", OutputType::Int64, None),
            out("id", OutputType::Id, Some(provenance::ROLE_NODE)),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "closeness_top_k",
        summary: "The k nodes of highest closeness centrality and their exact scores, without \
                  scoring every node: one (rank, id, closeness) row per node, ordered by rank, \
                  from 1. The rows are the first k of closeness() with the same options, ordered \
                  by score: the same values to the bit, a tie going to the first in the graph's \
                  node order. A node's search stops as soon as its score cannot be among the k \
                  best. Fewer than k rows when the graph has fewer nodes; a node that reaches \
                  nothing scores 0 and comes last.",
        networkx: Some(
            "nx.closeness_centrality(G.reverse()) (in: on G; both: on U), the k largest",
        ),
        params: &[
            TOP_K,
            LENGTH,
            DIRECTION,
            param(
                "wf_improved",
                TraversalParamType::Param(ParamType::Bool),
                Some(Value::Bool(true)),
                "Scale by the share of the other nodes reached; false gives reachable / sum of \
                 distances, under which a node that reaches one neighbour scores 1.",
            ),
        ],
        outputs: &[
            out("rank", OutputType::Int64, None),
            out("id", OutputType::Id, Some(provenance::ROLE_NODE)),
            out(
                "closeness",
                OutputType::Float64,
                Some(provenance::ROLE_METRIC),
            ),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "harmonic_top_k",
        summary: "The k nodes of highest harmonic centrality and their exact scores, without \
                  scoring every node: one (rank, id, harmonic) row per node, ordered by rank, \
                  from 1. The rows are the first k of harmonic() with the same options, ordered \
                  by score, as closeness_top_k()'s are of closeness().",
        networkx: Some(
            "nx.harmonic_centrality(G.reverse()) (in: on G; both: on U), the k largest",
        ),
        params: &[TOP_K, LENGTH, DIRECTION],
        outputs: &[
            out("rank", OutputType::Int64, None),
            out("id", OutputType::Id, Some(provenance::ROLE_NODE)),
            out(
                "harmonic",
                OutputType::Float64,
                Some(provenance::ROLE_METRIC),
            ),
        ],
        strict_ids: true,
    },
    TraversalSpec {
        name: "brokerage_roles",
        summary: "Gould and Fernandez's brokerage roles: what kind of go-between each node is, \
                  given a group per node (a department, a country). One (id, coordinator, \
                  itinerant, gatekeeper, representative, liaison, total) row per node, the \
                  counts of the open paths a -> b -> c it is the middle b of: three different \
                  nodes, with no edge a -> c. coordinator: all three in one group; itinerant \
                  (or consultant): a and c in one, b in another; gatekeeper: b and c in one, a \
                  in another; representative: a and b in one, c in another; liaison: three \
                  groups. total is their sum. Edges are read with their direction; parallel \
                  rows are one edge, and self-loops are left out. A node without a group (not \
                  in the query, or NULL) has NULL counts and is on no path counted, and a \
                  notice says how many there are. With expected => true, ten columns more: \
                  <role>_expected, the count to expect if the other nodes' groups were dealt \
                  out again at random, and <role>_z, how many standard deviations of that the \
                  count is above it (NULL where it cannot vary). NetworkX has none.",
        networkx: None,
        params: &[
            param(
                "groups",
                TraversalParamType::Labels,
                None,
                "Each node's group: a query of two columns, node ids then groups of any type, at \
                 most one row per node, such as (SELECT id, department FROM people).",
            ),
            param(
                "expected",
                TraversalParamType::Param(ParamType::Bool),
                Some(Value::Bool(false)),
                "Also give what chance would: each role's expected count and the z-score of the \
                 count, over every way to deal the groups out among the other nodes. The graph, \
                 the size of each group and the broker's own group stay as they are.",
            ),
        ],
        outputs: &BROKERAGE_OUTPUTS,
        strict_ids: true,
    },
];

/// How many rows `closeness_top_k` and `harmonic_top_k` return.
const TOP_K: TraversalParam = param(
    "k",
    TraversalParamType::Param(ParamType::Count),
    Some(Value::UInt(10)),
    "How many nodes to return.",
)
.within(Range::at_least(1.0));

/// The window of the functions over timestamped edges.
const WINDOW_START: TraversalParam = param(
    "start",
    TraversalParamType::TimeBound,
    Some(Value::Null),
    "Take only edges that depart at this time or later: a value of the times' type, a string \
     that reads as one, or a query of one value. NULL is no bound.",
);
const WINDOW_END: TraversalParam = param(
    "end",
    TraversalParamType::TimeBound,
    Some(Value::Null),
    "Take only edges that arrive at this time or earlier, as start. NULL is no bound.",
);
const TIME_DIRECTION: TraversalParam = param(
    "direction",
    TraversalParamType::Param(ParamType::Direction(ALL_DIRECTIONS)),
    Some(Value::Str("out")),
    "Take edges from their source to their destination, the other way ('in'), or either way \
     ('both', the undirected view). Times never decrease along the path in any of them.",
);

/// The parameters of the functions that simulate a spread.
const SPREAD_SEEDS: TraversalParam = param(
    "seeds",
    TraversalParamType::Nodes,
    None,
    "The nodes it starts from, all at once: a list, a query of one column, or one id.",
);
const PROBABILITY: TraversalParam = param(
    "probability",
    TraversalParamType::Param(ParamType::Float),
    Some(Value::Float(0.1)),
    "Probability that an active node activates a neighbour, the same along every edge; not \
     used with a weight.",
)
.within(Range::between(0.0, 1.0));
const PROBABILITY_WEIGHT: TraversalParam = param(
    "weight",
    TraversalParamType::Param(ParamType::Weight),
    Some(Value::Null),
    "A probability per edge, in place of probability; one outside 0 to 1 is an error.",
);
const RUNS: TraversalParam = param(
    "runs",
    TraversalParamType::Param(ParamType::Count),
    Some(Value::UInt(1000)),
    "How many times to simulate it. The error of a mean falls with the square root.",
)
.within(Range::at_least(1.0));
const SPREAD_SEED: TraversalParam = param(
    "seed",
    TraversalParamType::Param(ParamType::Seed),
    Some(Value::Null),
    "Seed of the random draws: one seed gives the same result on any number of threads; null \
     is a fixed default.",
);

/// The two sets of `betweenness_subset` and `edge_betweenness_subset`.
const SUBSET_SOURCE: TraversalParam = param(
    "source",
    TraversalParamType::Nodes,
    None,
    "The nodes the paths start at: a list, a query of one column, or one id.",
);
const SUBSET_TARGET: TraversalParam = param(
    "target",
    TraversalParamType::Nodes,
    None,
    "The nodes the paths end at: a list, a query of one column, or one id.",
);
/// The weight of a function that counts shortest paths.
const LENGTH: TraversalParam = param(
    "weight",
    TraversalParamType::Param(ParamType::Weight),
    Some(Value::Null),
    "A non-negative weight per edge, read as a distance: a heavier edge is longer. For a tie \
     strength (more is closer), pass 1.0 / w; null counts the edges.",
);

/// `personalized_pagerank`'s columns.
const PAGERANK_OUTPUTS: [TraversalOutput; 2] = [
    out("id", OutputType::Id, Some(provenance::ROLE_NODE)),
    out(
        "personalized_pagerank",
        OutputType::Float64,
        Some(provenance::ROLE_METRIC),
    ),
];
/// The same with `per_seed => true`.
const PER_SEED_PAGERANK: &[TraversalOutput] = &[
    out("seed", OutputType::Id, Some(provenance::ROLE_SEED)),
    PAGERANK_OUTPUTS[0],
    PAGERANK_OUTPUTS[1],
];

/// A column of `brokerage_roles`: NULL for a node without a group.
const fn of_role(name: &'static str, ty: OutputType) -> TraversalOutput {
    nullable(name, ty, Some(provenance::ROLE_METRIC))
}

/// `brokerage_roles`' columns.
const BROKERAGE_OUTPUTS: [TraversalOutput; 7] = [
    out("id", OutputType::Id, Some(provenance::ROLE_NODE)),
    of_role("coordinator", OutputType::Int64),
    of_role("itinerant", OutputType::Int64),
    of_role("gatekeeper", OutputType::Int64),
    of_role("representative", OutputType::Int64),
    of_role("liaison", OutputType::Int64),
    of_role("total", OutputType::Int64),
];
/// The same with `expected => true` (URSA-244).
const EXPECTED_BROKERAGE: &[TraversalOutput] = &[
    BROKERAGE_OUTPUTS[0],
    BROKERAGE_OUTPUTS[1],
    BROKERAGE_OUTPUTS[2],
    BROKERAGE_OUTPUTS[3],
    BROKERAGE_OUTPUTS[4],
    BROKERAGE_OUTPUTS[5],
    BROKERAGE_OUTPUTS[6],
    of_role("coordinator_expected", OutputType::Float64),
    of_role("itinerant_expected", OutputType::Float64),
    of_role("gatekeeper_expected", OutputType::Float64),
    of_role("representative_expected", OutputType::Float64),
    of_role("liaison_expected", OutputType::Float64),
    of_role("coordinator_z", OutputType::Float64),
    of_role("itinerant_z", OutputType::Float64),
    of_role("gatekeeper_z", OutputType::Float64),
    of_role("representative_z", OutputType::Float64),
    of_role("liaison_z", OutputType::Float64),
];

/// `k_shortest_paths`' and `all_shortest_paths`' columns: `shortest_path`'s,
/// after the path each row is of.
const PATHS_OUTPUTS: &[TraversalOutput] = &[
    out("path", OutputType::Int64, None),
    out("step", OutputType::Int64, Some(provenance::ROLE_STEP)),
    out("src", OutputType::Id, Some(provenance::ROLE_SRC)),
    out("dst", OutputType::Id, Some(provenance::ROLE_DST)),
    out("cost", OutputType::Float64, None),
];

/// The parameters of the path functions.
const PATH_SOURCE: TraversalParam = param(
    "source",
    TraversalParamType::Node,
    None,
    "The node the paths start at: an id, or a query of one value.",
);
const PATH_TARGET: TraversalParam = param(
    "target",
    TraversalParamType::Node,
    None,
    "The node the paths end at: an id, or a query of one value.",
);
const PATH_WEIGHT: TraversalParam = param(
    "weight",
    TraversalParamType::Param(ParamType::Weight),
    Some(Value::Null),
    "A non-negative weight per edge, summed along a path; null counts the edges.",
);

/// The communities `modularity` and `community_stats` score.
const COMMUNITIES: TraversalParam = param(
    "communities",
    TraversalParamType::Labels,
    None,
    "Each node's community: a query of two columns, node ids then labels of any type, at most \
     one row per node, such as (SELECT id, louvain FROM louvain(g)).",
);

const COMMUNITY_WEIGHT: TraversalParam = param(
    "weight",
    TraversalParamType::Param(ParamType::Weight),
    Some(Value::Null),
    "A non-negative weight per edge, a strength; null counts each edge once.",
);

/// `max_flow`'s, `max_flow_edges`' and `min_cut`'s parameters.
const FLOW_PARAMS: &[TraversalParam] = &[
    param(
        "source",
        TraversalParamType::Nodes,
        None,
        "The node the flow leaves: an id, or several (a list or a query of one column), any \
         of which the flow may leave.",
    ),
    param(
        "target",
        TraversalParamType::Nodes,
        None,
        "The node the flow reaches: an id, or several (a list or a query of one column), any \
         of which the flow may reach. None may be a source.",
    ),
    param(
        "capacity",
        TraversalParamType::Param(ParamType::Weight),
        Some(Value::Null),
        "A non-negative capacity per edge; null is 1 per edge.",
    ),
    DIRECTION,
    param(
        "max_steps",
        TraversalParamType::Param(ParamType::OptionalCount),
        Some(Value::Null),
        "Only paths of at most this many edges carry flow: 1 is the direct edges, 2 adds the \
         paths through one other node (nonstop and one-stop), 3 those through two (two-stop), \
         and so on; min_cut takes at most 3. Null, the default, allows any length, and so does \
         a limit of the number of nodes less 1 or more.",
    )
    .within(Range::at_least(1.0)),
];

/// `node_connectivity`'s and `min_node_cut`'s parameters.
const NODE_CUT_PARAMS: &[TraversalParam] = &[
    param(
        "source",
        TraversalParamType::Nodes,
        None,
        "The node to cut off: an id, or several (a list or a query of one column).",
    ),
    param(
        "target",
        TraversalParamType::Nodes,
        None,
        "The node to cut it off from: an id, or several (a list or a query of one column). \
         None may be a source.",
    ),
    DIRECTION,
];

/// The traversal called `name`.
pub fn lookup(name: &str) -> Option<&'static TraversalSpec> {
    TRAVERSALS.iter().find(|t| t.name == name)
}

/// A validated traversal call: which traversal, with every literal parameter
/// set. Its node ids and weight are the node's child plans.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Traversal {
    Hop {
        steps: u32,
        direction: Direction,
        /// Whether each seed has rows of its own, or the seeds are one
        /// source (URSA-180).
        per_seed: bool,
    },
    ShortestPath {
        direction: Direction,
    },
    Distances {
        direction: Direction,
        max_distance: Option<MaxDistance>,
    },
    /// The two factors and `restart` are kept as their bits, as `damping` is.
    RandomWalk {
        steps: u32,
        walks_per_node: u32,
        random_seed: Option<u64>,
        direction: Direction,
        return_factor: u64,
        in_out_factor: u64,
        restart: u64,
    },
    InducedEdges,
    MaxFlow {
        direction: Direction,
        max_hops: Option<u32>,
    },
    MaxFlowEdges {
        direction: Direction,
        max_hops: Option<u32>,
    },
    MinCut {
        direction: Direction,
        max_hops: Option<u32>,
    },
    NodeConnectivity {
        direction: Direction,
    },
    MinNodeCut {
        direction: Direction,
    },
    GlobalMinCut,
    /// `damping` and `tol` are kept as their bits, so a [`Traversal`] is
    /// `Eq`, `Ord` and `Hash`.
    PersonalizedPageRank {
        damping: u64,
        max_iter: u32,
        tol: u64,
        direction: Direction,
        /// Whether each seed has a result of its own, with a `seed` column
        /// ([`PER_SEED_PAGERANK`]), or the seeds are one source (URSA-226).
        per_seed: bool,
    },
    TopologicalSort {
        direction: Direction,
    },
    /// `from_source` is whether a source was given: one that is not a node
    /// reaches no cycle, where none looks in the whole graph.
    FindCycle {
        from_source: bool,
    },
    LongestPath {
        direction: Direction,
    },
    KShortestPaths {
        k: u32,
        direction: Direction,
    },
    AllShortestPaths {
        max_paths: u32,
        direction: Direction,
    },
    /// `min_similarity` is kept as its bits, as `damping` is.
    NodeSimilarity {
        scope: SimilarityScope,
        metric: SimilarityMetric,
        top_k: Option<u32>,
        min_similarity: Option<u64>,
        degree_cutoff: Option<u32>,
        direction: Direction,
    },
    BipartiteProjection {
        metric: ProjectionMetric,
        min_shared: u32,
        degree_cutoff: Option<u32>,
        direction: Direction,
    },
    BipartiteSets,
    MaxMatching,
    /// `resolution` is kept as its bits, as `damping` is.
    Modularity {
        resolution: u64,
    },
    CommunityStats,
    MixingMatrix {
        direction: Direction,
    },
    RichClub,
    DyadCensus,
    TriadCensus,
    BetweennessSubset {
        direction: Direction,
    },
    EdgeBetweennessSubset {
        direction: Direction,
    },
    GroupBetweenness {
        direction: Direction,
        normalized: bool,
    },
    MaximalCliques {
        min_size: u32,
        max_cliques: u32,
    },
    Rewire {
        swaps: Option<u32>,
        edges_as: RewireEdges,
        copies: Option<u32>,
        /// The one given, or drawn.
        seed: u64,
    },
    /// The probabilities of these are kept as their bits, as `damping` is.
    Cascade {
        probability: u64,
        direction: Direction,
        runs: u32,
        seed: Option<u64>,
    },
    CascadeSize {
        probability: u64,
        direction: Direction,
        runs: u32,
        seed: Option<u64>,
    },
    Sir {
        beta: u64,
        gamma: u64,
        steps: u32,
        direction: Direction,
        runs: u32,
        seed: Option<u64>,
    },
    InfluenceMaximization {
        k: u32,
        probability: u64,
        direction: Direction,
        runs: u32,
        seed: Option<u64>,
    },
    VoteRank {
        k: Option<u32>,
        direction: Direction,
    },
    ClosenessTopK {
        k: u32,
        direction: Direction,
        wf_improved: bool,
    },
    HarmonicTopK {
        k: u32,
        direction: Direction,
    },
    BrokerageRoles {
        /// Whether the call has the columns of what chance would give
        /// ([`EXPECTED_BROKERAGE`]).
        expected: bool,
    },
    TemporalReach {
        direction: Direction,
        window: Window,
    },
    EarliestArrival {
        direction: Direction,
        window: Window,
        /// The least wait at a node ([`super::times::after`]).
        min_transfer: i64,
    },
}

/// The edges a path over times may take, by the ticks of its ends
/// ([`super::times`]): those that depart at `start` or later and arrive at
/// `end` or earlier.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Window {
    pub start: Option<i64>,
    pub end: Option<i64>,
}

/// Which pairs `node_similarity` scores, by the node parameters given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SimilarityScope {
    /// Every node against the others.
    All,
    /// The nodes of `seeds` against the others.
    Seeds,
    /// The pairs of `pairs`.
    Pairs,
}

/// `distances`' `max_distance`: a finite number, at least 0. Compared and
/// hashed by its bits, so a [`Traversal`] is `Eq`, `Ord` and `Hash`.
#[derive(Debug, Clone, Copy)]
pub struct MaxDistance(pub f64);

impl PartialEq for MaxDistance {
    fn eq(&self, other: &Self) -> bool {
        self.0.to_bits() == other.0.to_bits()
    }
}

impl Eq for MaxDistance {}

impl std::hash::Hash for MaxDistance {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.0.to_bits().hash(state);
    }
}

impl PartialOrd for MaxDistance {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for MaxDistance {
    // `total_cmp` is equal exactly where the bits are.
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

impl Traversal {
    pub fn spec(&self) -> &'static TraversalSpec {
        let name = match self {
            Traversal::Hop { .. } => "hop",
            Traversal::ShortestPath { .. } => "shortest_path",
            Traversal::Distances { .. } => "distances",
            Traversal::RandomWalk { .. } => "random_walk",
            Traversal::InducedEdges => "induced_edges",
            Traversal::MaxFlow { .. } => "max_flow",
            Traversal::MaxFlowEdges { .. } => "max_flow_edges",
            Traversal::MinCut { .. } => "min_cut",
            Traversal::NodeConnectivity { .. } => "node_connectivity",
            Traversal::MinNodeCut { .. } => "min_node_cut",
            Traversal::GlobalMinCut => "global_min_cut",
            Traversal::PersonalizedPageRank { .. } => "personalized_pagerank",
            Traversal::TopologicalSort { .. } => "topological_sort",
            Traversal::FindCycle { .. } => "find_cycle",
            Traversal::LongestPath { .. } => "longest_path",
            Traversal::KShortestPaths { .. } => "k_shortest_paths",
            Traversal::AllShortestPaths { .. } => "all_shortest_paths",
            Traversal::NodeSimilarity { .. } => "node_similarity",
            Traversal::BipartiteProjection { .. } => "bipartite_projection",
            Traversal::BipartiteSets => "bipartite_sets",
            Traversal::MaxMatching => "max_matching",
            Traversal::Modularity { .. } => "modularity",
            Traversal::CommunityStats => "community_stats",
            Traversal::MixingMatrix { .. } => "mixing_matrix",
            Traversal::RichClub => "rich_club",
            Traversal::DyadCensus => "dyad_census",
            Traversal::TriadCensus => "triad_census",
            Traversal::BetweennessSubset { .. } => "betweenness_subset",
            Traversal::EdgeBetweennessSubset { .. } => "edge_betweenness_subset",
            Traversal::GroupBetweenness { .. } => "group_betweenness",
            Traversal::MaximalCliques { .. } => "maximal_cliques",
            Traversal::Rewire { .. } => "rewire",
            Traversal::TemporalReach { .. } => "temporal_reach",
            Traversal::EarliestArrival { .. } => "earliest_arrival",
            Traversal::Cascade { .. } => "cascade",
            Traversal::CascadeSize { .. } => "cascade_size",
            Traversal::Sir { .. } => "sir",
            Traversal::InfluenceMaximization { .. } => "influence_maximization",
            Traversal::VoteRank { .. } => "voterank",
            Traversal::ClosenessTopK { .. } => "closeness_top_k",
            Traversal::HarmonicTopK { .. } => "harmonic_top_k",
            Traversal::BrokerageRoles { .. } => "brokerage_roles",
        };
        lookup(name).expect("every traversal has a spec")
    }

    pub fn name(&self) -> &'static str {
        self.spec().name
    }

    /// The columns of this call: its spec's, but for
    /// `personalized_pagerank(per_seed => true)` and
    /// `brokerage_roles(expected => true)`, which have more
    /// ([`TraversalSpec::listed_outputs`] says so).
    pub fn outputs(&self) -> &'static [TraversalOutput] {
        match self {
            Traversal::PersonalizedPageRank { per_seed: true, .. } => PER_SEED_PAGERANK,
            Traversal::BrokerageRoles { expected: true } => EXPECTED_BROKERAGE,
            _ => self.spec().outputs,
        }
    }

    /// What this call says when `param` gives it no node: the word for one,
    /// and what that leaves it with (see `notices::none_given`). `None` for a
    /// parameter it can do without: one not given (`node_similarity`'s, and
    /// `find_cycle`'s, which then looks in the whole graph), or labels, which
    /// a node may lack. A call whose answer is otherwise explained says that
    /// instead (`mixing_matrix`, `brokerage_roles`).
    pub fn without(&self, param: &TraversalParam) -> Option<(&'static str, &'static str)> {
        let start = "there is nothing to start from";
        Some(match (self, param.name) {
            (Traversal::FindCycle { from_source: false }, _) => return None,
            (Traversal::NodeSimilarity { scope, .. }, name) => match (scope, name) {
                (SimilarityScope::Seeds, "seeds") => ("seed", "there is nothing to compare"),
                (SimilarityScope::Pairs, "pairs") => ("pair", "there is nothing to score"),
                _ => return None,
            },
            (Traversal::CommunityStats, _) => ("community", "there is nothing to score"),
            (_, "seeds") => ("seed", start),
            (_, "source") => ("source", start),
            (_, "target") => ("target", "there is nothing to reach"),
            (_, "nodes") => ("node", "the set is empty"),
            _ => return None,
        })
    }

    /// The literal parameter `name`'s value.
    fn value(&self, name: &str) -> Option<Value> {
        let seed = |s: Option<u64>| s.map_or(Value::Null, Value::UInt);
        Some(match (self, name) {
            (Traversal::Hop { steps, .. }, "steps")
            | (Traversal::RandomWalk { steps, .. }, "steps")
            | (Traversal::Sir { steps, .. }, "steps") => Value::UInt(u64::from(*steps)),
            (
                Traversal::Hop { per_seed, .. } | Traversal::PersonalizedPageRank { per_seed, .. },
                "per_seed",
            ) => Value::Bool(*per_seed),
            (Traversal::Hop { direction, .. }, "direction")
            | (Traversal::ShortestPath { direction }, "direction")
            | (Traversal::Distances { direction, .. }, "direction")
            | (Traversal::RandomWalk { direction, .. }, "direction")
            | (Traversal::MaxFlow { direction, .. }, "direction")
            | (Traversal::MaxFlowEdges { direction, .. }, "direction")
            | (Traversal::MinCut { direction, .. }, "direction")
            | (Traversal::NodeConnectivity { direction }, "direction")
            | (Traversal::MinNodeCut { direction }, "direction")
            | (Traversal::PersonalizedPageRank { direction, .. }, "direction")
            | (Traversal::TopologicalSort { direction }, "direction")
            | (Traversal::LongestPath { direction }, "direction")
            | (Traversal::KShortestPaths { direction, .. }, "direction")
            | (Traversal::AllShortestPaths { direction, .. }, "direction")
            | (Traversal::NodeSimilarity { direction, .. }, "direction")
            | (Traversal::BipartiteProjection { direction, .. }, "direction")
            | (Traversal::MixingMatrix { direction }, "direction")
            | (Traversal::BetweennessSubset { direction }, "direction")
            | (Traversal::EdgeBetweennessSubset { direction }, "direction")
            | (Traversal::GroupBetweenness { direction, .. }, "direction")
            | (Traversal::TemporalReach { direction, .. }, "direction")
            | (Traversal::EarliestArrival { direction, .. }, "direction")
            | (Traversal::Cascade { direction, .. }, "direction")
            | (Traversal::CascadeSize { direction, .. }, "direction")
            | (Traversal::Sir { direction, .. }, "direction")
            | (Traversal::InfluenceMaximization { direction, .. }, "direction")
            | (Traversal::VoteRank { direction, .. }, "direction")
            | (Traversal::ClosenessTopK { direction, .. }, "direction")
            | (Traversal::HarmonicTopK { direction, .. }, "direction") => {
                Value::Str(direction_name(*direction))
            }
            (Traversal::BrokerageRoles { expected }, "expected") => Value::Bool(*expected),
            (Traversal::GroupBetweenness { normalized, .. }, "normalized") => {
                Value::Bool(*normalized)
            }
            (Traversal::MaxFlow { max_hops, .. }, "max_steps")
            | (Traversal::MaxFlowEdges { max_hops, .. }, "max_steps")
            | (Traversal::MinCut { max_hops, .. }, "max_steps") => {
                max_hops.map_or(Value::Null, |k| Value::UInt(u64::from(k)))
            }
            (Traversal::KShortestPaths { k: n, .. }, "k")
            | (Traversal::AllShortestPaths { max_paths: n, .. }, "max_paths") => {
                Value::UInt(u64::from(*n))
            }
            (Traversal::MaximalCliques { min_size: n, .. }, "min_size")
            | (Traversal::MaximalCliques { max_cliques: n, .. }, "max_cliques") => {
                Value::UInt(u64::from(*n))
            }
            (Traversal::Distances { max_distance, .. }, "max_distance") => {
                max_distance.map_or(Value::Null, |m| Value::Float(m.0))
            }
            (Traversal::RandomWalk { walks_per_node, .. }, "walks_per_node") => {
                Value::UInt(u64::from(*walks_per_node))
            }
            (Traversal::RandomWalk { random_seed, .. }, "random_seed") => seed(*random_seed),
            (
                Traversal::RandomWalk {
                    return_factor: x, ..
                },
                "return_factor",
            )
            | (
                Traversal::RandomWalk {
                    in_out_factor: x, ..
                },
                "in_out_factor",
            )
            | (Traversal::RandomWalk { restart: x, .. }, "restart") => {
                Value::Float(f64::from_bits(*x))
            }
            (Traversal::PersonalizedPageRank { damping, .. }, "damping") => {
                Value::Float(f64::from_bits(*damping))
            }
            (Traversal::PersonalizedPageRank { tol, .. }, "tol") => {
                Value::Float(f64::from_bits(*tol))
            }
            (Traversal::PersonalizedPageRank { max_iter, .. }, "max_iter") => {
                Value::UInt(u64::from(*max_iter))
            }
            (Traversal::NodeSimilarity { metric, .. }, "metric") => Value::Str(metric.name()),
            (Traversal::NodeSimilarity { top_k: n, .. }, "top_k")
            | (
                Traversal::NodeSimilarity {
                    degree_cutoff: n, ..
                },
                "degree_cutoff",
            )
            | (
                Traversal::BipartiteProjection {
                    degree_cutoff: n, ..
                },
                "degree_cutoff",
            ) => n.map_or(Value::Null, |n| Value::UInt(u64::from(n))),
            (Traversal::NodeSimilarity { min_similarity, .. }, "min_similarity") => {
                min_similarity.map_or(Value::Null, |x| Value::Float(f64::from_bits(x)))
            }
            (Traversal::BipartiteProjection { metric, .. }, "metric") => Value::Str(metric.name()),
            (Traversal::BipartiteProjection { min_shared, .. }, "min_shared") => {
                Value::UInt(u64::from(*min_shared))
            }
            (Traversal::Rewire { swaps, .. }, "swaps") => {
                swaps.map_or(Value::Null, |n| Value::UInt(u64::from(n)))
            }
            (Traversal::Rewire { edges_as, .. }, "direction") => Value::Str(match edges_as {
                RewireEdges::Undirected => "both",
                _ => "out",
            }),
            (Traversal::Rewire { edges_as, .. }, "keep_reciprocal") => {
                Value::Bool(*edges_as == RewireEdges::KeepReciprocal)
            }
            (Traversal::Rewire { edges_as, .. }, "shuffle_reciprocal") => {
                Value::Bool(*edges_as == RewireEdges::ShuffleReciprocal)
            }
            (Traversal::Rewire { copies, .. }, "copies") => {
                copies.map_or(Value::Null, |n| Value::UInt(u64::from(n)))
            }
            (Traversal::Rewire { seed, .. }, "seed") => Value::UInt(*seed),
            (Traversal::Cascade { probability: x, .. }, "probability")
            | (Traversal::CascadeSize { probability: x, .. }, "probability")
            | (Traversal::InfluenceMaximization { probability: x, .. }, "probability")
            | (Traversal::Sir { beta: x, .. }, "beta")
            | (Traversal::Sir { gamma: x, .. }, "gamma") => Value::Float(f64::from_bits(*x)),
            (Traversal::Cascade { runs: n, .. }, "runs")
            | (Traversal::CascadeSize { runs: n, .. }, "runs")
            | (Traversal::Sir { runs: n, .. }, "runs")
            | (Traversal::InfluenceMaximization { runs: n, .. }, "runs")
            | (Traversal::InfluenceMaximization { k: n, .. }, "k")
            | (Traversal::ClosenessTopK { k: n, .. }, "k")
            | (Traversal::HarmonicTopK { k: n, .. }, "k") => Value::UInt(u64::from(*n)),
            (Traversal::ClosenessTopK { wf_improved, .. }, "wf_improved") => {
                Value::Bool(*wf_improved)
            }
            (Traversal::Cascade { seed: s, .. }, "seed")
            | (Traversal::CascadeSize { seed: s, .. }, "seed")
            | (Traversal::Sir { seed: s, .. }, "seed")
            | (Traversal::InfluenceMaximization { seed: s, .. }, "seed") => seed(*s),
            (Traversal::VoteRank { k, .. }, "k") => {
                k.map_or(Value::Null, |k| Value::UInt(u64::from(k)))
            }
            (Traversal::Modularity { resolution }, "resolution") => {
                Value::Float(f64::from_bits(*resolution))
            }
            _ => return None,
        })
    }

    /// This call, told which of its node parameters were given (in the
    /// spec's order) and whether it has a weight, which [`resolve`] does not
    /// see. Only `node_similarity`'s are optional: which it was given says
    /// what it compares, and what it then needs (URSA-181).
    pub fn given(self, nodes: &[bool], weighted: bool) -> Result<Traversal> {
        let Traversal::NodeSimilarity {
            metric,
            top_k,
            min_similarity,
            degree_cutoff,
            direction,
            ..
        } = self
        else {
            return Ok(self);
        };
        let f = self.name();
        if weighted && !metric.takes_weights() {
            return Err(plan(format!(
                "{f}(weight =>) needs metric => 'jaccard', 'overlap' or 'cosine'; '{}' has no \
                 weighted form",
                metric.name()
            )));
        }
        let scope = match nodes {
            [seeds, true] => {
                let with = [
                    ("seeds", *seeds),
                    ("top_k", top_k.is_some()),
                    ("min_similarity", min_similarity.is_some()),
                    ("degree_cutoff", degree_cutoff.is_some()),
                ];
                if let Some((name, _)) = with.iter().find(|(_, given)| *given) {
                    return Err(plan(format!(
                        "{f}(pairs =>) returns a row for every pair given, so it takes no \
                         '{name}'; filter its rows with WHERE instead"
                    )));
                }
                SimilarityScope::Pairs
            }
            [true, _] => SimilarityScope::Seeds,
            _ => SimilarityScope::All,
        };
        let bounded = top_k.is_some() || min_similarity.is_some_and(|x| f64::from_bits(x) > 0.0);
        if scope == SimilarityScope::All && !bounded {
            return Err(plan(format!(
                "{f}() can return a row for every pair of nodes, so it needs a limit: top_k => \
                 10 for each node's ten most similar, min_similarity => above 0, seeds => the \
                 nodes to compare, or pairs => {PAIRS_QUERY}"
            )));
        }
        Ok(Traversal::NodeSimilarity {
            scope,
            metric,
            top_k,
            min_similarity,
            degree_cutoff,
            direction,
        })
    }

    /// Sets the constant `name` (`start`, `end` or `min_transfer`) to `value`,
    /// where the edges' times are of type `ty`: [`resolve`] does not see
    /// these, as reading them takes that type. `argument` is how messages
    /// name it.
    pub(super) fn set_constant(
        &mut self,
        name: &str,
        argument: &str,
        value: &ScalarValue,
        ty: &DataType,
    ) -> Result<()> {
        use times::{bound, End};
        match (self, name) {
            (
                Traversal::TemporalReach { window, .. } | Traversal::EarliestArrival { window, .. },
                "start",
            ) => window.start = bound(argument, value, ty, End::First)?,
            (
                Traversal::TemporalReach { window, .. } | Traversal::EarliestArrival { window, .. },
                "end",
            ) => window.end = bound(argument, value, ty, End::Last)?,
            (Traversal::EarliestArrival { min_transfer, .. }, "min_transfer") => {
                *min_transfer = times::wait_ticks(argument, value, ty)?
            }
            (other, _) => unreachable!("{}() has no constant '{name}'", other.name()),
        }
        Ok(())
    }

    /// The Arrow schema of this call's rows (see [`TraversalSpec::schema`]):
    /// the spec's, without a column the call does not give.
    pub fn schema(
        &self,
        graph: &str,
        vertices: Option<&str>,
        edges: &str,
        id_type: &DataType,
        given_type: Option<&DataType>,
    ) -> Schema {
        let all =
            TraversalSpec::schema(self.outputs(), graph, vertices, edges, id_type, given_type);
        match self {
            // `copy`, the first.
            Traversal::Rewire { copies: None, .. } => Schema::new(all.fields()[1..].to_vec()),
            _ => all,
        }
    }

    /// The call as SQL would spell it, for `EXPLAIN`: the node arguments and
    /// the `expressions` given (the weight, or the times and the constants
    /// they are compared with) as written, then every literal parameter.
    pub fn display(&self, nodes: &[String], expressions: &[(&str, String)]) -> String {
        let mut nodes = nodes.iter();
        let parts: Vec<String> = self
            .spec()
            .params
            .iter()
            .filter_map(|p| {
                if p.takes_nodes() {
                    return nodes.next().map(|n| format!("{} => {n}", p.name));
                }
                if p.is_weight() || p.is_time() {
                    let given = expressions.iter().find(|(name, _)| *name == p.name);
                    return given.map(|(name, e)| format!("{name} => {e}"));
                }
                if p.name == "probability" && expressions.iter().any(|(name, _)| *name == "weight")
                {
                    return None;
                }
                self.value(p.name)
                    .map(|v| format!("{} => {}", p.name, sql_value(&v)))
            })
            .collect();
        format!("{}({})", self.name(), parts.join(", "))
    }
}

/// "hop() has no parameter 'n'; did you mean 'steps'? ...": `given` is the
/// argument's shape, if known, so the suggestion can take it (#415). `also`
/// are the parameters the call takes besides the function's own
/// ([`super::exclude::EXCLUSIONS`]; none for a generator, which reads no
/// graph).
pub fn unknown_param(
    spec: &TraversalSpec,
    name: &str,
    given: Option<Given>,
    also: &[&TraversalParam],
) -> DataFusionError {
    // The sample is of the sources, which these are given (URSA-192).
    if name == "sample" && ["betweenness_subset", "edge_betweenness_subset"].contains(&spec.name) {
        return plan(format!(
            "{}() takes no 'sample': it searches from the nodes of source only, so give fewer of \
             them for a cheaper run; {}(sample =>) estimates the paths between every pair of \
             nodes",
            spec.name,
            spec.name.trim_end_matches("_subset")
        ));
    }
    let params = || spec.params.iter().chain(also.iter().copied());
    let takers: Vec<Box<dyn Fn(Given) -> bool>> = params()
        .map(|p| Box::new(move |g| p.takes(g)) as Box<dyn Fn(Given) -> bool>)
        .collect();
    let entries: Vec<(&str, &dyn Fn(Given) -> bool)> = params()
        .zip(&takers)
        .map(|(p, t)| (p.name, t.as_ref()))
        .collect();
    plan(unknown_param_text(spec.name, name, given, &entries))
}

/// "random_walk() needs 'steps': random_walk(<graph>, ...)". A
/// `shortest_path` without a target points to `distances`, which needs none.
pub fn missing_param(spec: &TraversalSpec, param: &TraversalParam) -> DataFusionError {
    let hint = match (spec.name, param.name) {
        ("shortest_path", "target") => {
            let distances = lookup("distances").expect("distances has a spec");
            format!(
                ". For the distance to every node, use {}",
                distances.signature()
            )
        }
        _ => String::new(),
    };
    plan(format!(
        "{}() needs '{}': {}{hint}",
        spec.name,
        param.name,
        spec.signature()
    ))
}

/// "hop(seeds =>) must be node ids of graph 'karate', which are integers; got
/// 'a'": a node-id argument that is not of the graph's id type and does not
/// cast to it. `got` is the offending value as SQL writes it, or its type.
pub fn not_node_ids(
    function: &str,
    param: &TraversalParam,
    graph: &str,
    id_type: &DataType,
    got: &str,
) -> String {
    let (integer, string) = match param.ty {
        TraversalParamType::Node => (
            "a node id of graph '{graph}', which is an integer",
            "a node id of graph '{graph}', which is a string",
        ),
        _ => (
            "node ids of graph '{graph}', which are integers",
            "node ids of graph '{graph}', which are strings",
        ),
    };
    let expected = match id_type {
        DataType::Int64 => integer,
        _ => string,
    }
    .replace("{graph}", graph);
    if param.ty == TraversalParamType::Labels {
        return format!(
            "{function}({} =>): the first column must be {expected}; got {got}",
            param.name
        );
    }
    format!(
        "{function}({} =>) must be {expected}; got {got}",
        param.name
    )
}

/// Whether values of type `from` may be node ids of a graph whose ids have
/// type `id_type` (#271).
///
/// A node id is an integer or a string, whatever the graph's id type: on a
/// graph with integer ids a string must then parse exactly as an integer
/// (`'7'`, checked when the value is cast), and on a graph with string ids an
/// integer becomes its decimal string, which loses nothing. Every other type
/// is refused, even where Arrow would cast it: a float (`1.5`, or `2.0`), a
/// boolean or a date as a seed is almost certainly a mistake, and casting it
/// would quietly pick a node. NULL is accepted; it matches no node.
pub fn is_node_id_type(from: &DataType, id_type: &DataType) -> bool {
    debug_assert!(matches!(id_type, DataType::Int64 | DataType::Utf8));
    match from {
        DataType::Null | DataType::Utf8 | DataType::LargeUtf8 | DataType::Utf8View => true,
        DataType::Dictionary(_, values) => is_node_id_type(values, id_type),
        t => t.is_integer(),
    }
}

/// Whether `text` is exactly an integer, as a string seed on a graph with
/// integer ids must be (#271): digits, after an optional sign. Arrow's cast
/// also takes surrounding whitespace (`' 1'`); a seed does not.
pub fn is_integer_text(text: &str) -> bool {
    let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

/// The row of the first value in `values` that the node-id rule (#271)
/// refuses before any cast: any non-null value of a type node ids may not
/// have, or a string that is not exactly an integer on a graph with integer
/// ids. `None` when every value passes (it may still fail the cast: an integer
/// string out of range).
pub fn first_refused_node_id(values: &ArrayRef, id_type: &DataType) -> Option<usize> {
    let valid = |i: &usize| values.is_valid(*i);
    if !is_node_id_type(values.data_type(), id_type) {
        return (0..values.len()).find(valid);
    }
    if id_type != &DataType::Int64 || values.data_type().is_integer() {
        return None;
    }
    let text = cast(values, &DataType::Utf8).ok()?;
    let text = text.as_string::<i32>();
    (0..text.len()).find(|i| valid(i) && !is_integer_text(text.value(*i)))
}

/// Check one literal against a parameter, by the catalog's rules.
pub(super) fn check(
    spec: &TraversalSpec,
    param: &TraversalParam,
    literal: &Literal,
) -> Result<Value> {
    let name = param.name;
    let TraversalParamType::Param(ty) = param.ty else {
        return Err(DataFusionError::Internal(format!(
            "{}({name}) takes node ids, not a literal",
            spec.name
        )));
    };
    let expected = |want: Expected| {
        plan(format!(
            "{}({name} =>) must be {}; got {literal}",
            spec.name,
            expected_text(want)
        ))
    };
    let int = || match literal {
        Literal::Number(n) => n.parse::<i128>().ok(),
        _ => None,
    };
    let out_of_range = || {
        plan(format!(
            "{}({name} =>) must be {}; got {literal}",
            spec.name,
            range_text(&param.range).unwrap_or_else(|| "a number".into())
        ))
    };
    match ty {
        ParamType::Count => match int() {
            Some(i) if (0..=i128::from(u32::MAX)).contains(&i) => {
                if !param.range.contains(i as f64) {
                    return Err(out_of_range());
                }
                Ok(Value::UInt(i as u64))
            }
            _ => Err(expected(Expected::Count)),
        },
        ParamType::Bool => match literal {
            Literal::Boolean(b) => Ok(Value::Bool(*b)),
            _ => Err(expected(Expected::Bool)),
        },
        ParamType::Float => match literal {
            Literal::Number(n) => match n.parse::<f64>() {
                Ok(x) if !x.is_finite() => Err(expected(Expected::FiniteNumber)),
                Ok(x) if !param.range.contains(x) => Err(out_of_range()),
                Ok(x) => Ok(Value::Float(x)),
                Err(_) => Err(expected(Expected::FiniteNumber)),
            },
            _ => Err(expected(Expected::FiniteNumber)),
        },
        ParamType::OptionalCount => match (literal, int()) {
            (Literal::Null, _) => Ok(Value::Null),
            (_, Some(i)) if (0..=i128::from(u32::MAX)).contains(&i) => {
                if !param.range.contains(i as f64) {
                    return Err(plan(format!(
                        "{}({name} =>) must be {}; got {literal}",
                        spec.name,
                        range_text(&param.range).unwrap_or_else(|| "a number".into())
                    )));
                }
                Ok(Value::UInt(i as u64))
            }
            _ => Err(expected(Expected::CountOrNull)),
        },
        ParamType::OptionalFloat => match literal {
            Literal::Null => Ok(Value::Null),
            Literal::Number(n) => match n.parse::<f64>() {
                Ok(x) if !x.is_finite() => Err(expected(Expected::FiniteNumber)),
                Ok(x) if !param.range.contains(x) => Err(plan(format!(
                    "{}({name} =>) must be {}; got {literal}",
                    spec.name,
                    range_text(&param.range).unwrap_or_else(|| "a number".into())
                ))),
                Ok(x) => Ok(Value::Float(x)),
                Err(_) => Err(expected(Expected::NumberOrNull)),
            },
            _ => Err(expected(Expected::NumberOrNull)),
        },
        ParamType::Seed => match (literal, int()) {
            (Literal::Null, _) => Ok(Value::Null),
            (_, Some(i)) if (0..=i128::from(u64::MAX)).contains(&i) => Ok(Value::UInt(i as u64)),
            _ => Err(expected(Expected::Seed)),
        },
        ParamType::Direction(choices) => match literal {
            Literal::String(s) => {
                // In any case (#415). 'undirected' points to 'both' only
                // where there is one.
                let s = match choices.contains(&"both") {
                    true => direction_arg(spec.name, name, s)?,
                    false => s.to_lowercase(),
                };
                match choices.iter().find(|c| **c == s.as_str()) {
                    Some(c) => Ok(Value::Str(c)),
                    None => {
                        let options: Vec<String> =
                            choices.iter().map(|o| format!("'{o}'")).collect();
                        Err(plan(format!(
                            "{}({name} => {literal}) is not supported; use one of {}",
                            spec.name,
                            options.join(", ")
                        )))
                    }
                }
            }
            _ => {
                let options: Vec<String> = choices.iter().map(|o| format!("'{o}'")).collect();
                Err(plan(format!(
                    "{}({name} => {literal}) is not supported; use one of {}",
                    spec.name,
                    options.join(", ")
                )))
            }
        },
        ParamType::Choice(choices) => {
            let chosen = match literal {
                Literal::String(s) => choices.iter().find(|c| *c == s),
                _ => None,
            };
            chosen.map(|c| Value::Str(c)).ok_or_else(|| {
                let options: Vec<String> = choices.iter().map(|o| format!("'{o}'")).collect();
                plan(format!(
                    "{}({name} => {literal}) is not supported; use one of {}",
                    spec.name,
                    options.join(", ")
                ))
            })
        }
        other => Err(DataFusionError::Internal(format!(
            "{}({name}): no check for a parameter of type {other:?}",
            spec.name
        ))),
    }
}

/// Resolve a traversal's literal arguments (names normalized and known, none
/// repeated; node ids and the weight already taken out by the caller) to a
/// [`Traversal`].
pub fn resolve(spec: &'static TraversalSpec, literals: &[(String, Literal)]) -> Result<Traversal> {
    let mut values: Vec<(&'static str, Value)> = Vec::new();
    for p in spec.params {
        let TraversalParamType::Param(ty) = p.ty else {
            continue;
        };
        if ty.is_expression() {
            continue;
        }
        let value = match literals.iter().find(|(n, _)| n == p.name) {
            Some((_, literal)) => check(spec, p, literal)?,
            None => p.default.ok_or_else(|| missing_param(spec, p))?,
        };
        values.push((p.name, value));
    }
    let get = |name: &str| {
        values
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| *v)
            .expect("every literal parameter has a value")
    };
    let count = |name: &str| match get(name) {
        Value::UInt(u) => u as u32,
        other => unreachable!("a count is checked: {other:?}"),
    };
    let seed = |name: &str| match get(name) {
        Value::UInt(u) => Some(u),
        _ => None,
    };
    let float = |name: &str| match get(name) {
        Value::Float(x) => x,
        Value::UInt(u) => u as f64,
        other => unreachable!("a number is checked: {other:?}"),
    };
    let optional_count = |name: &str| match get(name) {
        Value::UInt(u) => Some(u as u32),
        _ => None,
    };
    let direction = |name: &str| match get(name) {
        Value::Str(s) => parse_direction(s).expect("a direction is checked"),
        other => unreachable!("a direction is checked: {other:?}"),
    };
    Ok(match spec.name {
        "hop" => Traversal::Hop {
            steps: count("steps"),
            direction: direction("direction"),
            per_seed: get("per_seed") == Value::Bool(true),
        },
        "shortest_path" => Traversal::ShortestPath {
            direction: direction("direction"),
        },
        "distances" => Traversal::Distances {
            direction: direction("direction"),
            max_distance: match get("max_distance") {
                Value::Float(x) => Some(MaxDistance(x)),
                _ => None,
            },
        },
        "random_walk" => Traversal::RandomWalk {
            steps: count("steps"),
            walks_per_node: count("walks_per_node"),
            random_seed: seed("random_seed"),
            direction: direction("direction"),
            return_factor: float("return_factor").to_bits(),
            in_out_factor: float("in_out_factor").to_bits(),
            restart: float("restart").to_bits(),
        },
        "induced_edges" => Traversal::InducedEdges,
        "max_flow" => Traversal::MaxFlow {
            direction: direction("direction"),
            max_hops: optional_count("max_steps"),
        },
        "max_flow_edges" => Traversal::MaxFlowEdges {
            direction: direction("direction"),
            max_hops: optional_count("max_steps"),
        },
        "min_cut" => Traversal::MinCut {
            direction: direction("direction"),
            max_hops: optional_count("max_steps"),
        },
        "node_connectivity" => Traversal::NodeConnectivity {
            direction: direction("direction"),
        },
        "min_node_cut" => Traversal::MinNodeCut {
            direction: direction("direction"),
        },
        "global_min_cut" => Traversal::GlobalMinCut,
        "personalized_pagerank" => Traversal::PersonalizedPageRank {
            damping: float("damping").to_bits(),
            max_iter: count("max_iter"),
            tol: float("tol").to_bits(),
            direction: direction("direction"),
            per_seed: get("per_seed") == Value::Bool(true),
        },
        "topological_sort" => Traversal::TopologicalSort {
            direction: direction("direction"),
        },
        // Without a source, the relation planner says so.
        "find_cycle" => Traversal::FindCycle { from_source: true },
        "longest_path" => Traversal::LongestPath {
            direction: direction("direction"),
        },
        "k_shortest_paths" => Traversal::KShortestPaths {
            k: count("k"),
            direction: direction("direction"),
        },
        "all_shortest_paths" => Traversal::AllShortestPaths {
            max_paths: count("max_paths"),
            direction: direction("direction"),
        },
        "node_similarity" => Traversal::NodeSimilarity {
            // What was given sets it (`Traversal::given`).
            scope: SimilarityScope::All,
            metric: match get("metric") {
                Value::Str(s) => SimilarityMetric::parse(s).expect("a choice is checked"),
                other => unreachable!("a choice is checked: {other:?}"),
            },
            top_k: optional_count("top_k"),
            min_similarity: match get("min_similarity") {
                Value::Float(x) => Some(x.to_bits()),
                _ => None,
            },
            degree_cutoff: optional_count("degree_cutoff"),
            direction: direction("direction"),
        },
        "bipartite_projection" => Traversal::BipartiteProjection {
            metric: match get("metric") {
                Value::Str(s) => ProjectionMetric::parse(s).expect("a choice is checked"),
                other => unreachable!("a choice is checked: {other:?}"),
            },
            min_shared: count("min_shared"),
            degree_cutoff: optional_count("degree_cutoff"),
            direction: direction("direction"),
        },
        "bipartite_sets" => Traversal::BipartiteSets,
        "max_matching" => Traversal::MaxMatching,
        "modularity" => Traversal::Modularity {
            resolution: float("resolution").to_bits(),
        },
        "community_stats" => Traversal::CommunityStats,
        "mixing_matrix" => Traversal::MixingMatrix {
            direction: direction("direction"),
        },
        "rich_club" => Traversal::RichClub,
        "dyad_census" => Traversal::DyadCensus,
        "triad_census" => Traversal::TriadCensus,
        "betweenness_subset" => Traversal::BetweennessSubset {
            direction: direction("direction"),
        },
        "edge_betweenness_subset" => Traversal::EdgeBetweennessSubset {
            direction: direction("direction"),
        },
        "group_betweenness" => Traversal::GroupBetweenness {
            direction: direction("direction"),
            normalized: get("normalized") == Value::Bool(true),
        },
        "maximal_cliques" => Traversal::MaximalCliques {
            min_size: count("min_size"),
            max_cliques: count("max_cliques"),
        },
        "rewire" => {
            let set = |name| get(name) == Value::Bool(true);
            let (keep, shuffle) = (set("keep_reciprocal"), set("shuffle_reciprocal"));
            if keep && shuffle {
                return Err(plan(
                    "rewire() takes keep_reciprocal => true, which leaves pairs with an edge each \
                     way where they are, or shuffle_reciprocal => true, which swaps them with \
                     each other, not both"
                        .into(),
                ));
            }
            let directed = direction("direction") == Direction::Out;
            if (keep || shuffle) && !directed {
                let name = if keep {
                    "keep_reciprocal"
                } else {
                    "shuffle_reciprocal"
                };
                return Err(plan(format!(
                    "rewire({name} => true) needs direction => 'out': with 'both' an edge has no \
                     direction, so no pair has one each way"
                )));
            }
            Traversal::Rewire {
                swaps: optional_count("swaps"),
                edges_as: match directed {
                    _ if keep => RewireEdges::KeepReciprocal,
                    _ if shuffle => RewireEdges::ShuffleReciprocal,
                    true => RewireEdges::Directed,
                    false => RewireEdges::Undirected,
                },
                copies: optional_count("copies"),
                seed: seed("seed").unwrap_or_else(super::generator::drawn_seed),
            }
        }
        "temporal_reach" => Traversal::TemporalReach {
            direction: direction("direction"),
            window: Window::default(),
        },
        "earliest_arrival" => Traversal::EarliestArrival {
            direction: direction("direction"),
            window: Window::default(),
            min_transfer: 0,
        },
        "cascade" => Traversal::Cascade {
            probability: float("probability").to_bits(),
            direction: direction("direction"),
            runs: count("runs"),
            seed: seed("seed"),
        },
        "cascade_size" => Traversal::CascadeSize {
            probability: float("probability").to_bits(),
            direction: direction("direction"),
            runs: count("runs"),
            seed: seed("seed"),
        },
        "sir" => Traversal::Sir {
            beta: float("beta").to_bits(),
            gamma: float("gamma").to_bits(),
            steps: count("steps"),
            direction: direction("direction"),
            runs: count("runs"),
            seed: seed("seed"),
        },
        "influence_maximization" => Traversal::InfluenceMaximization {
            k: count("k"),
            probability: float("probability").to_bits(),
            direction: direction("direction"),
            runs: count("runs"),
            seed: seed("seed"),
        },
        "voterank" => Traversal::VoteRank {
            k: optional_count("k"),
            direction: direction("direction"),
        },
        "closeness_top_k" => Traversal::ClosenessTopK {
            k: count("k"),
            direction: direction("direction"),
            wf_improved: get("wf_improved") == Value::Bool(true),
        },
        "harmonic_top_k" => Traversal::HarmonicTopK {
            k: count("k"),
            direction: direction("direction"),
        },
        "brokerage_roles" => Traversal::BrokerageRoles {
            expected: get("expected") == Value::Bool(true),
        },
        other => unreachable!("no traversal {other}"),
    })
}

/// Refuses a `probability` given to a cascade beside a `weight`, which is one
/// for each edge. `given` are the literal arguments.
pub fn one_chance(spec: &TraversalSpec, given: &[(String, Literal)], weighted: bool) -> Result<()> {
    if weighted && given.iter().any(|(name, _)| name == "probability") {
        return Err(plan(format!(
            "{}() takes probability => for every edge, or weight => for each its own, not both",
            spec.name
        )));
    }
    Ok(())
}

/// Run `traversal` over a graph. `nodes` holds, per node parameter in order,
/// its ids as dense indexes (`None` for an id not in the graph or a null), one
/// list per column for pairs (a call that takes labels goes to
/// [`batch_masked`]);
/// `weights` is one `f64` per edge row for a weighted shortest path or
/// distances;
/// `edge_row` gives the edge table's row of an edge of the index (see
/// `GraphIndex::edge_row`).
pub fn batch(
    topology: &Topology,
    ids: &IdMap,
    traversal: &Traversal,
    nodes: &[Vec<Option<u32>>],
    weights: Option<&[f64]>,
    edge_row: &dyn Fn(u32) -> u64,
    schema: Arc<Schema>,
) -> Result<RecordBatch> {
    let from = Ids {
        ids,
        order: topology.nodes_in_original_order(),
    };
    let columns = Columns::all(schema);
    let edge_columns: Vec<&[f64]> = weights.into_iter().collect();
    batch_masked(
        topology,
        ids,
        traversal,
        nodes,
        None,
        None,
        &edge_columns,
        edge_row,
        &columns,
        None,
        None,
        &mut || {},
    )
    .and_then(|(rows, _)| rows.one(from))
}

/// [`batch`], of the columns `columns` gives: the traversal is the same, and
/// a column not given is not built (the ids of its nodes are not read,
/// URSA-76). It runs over the graph without what `left_out` leaves out
/// (`exclude =>`, `exclude_edges =>`, URSA-131): the traversal follows only
/// the edges its mask keeps, and an excluded node is as an id not in the
/// graph, so a seed, source or target that is one gives no rows. Its rows are
/// given in as many batches as their ids take (URSA-45). Beside them, what a front end should say about it: a run that stopped at its
/// `max_iter` (`personalized_pagerank`) or `max_paths`
/// (`all_shortest_paths`). `labels` are those of a call that takes them
/// ([`TraversalParamType::Labels`]), and `node_weights` one weight per id of
/// the nodes that were given them ([`TraversalParamType::WeightedNodes`]).
/// `edge_columns` is the weights, if there are any, or the edges' times
/// ([`super::times`]): one column, or their departures then their arrivals.
/// `n_source` is, for edges between two vertex tables, how many nodes are of
/// the source's: the first in node order ([`super::sides`]).
/// `searched` is called once, when the search is done and only the columns
/// are left to build, so a caller can time the two apart.
#[allow(clippy::too_many_arguments)]
pub(crate) fn batch_masked(
    topology: &Topology,
    ids: &IdMap,
    traversal: &Traversal,
    nodes: &[Vec<Option<u32>>],
    labels: Option<&NodeLabels>,
    node_weights: Option<&[f64]>,
    edge_columns: &[&[f64]],
    edge_row: &dyn Fn(u32) -> u64,
    columns: &Columns,
    left_out: Option<&Masked>,
    n_source: Option<u32>,
    searched: &mut dyn FnMut(),
) -> Result<(GraphRows, Vec<Caveat>)> {
    let mut caveats = Vec::new();
    let weights = edge_columns.first().copied();
    // A column, built when it is asked for.
    enum Build<'a> {
        Array(Box<dyn FnOnce() -> ArrayRef + 'a>),
        /// Node ids, read once the rows are cut into batches.
        Nodes(Box<dyn FnOnce() -> UInt32Array + 'a>),
    }
    let node = |dense: Vec<u32>| Build::Nodes(Box::new(move || UInt32Array::from(dense)));
    // Each row's predecessor; null for a row with none.
    let before = |before: Vec<Option<u32>>, node: &[u32]| {
        // Under a null, the row's own node.
        let nulls: NullBuffer = before.iter().map(Option::is_some).collect();
        let rows = before.iter().zip(node).map(|(p, v)| p.unwrap_or(*v));
        let nodes = UInt32Array::new(rows.collect(), Some(nulls));
        Build::Nodes(Box::new(move || nodes))
    };
    let int = |values: Vec<i64>| {
        Build::Array(Box::new(move || {
            Arc::new(Int64Array::from(values)) as ArrayRef
        }))
    };
    let mask = left_out.map(|l| &l.mask);
    // An excluded node is not in the graph.
    let kept: Vec<Vec<Option<u32>>>;
    let nodes = match left_out {
        Some(l) if l.keep.is_some() => {
            kept = nodes
                .iter()
                .map(|ids| ids.iter().map(|d| d.filter(|&v| l.keeps(v))).collect())
                .collect();
            kept.as_slice()
        }
        _ => nodes,
    };
    // How many nodes the graph has without the excluded ones.
    let n_kept = || match left_out.and_then(|l| l.keep.as_ref()) {
        Some(keep) => keep.iter().filter(|&&k| k).count(),
        None => topology.n_nodes(),
    };
    // An id not in the graph reaches nothing (#225).
    let known = |i: usize| -> Vec<u32> { nodes[i].iter().flatten().copied().collect() };
    // The same as a set, in the order given: a seed the caller's list or query
    // repeats has its rows once. (The kernels that read their nodes as one
    // set ignore repeats themselves.)
    let distinct = |i: usize| -> Vec<u32> {
        let mut seen = HashSet::new();
        let mut set = known(i);
        set.retain(|&v| seen.insert(v));
        set
    };
    // Each node's side, where the sides are two vertex tables: 0 for the
    // source's, 1 for the destination's.
    let table_of_each = || {
        n_source.map(|n| {
            (0..topology.n_nodes() as u32)
                .map(|v| u8::from(topology.original_id(v) >= n))
                .collect::<Vec<u8>>()
        })
    };
    let (rows, builds): (usize, Vec<Build>) = match *traversal {
        Traversal::Hop {
            steps,
            direction,
            per_seed: false,
        } => {
            let seeds = known(0);
            let (reached, distance) =
                k_hop_from_set_masked(topology, mask, &seeds, steps, direction);
            let reached = ScalarBuffer::from(reached);
            let steps_out: Vec<i64> = distance.iter().map(|&d| i64::from(d)).collect();
            let nodes = reached.clone();
            (
                reached.len(),
                vec![
                    // Which seed is nearest takes a second pass over the
                    // edges, made only when the column is read.
                    Build::Nodes(Box::new(move || {
                        let nearest = nearest_seeds_masked(
                            topology, mask, &seeds, &nodes, &distance, direction,
                        );
                        UInt32Array::from(nearest)
                    })),
                    Build::Nodes(Box::new(move || UInt32Array::new(reached, None))),
                    int(steps_out),
                ],
            )
        }
        Traversal::Hop {
            steps,
            direction,
            per_seed: true,
        } => {
            let (seed, reached, distance) =
                k_hop_distances_masked(topology, mask, &distinct(0), steps, direction);
            let distance: Vec<i64> = distance.into_iter().map(i64::from).collect();
            (
                distance.len(),
                vec![node(seed), node(reached), int(distance)],
            )
        }
        Traversal::ShortestPath { direction } => {
            let one = |i: usize| nodes[i].first().copied().flatten();
            let route = match (one(0), one(1)) {
                (Some(source), Some(target)) => match weights {
                    Some(w) => shortest_path_weighted_with_cost_masked(
                        topology, mask, w, source, target, direction,
                    )
                    .map(|(path, costs)| (path, Some(costs))),
                    None => shortest_path_masked(topology, mask, source, target, direction)
                        .map(|path| (path, None)),
                },
                _ => None,
            };
            let (mut src, mut dst, mut step, mut cost) = (vec![], vec![], vec![], vec![]);
            if let Some((path, costs)) = route {
                for (i, pair) in path.windows(2).enumerate() {
                    src.push(pair[0]);
                    dst.push(pair[1]);
                    step.push(i as i64);
                    // The cost to this edge's end: the settled distance when
                    // weighted, the edge count otherwise.
                    cost.push(match &costs {
                        Some(c) => c[i + 1],
                        None => (i + 1) as f64,
                    });
                }
            }
            (
                step.len(),
                vec![
                    node(src),
                    node(dst),
                    int(step),
                    Build::Array(Box::new(move || Arc::new(Float64Array::from(cost)))),
                ],
            )
        }
        Traversal::Distances {
            direction,
            max_distance,
        } => {
            let reached = distances_from_set_masked(
                topology,
                mask,
                weights,
                &known(0),
                max_distance.map(|m| m.0),
                direction,
            );
            let hops: Vec<i64> = reached.hops.iter().map(|&h| i64::from(h)).collect();
            // A source's predecessor is null.
            let predecessor = before(reached.predecessor, &reached.node);
            let distance = reached.distance;
            (
                hops.len(),
                vec![
                    node(reached.node),
                    Build::Array(Box::new(move || Arc::new(Float64Array::from(distance)))),
                    int(hops),
                    predecessor,
                ],
            )
        }
        Traversal::RandomWalk {
            steps,
            walks_per_node,
            random_seed,
            direction,
            return_factor,
            in_out_factor,
            restart,
        } => {
            finite_weights(traversal.name(), weights)?;
            let walks = random_walk_with(
                topology,
                mask,
                weights,
                &distinct(0),
                steps,
                walks_per_node,
                random_seed,
                WalkOptions {
                    direction,
                    return_factor: f64::from_bits(return_factor),
                    in_out_factor: f64::from_bits(in_out_factor),
                    restart: f64::from_bits(restart),
                },
            );
            // A walk's rows are together, and its row at step 0 is its start.
            let ids = ScalarBuffer::from(walks.node);
            let step = ScalarBuffer::from(walks.step);
            let (nodes, steps) = (ids.clone(), step.clone());
            let start = move || {
                let mut start = 0;
                let rows = nodes.iter().zip(steps.iter()).map(|(&v, &step)| {
                    if step == 0 {
                        start = v;
                    }
                    start
                });
                UInt32Array::from_iter_values(rows)
            };
            (
                step.len(),
                vec![
                    int(walks.walk_id),
                    Build::Array(Box::new(move || Arc::new(Int64Array::new(step, None)))),
                    Build::Nodes(Box::new(move || UInt32Array::new(ids, None))),
                    Build::Nodes(Box::new(start)),
                ],
            )
        }
        Traversal::InducedEdges => {
            // An id not in the graph is on no edge (#225), as for `hop`.
            let mut edges = induced_edges(topology, &known(0));
            if let Some(mask) = mask {
                // An excluded node is not in the set; an excluded edge is
                // not among its edges.
                let keep: Vec<bool> = edges.edge.iter().map(|&e| mask.keep(e)).collect();
                let kept = |v: &mut Vec<u32>| {
                    let mut k = keep.iter();
                    v.retain(|_| *k.next().expect("one flag per edge"));
                };
                kept(&mut edges.src);
                kept(&mut edges.dst);
                kept(&mut edges.edge);
            }
            let rows: Vec<i64> = edges.edge.iter().map(|&e| edge_row(e) as i64).collect();
            (
                rows.len(),
                vec![node(edges.src), node(edges.dst), int(rows)],
            )
        }
        Traversal::Rewire {
            swaps,
            edges_as,
            copies,
            seed,
        } => {
            let n = copies.unwrap_or(1);
            let swaps = swaps.map(u64::from);
            let (src, dst) = rewire_copies(topology, mask, edges_as, swaps, n, seed).map_err(
                |OutOfMemory(bytes)| {
                    DataFusionError::ResourcesExhausted(format!(
                        "rewire() needs {bytes} bytes of memory, which could not be had"
                    ))
                },
            )?;
            let rows = src.len();
            let mut built = vec![node(src), node(dst)];
            if copies.is_some() {
                // As many rows for each.
                let copy = (0..rows).map(move |row| (row / (rows / n as usize)) as i64 + 1);
                let copy = move || Arc::new(Int64Array::from_iter_values(copy)) as ArrayRef;
                built.insert(0, Build::Array(Box::new(copy)));
            }
            (rows, built)
        }
        Traversal::TemporalReach { direction, window } => {
            let ty = columns.full().field(1).data_type().clone();
            let at = edge_times(traversal.name(), edge_columns, mask, edge_row)?;
            let table = Timetable {
                times: at,
                ready: |t| t,
                start: window.start,
                end: window.end,
            };
            let found = temporal_reach(topology, mask, &known(0), direction, &table);
            // A seed's predecessor is null. So is its arrival, without a
            // start.
            let arrival = found.arrival.iter().zip(&found.predecessor);
            let arrival = arrival.map(|(&t, p)| p.map_or(window.start, |_| Some(t)));
            let arrival = times::column(arrival, &ty)?;
            let predecessor = before(found.predecessor, &found.node);
            (
                found.node.len(),
                vec![
                    node(found.node),
                    Build::Array(Box::new(move || arrival)),
                    int(found.hops.into_iter().map(i64::from).collect()),
                    predecessor,
                ],
            )
        }
        Traversal::EarliestArrival {
            direction,
            window,
            min_transfer,
        } => {
            let ty = columns.full().field(4).data_type().clone();
            let at = edge_times(traversal.name(), edge_columns, mask, edge_row)?;
            let table = Timetable {
                times: at,
                ready: |t| times::after(t, min_transfer, &ty),
                start: window.start,
                end: window.end,
            };
            let one = |i: usize| nodes[i].first().copied().flatten();
            // An id not in the graph is on no path.
            let path = match (one(0), one(1)) {
                (Some(s), Some(t)) => earliest_arrival(topology, mask, s, t, direction, &table),
                _ => Default::default(),
            };
            let taken = |of: fn((i64, i64)) -> i64| {
                times::column(path.edge.iter().map(|&e| Some(of((table.times)(e)))), &ty)
            };
            let (departure, arrival) = (taken(|t| t.0)?, taken(|t| t.1)?);
            let rows: Vec<i64> = path.edge.iter().map(|&e| edge_row(e) as i64).collect();
            let step = (0..rows.len() as i64).collect();
            (
                rows.len(),
                vec![
                    node(path.src),
                    node(path.dst),
                    int(rows),
                    int(step),
                    Build::Array(Box::new(move || departure)),
                    Build::Array(Box::new(move || arrival)),
                ],
            )
        }
        Traversal::Cascade {
            probability,
            direction,
            runs,
            seed,
        } => {
            let chance = chance(traversal.name(), probability, weights)?;
            let found = cascade(topology, mask, chance, &known(0), direction, runs, seed);
            // An excluded node is not in the graph: no row.
            let nodes: Vec<u32> = (0..topology.n_nodes() as u32)
                .map(|o| topology.node_of_original(o))
                .filter(|&v| left_out.is_none_or(|l| l.keeps(v)))
                .collect();
            let of = nodes.clone();
            let found = Rc::new(found);
            let counts = Rc::clone(&found);
            let share = move || -> ArrayRef {
                let share = |&v: &u32| f64::from(counts.reached[v as usize]) / f64::from(runs);
                Arc::new(of.iter().map(share).collect::<Float64Array>())
            };
            let of = nodes.clone();
            let step = move || -> ArrayRef {
                let mean = |&v: &u32| {
                    let (count, sum) = (found.reached[v as usize], found.steps[v as usize]);
                    (count > 0).then(|| sum as f64 / f64::from(count))
                };
                Arc::new(of.iter().map(mean).collect::<Float64Array>())
            };
            (
                nodes.len(),
                vec![
                    node(nodes),
                    Build::Array(Box::new(share)),
                    Build::Array(Box::new(step)),
                ],
            )
        }
        Traversal::CascadeSize {
            probability,
            direction,
            runs,
            seed,
        } => {
            let chance = chance(traversal.name(), probability, weights)?;
            let sizes = cascade_sizes(topology, mask, chance, &known(0), direction, runs, seed);
            let total: u64 = sizes.iter().map(|&s| u64::from(s)).sum();
            let mean = total as f64 / f64::from(runs);
            let squares: f64 = sizes.iter().map(|&s| (f64::from(s) - mean).powi(2)).sum();
            let stddev = (runs > 1).then(|| (squares / f64::from(runs - 1)).sqrt());
            let end = |s: Option<&u32>| vec![s.copied().map_or(0, i64::from)];
            (
                1,
                vec![
                    Build::Array(Box::new(move || Arc::new(Float64Array::from(vec![mean])))),
                    Build::Array(Box::new(move || Arc::new(Float64Array::from(vec![stddev])))),
                    int(end(sizes.iter().min())),
                    int(end(sizes.iter().max())),
                ],
            )
        }
        Traversal::Sir {
            beta,
            gamma,
            steps,
            direction,
            runs,
            seed,
        } => {
            let (beta, gamma) = (f64::from_bits(beta), f64::from_bits(gamma));
            let seeds = known(0);
            let found = sir(
                topology, mask, beta, gamma, &seeds, direction, steps, runs, seed,
            );
            // From what happened in each step to how many are in each state
            // after it, summed over the runs and then divided.
            let rows = steps as usize + 1;
            let everyone = n_kept() as u64 * u64::from(runs);
            let (mut infections, mut recoveries) = (0u64, 0u64);
            let mut states = [vec![], vec![], vec![]];
            for step in 0..rows {
                infections += found.infections.get(step).unwrap_or(&0);
                recoveries += found.recoveries.get(step).unwrap_or(&0);
                let now = [everyone - infections, infections - recoveries, recoveries];
                for (state, count) in states.iter_mut().zip(now) {
                    state.push(count as f64 / f64::from(runs));
                }
            }
            let mut builds = vec![int((0..rows as i64).collect())];
            for state in states {
                builds.push(Build::Array(Box::new(move || {
                    Arc::new(Float64Array::from(state))
                })));
            }
            (rows, builds)
        }
        Traversal::InfluenceMaximization {
            k,
            probability,
            direction,
            runs,
            seed,
        } => {
            let chance = chance(traversal.name(), probability, weights)?;
            let keep = |v| left_out.is_none_or(|l| l.keeps(v));
            let found =
                influence_maximization(topology, mask, keep, chance, k, direction, runs, seed);
            let found = found.map_err(|OutOfMemory(bytes)| {
                DataFusionError::ResourcesExhausted(format!(
                    "{}(runs => {runs}) needs {bytes} bytes, a bit for each node in each run, \
                     and could not get them; use fewer runs",
                    traversal.name()
                ))
            })?;
            let mut total = 0;
            let spread: Vec<f64> = found
                .gain
                .iter()
                .map(|gain| {
                    total += gain;
                    total as f64 / f64::from(runs)
                })
                .collect();
            let gain = found.gain.iter().map(|&g| g as f64 / f64::from(runs));
            let gain: Vec<f64> = gain.collect();
            (
                gain.len(),
                vec![
                    int((1..=gain.len() as i64).collect()),
                    node(found.node),
                    Build::Array(Box::new(move || Arc::new(Float64Array::from(gain)))),
                    Build::Array(Box::new(move || Arc::new(Float64Array::from(spread)))),
                ],
            )
        }
        Traversal::VoteRank { k, direction } => {
            let elected = voterank(topology, mask, n_kept(), k, direction);
            let rank = (1..=elected.len() as i64).collect();
            (elected.len(), vec![int(rank), node(elected)])
        }
        Traversal::ClosenessTopK { k, direction, .. }
        | Traversal::HarmonicTopK { k, direction } => {
            let run = |t: &Topology, w: Option<&[f64]>, m: Option<&EdgeMask>| match *traversal {
                Traversal::ClosenessTopK { wf_improved, .. } => {
                    closeness_top_k(t, w, m, k as usize, direction, wf_improved)
                }
                _ => harmonic_top_k(t, w, m, k as usize, direction),
            };
            let top = match left_out.and_then(|l| l.keep.as_ref()) {
                // The graph closeness() runs over, so that a score counts the
                // same nodes and adds in the same order.
                Some(keep) => {
                    let sub = without_nodes(topology, keep, mask);
                    let weights: Option<Vec<f64>> =
                        weights.map(|w| sub.edges.iter().map(|&e| w[e as usize]).collect());
                    let mut top = run(&sub.topology, weights.as_deref(), None);
                    for v in &mut top.node {
                        *v = sub.nodes[*v as usize];
                    }
                    top
                }
                None => run(topology, weights, mask),
            };
            (
                top.node.len(),
                vec![
                    int((1..=top.node.len() as i64).collect()),
                    node(top.node),
                    Build::Array(Box::new(move || Arc::new(Float64Array::from(top.score)))),
                ],
            )
        }
        Traversal::BrokerageRoles { expected } => {
            let labels = labels.ok_or_else(|| {
                DataFusionError::Internal("brokerage_roles() was given no groups".into())
            })?;
            let roles = brokerage_roles(topology, mask, &labels.of_node);
            // An excluded node is not in the graph: no row.
            let nodes: Vec<u32> = (0..roles.len() as u32)
                .map(|o| topology.node_of_original(o))
                .filter(|&v| left_out.is_none_or(|l| l.keeps(v)))
                .collect();
            let grouped = |v: u32| labels.of_node[v as usize].is_some();
            let without = nodes.iter().filter(|&&v| !grouped(v)).count();
            if without > 0 {
                caveats.push(Caveat::NodesWithoutGroup {
                    function: "brokerage_roles",
                    without,
                    nodes: nodes.len(),
                });
            }
            let counts = |of: &dyn Fn(&[u64; 5]) -> u64| -> Build {
                let column: Int64Array = nodes
                    .iter()
                    .map(|&v| grouped(v).then(|| of(&roles[v as usize]) as i64))
                    .collect();
                Build::Array(Box::new(move || Arc::new(column)))
            };
            let mut columns: Vec<Build> = (0..5).map(|role| counts(&|r| r[role])).collect();
            columns.push(counts(&|r| r.iter().sum()));
            columns.insert(0, node(nodes.clone()));
            if expected {
                // An excluded node's group is not dealt out.
                let group: Vec<Option<u32>> = (0u32..)
                    .zip(&labels.of_node)
                    .map(|(v, g)| g.filter(|_| left_out.is_none_or(|l| l.keeps(v))))
                    .collect();
                let chance = brokerage_roles_by_chance(topology, mask, &group);
                let scores = |of: &dyn Fn(usize) -> Option<f64>| -> Build {
                    let column: Float64Array = nodes
                        .iter()
                        .map(|&v| of(v as usize).filter(|_| grouped(v)))
                        .collect();
                    Build::Array(Box::new(move || Arc::new(column)))
                };
                columns.extend((0..5).map(|role| scores(&|v| Some(chance[v].mean[role]))));
                columns.extend((0..5).map(|role| {
                    scores(&|v| {
                        let RolesByChance { mean, sd } = chance[v];
                        let above = roles[v][role] as f64 - mean[role];
                        (sd[role] > 0.0).then(|| above / sd[role])
                    })
                }));
            }
            (nodes.len(), columns)
        }
        Traversal::PersonalizedPageRank {
            damping,
            max_iter,
            tol,
            direction,
            per_seed: true,
        } => {
            if node_weights.is_some() {
                return Err(DataFusionError::Execution(
                    "personalized_pagerank(per_seed => true) runs each seed on its own, where a \
                     weight for it changes nothing; give seeds as a query of one column"
                        .into(),
                ));
            }
            let params = PageRankParams {
                damping: f64::from_bits(damping),
                max_iter,
                tol: f64::from_bits(tol),
            };
            let seeds = distinct(0);
            // An excluded node is not in the graph: no row.
            let nodes: Vec<u32> = (0..topology.n_nodes() as u32)
                .filter(|&v| left_out.is_none_or(|l| l.keeps(v)))
                .collect();
            let rows = seeds.len() * nodes.len();
            let mut scores: Vec<f64> = Vec::with_capacity(rows);
            let mut stopped = false;
            personalized_pagerank_per_seed(
                topology,
                mask,
                weights,
                &seeds,
                params,
                direction,
                |_, run| {
                    stopped |= !run.converged;
                    scores.extend(nodes.iter().map(|&v| run.scores[v as usize]));
                },
            );
            // Said once, however many of the seeds it is true of.
            if stopped && params.tol != 0.0 {
                caveats.push(Caveat::NotConverged {
                    function: "personalized_pagerank",
                    iterations: max_iter,
                });
            }
            let (width, times) = (nodes.len(), seeds.len());
            let seed = move || {
                let rows = seeds.iter().flat_map(|&s| std::iter::repeat_n(s, width));
                UInt32Array::from_iter_values(rows)
            };
            (
                rows,
                vec![
                    Build::Nodes(Box::new(seed)),
                    Build::Nodes(Box::new(move || UInt32Array::from(nodes.repeat(times)))),
                    Build::Array(Box::new(move || Arc::new(Float64Array::from(scores)))),
                ],
            )
        }
        Traversal::PersonalizedPageRank {
            damping,
            max_iter,
            tol,
            direction,
            per_seed: false,
        } => {
            let params = PageRankParams {
                damping: f64::from_bits(damping),
                max_iter,
                tol: f64::from_bits(tol),
            };
            let seeds = known(0);
            // The weights of the ids that are nodes.
            let seed_weights: Option<Vec<f64>> = node_weights.map(|w| {
                let known = nodes[0].iter().zip(w).filter(|(id, _)| id.is_some());
                known.map(|(_, w)| *w).collect()
            });
            if let Some(w) = &seed_weights {
                if !seeds.is_empty() && w.iter().all(|&w| w == 0.0) {
                    return Err(DataFusionError::Execution(
                        "personalized_pagerank(seeds =>): every seed weighs 0, so the walk has \
                         nowhere to restart; give at least one a weight above 0"
                            .into(),
                    ));
                }
            }
            let run = personalized_pagerank(
                topology,
                mask,
                weights,
                &seeds,
                seed_weights.as_deref(),
                params,
                direction,
            );
            // A tol of 0 asks for max_iter iterations: no change is under it.
            if !run.converged && params.tol != 0.0 {
                caveats.push(Caveat::NotConverged {
                    function: "personalized_pagerank",
                    iterations: run.iterations,
                });
            }
            // An excluded node is not in the graph: no row.
            let (nodes, scores): (Vec<u32>, Vec<f64>) = run
                .scores
                .into_iter()
                .enumerate()
                .map(|(v, x)| (v as u32, x))
                .filter(|&(v, _)| left_out.is_none_or(|l| l.keeps(v)))
                .unzip();
            (
                nodes.len(),
                vec![
                    node(nodes),
                    Build::Array(Box::new(move || Arc::new(Float64Array::from(scores)))),
                ],
            )
        }
        Traversal::BetweennessSubset { direction } => {
            finite_weights(traversal.name(), weights)?;
            let (from, to) = (known(0), known(1));
            let scores = walked(topology, weights, mask, direction, |t, w, m| {
                betweenness_subset(t, w, m, &from, &to)
            });
            // The undirected view counts a pair of nodes that are both in
            // both sets from each end: halved, as betweenness is.
            let scale = if direction == Direction::Both {
                0.5
            } else {
                1.0
            };
            let (nodes, scores): (Vec<u32>, Vec<f64>) = scores
                .into_iter()
                .enumerate()
                .map(|(v, x)| (v as u32, x * scale))
                .filter(|&(v, _)| left_out.is_none_or(|l| l.keeps(v)))
                .unzip();
            (
                nodes.len(),
                vec![
                    node(nodes),
                    Build::Array(Box::new(move || Arc::new(Float64Array::from(scores)))),
                ],
            )
        }
        Traversal::EdgeBetweennessSubset { direction } => {
            finite_weights(traversal.name(), weights)?;
            let (from, to) = (known(0), known(1));
            let rows = walked(topology, weights, mask, direction, |t, w, m| {
                let scores = edge_betweenness_subset(t, w, m, &from, &to);
                match direction {
                    // Each pair of nodes' two rows averaged: the halving.
                    Direction::Both => undirected_edge_rows(topology, mask, t, &scores),
                    _ => edge_rows(topology, mask, &scores),
                }
            });
            let edges: Vec<i64> = rows.edge.iter().map(|&e| edge_row(e) as i64).collect();
            let scores = rows.score;
            (
                edges.len(),
                vec![
                    node(rows.src),
                    node(rows.dst),
                    int(edges),
                    Build::Array(Box::new(move || Arc::new(Float64Array::from(scores)))),
                ],
            )
        }
        Traversal::GroupBetweenness {
            direction,
            normalized,
        } => {
            finite_weights(traversal.name(), weights)?;
            let mut group = known(0);
            group.sort_unstable();
            group.dedup();
            let pairs = walked(topology, weights, mask, direction, |t, w, m| {
                group_betweenness(t, w, m, &group)
            });
            let outside = (0..topology.n_nodes() as u32)
                .filter(|&v| left_out.is_none_or(|l| l.keeps(v)))
                .count()
                - group.len();
            // Ordered pairs; an undirected pair is one, not normalized.
            let most = outside as f64 * (outside as f64 - 1.0);
            let score = match (normalized, direction) {
                (true, _) if most > 0.0 => pairs / most,
                (false, Direction::Both) => pairs / 2.0,
                _ => pairs,
            };
            (
                1,
                vec![Build::Array(Box::new(move || {
                    Arc::new(Float64Array::from(vec![score]))
                }))],
            )
        }
        Traversal::TopologicalSort { direction } => {
            let order = topological_sort(topology, mask, direction)
                .map_err(|e| cyclic_error(traversal.name(), "topological order", ids, e))?;
            // An excluded node is not in the graph: no row, and no position.
            let (nodes, layers): (Vec<u32>, Vec<i64>) = order
                .node
                .into_iter()
                .zip(order.layer.into_iter().map(i64::from))
                .filter(|&(v, _)| left_out.is_none_or(|l| l.keeps(v)))
                .unzip();
            let position = (0..nodes.len() as i64).collect();
            (nodes.len(), vec![node(nodes), int(position), int(layers)])
        }
        Traversal::FindCycle { from_source } => {
            let cycle = match (from_source, nodes[0].first().copied().flatten()) {
                (true, None) => Default::default(),
                (true, source) => find_cycle(topology, mask, source),
                (false, _) => find_cycle(topology, mask, None),
            };
            let rows: Vec<i64> = cycle.edge.iter().map(|&e| edge_row(e) as i64).collect();
            let step = (0..rows.len() as i64).collect();
            (
                rows.len(),
                vec![node(cycle.src), node(cycle.dst), int(rows), int(step)],
            )
        }
        Traversal::LongestPath { direction } => {
            let path = longest_path(topology, mask, weights, direction)
                .map_err(|e| cyclic_error(traversal.name(), "longest path", ids, e))?;
            let src: Vec<u32> = path.node.iter().rev().skip(1).rev().copied().collect();
            let dst: Vec<u32> = path.node.iter().skip(1).copied().collect();
            let cost: Vec<f64> = path.cost.iter().skip(1).copied().collect();
            let step = (0..cost.len() as i64).collect();
            (
                cost.len(),
                vec![
                    node(src),
                    node(dst),
                    int(step),
                    Build::Array(Box::new(move || Arc::new(Float64Array::from(cost)))),
                ],
            )
        }
        Traversal::KShortestPaths { direction, .. }
        | Traversal::AllShortestPaths { direction, .. } => {
            let one = |i: usize| nodes[i].first().copied().flatten();
            // An id not in the graph is on no path.
            let paths = match (one(0), one(1), *traversal) {
                (Some(s), Some(t), Traversal::KShortestPaths { k, .. }) => {
                    k_shortest_paths(topology, mask, weights, s, t, k as usize, direction)
                }
                (Some(s), Some(t), Traversal::AllShortestPaths { max_paths, .. }) => {
                    let limit = max_paths as usize;
                    let all = all_shortest_paths(topology, mask, weights, s, t, limit, direction);
                    if all.truncated {
                        caveats.push(Caveat::PathsLeftOut {
                            function: traversal.name(),
                            max_paths,
                            total: all.total,
                        });
                    }
                    all.paths
                }
                _ => Vec::new(),
            };
            let (mut rank, mut step) = (vec![], vec![]);
            let (mut src, mut dst, mut cost) = (vec![], vec![], vec![]);
            for (i, path) in paths.iter().enumerate() {
                for (j, pair) in path.node.windows(2).enumerate() {
                    rank.push(i as i64);
                    step.push(j as i64);
                    src.push(pair[0]);
                    dst.push(pair[1]);
                    cost.push(path.cost[j + 1]);
                }
            }
            (
                step.len(),
                vec![
                    int(rank),
                    int(step),
                    node(src),
                    node(dst),
                    Build::Array(Box::new(move || Arc::new(Float64Array::from(cost)))),
                ],
            )
        }
        Traversal::NodeSimilarity {
            scope,
            metric,
            top_k,
            min_similarity,
            degree_cutoff,
            direction,
        } => {
            finite_weights(traversal.name(), weights)?;
            let found = match scope {
                SimilarityScope::Pairs => {
                    // A pair with an end not in the graph has no row.
                    let pairs: Vec<(u32, u32)> = nodes[1]
                        .iter()
                        .zip(&nodes[2])
                        .filter_map(|(a, b)| Some(((*a)?, (*b)?)))
                        .collect();
                    pair_similarity(topology, mask, weights, &pairs, metric, direction)
                }
                _ => {
                    let seeds = (scope == SimilarityScope::Seeds).then(|| known(0));
                    let limits = SimilarityLimits {
                        top_k,
                        min_similarity: min_similarity.map(f64::from_bits),
                        degree_cutoff,
                    };
                    node_similarity(
                        topology,
                        mask,
                        weights,
                        seeds.as_deref(),
                        metric,
                        limits,
                        direction,
                    )
                }
            };
            let similarity = found.similarity;
            (
                similarity.len(),
                vec![
                    node(found.node),
                    node(found.other),
                    Build::Array(Box::new(move || Arc::new(Float64Array::from(similarity)))),
                    int(found.shared.into_iter().map(i64::from).collect()),
                ],
            )
        }
        Traversal::BipartiteProjection {
            metric,
            min_shared,
            degree_cutoff,
            direction,
        } => {
            let pairs =
                bipartite_projection(topology, mask, metric, min_shared, degree_cutoff, direction);
            let weight = pairs.weight;
            (
                weight.len(),
                vec![
                    node(pairs.src),
                    node(pairs.dst),
                    Build::Array(Box::new(move || Arc::new(Float64Array::from(weight)))),
                    int(pairs.shared.into_iter().map(i64::from).collect()),
                ],
            )
        }
        Traversal::BipartiteSets => {
            let side = match table_of_each() {
                Some(side) => side,
                None => bipartite_sets(topology, mask)
                    .map_err(|e| not_bipartite_error(traversal.name(), ids, e))?,
            };
            // An excluded node is not in the graph: no row.
            let (nodes, sides): (Vec<u32>, Vec<i64>) = (0..side.len() as u32)
                .map(|o| topology.node_of_original(o))
                .filter(|&v| left_out.is_none_or(|l| l.keeps(v)))
                .map(|v| (v, i64::from(side[v as usize])))
                .unzip();
            (nodes.len(), vec![node(nodes), int(sides)])
        }
        Traversal::MaxMatching => {
            let found = match table_of_each() {
                Some(side) => max_matching_between(topology, mask, &side),
                None => max_matching(topology, mask)
                    .map_err(|e| not_bipartite_error(traversal.name(), ids, e))?,
            };
            let rows: Vec<i64> = found.edge.iter().map(|&e| edge_row(e) as i64).collect();
            (
                rows.len(),
                vec![node(found.src), node(found.dst), int(rows)],
            )
        }
        Traversal::Modularity { resolution } => {
            finite_weights(traversal.name(), weights)?;
            let partition = partition(traversal.name(), labels, left_out)?;
            let totals = community_totals(topology, weights, mask, &partition.of_node, partition.k);
            let modularity = totals.modularity(f64::from_bits(resolution));
            let coverage = totals.coverage();
            (
                1,
                vec![
                    Build::Array(Box::new(move || {
                        Arc::new(Float64Array::from(vec![modularity]))
                    })),
                    int(vec![partition.communities as i64]),
                    Build::Array(Box::new(move || {
                        Arc::new(Float64Array::from(vec![coverage]))
                    })),
                ],
            )
        }
        Traversal::CommunityStats => {
            finite_weights(traversal.name(), weights)?;
            let partition = partition(traversal.name(), labels, left_out)?;
            let totals = community_totals(topology, weights, mask, &partition.of_node, partition.k);
            let conductance = totals.conductance();
            let rows = partition.labels;
            let pick = |x: &[f64]| -> Vec<f64> { rows.iter().map(|&(c, _)| x[c]).collect() };
            let (internal, cut) = (pick(&totals.internal), pick(&totals.cut));
            let conductance: Vec<Option<f64>> = rows.iter().map(|&(c, _)| conductance[c]).collect();
            let size = rows.iter().map(|&(c, _)| totals.size[c] as i64).collect();
            let label = UInt32Array::from_iter_values(rows.iter().map(|&(_, label)| label));
            let values = &labels.expect("checked by `partition`").values;
            (
                rows.len(),
                vec![
                    Build::Array(Box::new(move || {
                        take(values, &label, None).expect("every label is one of the values")
                    })),
                    int(size),
                    Build::Array(Box::new(move || Arc::new(Float64Array::from(internal)))),
                    Build::Array(Box::new(move || Arc::new(Float64Array::from(cut)))),
                    Build::Array(Box::new(move || Arc::new(Float64Array::from(conductance)))),
                ],
            )
        }
        Traversal::MixingMatrix { direction } => {
            let labels = labels.ok_or_else(|| {
                DataFusionError::Internal("mixing_matrix() was given no values".into())
            })?;
            // The labels numbered in their own order, which is the rows'.
            let in_order = labels.in_order()?;
            let mut rank = vec![0u32; in_order.len()];
            for (r, &label) in in_order.iter().enumerate() {
                rank[label as usize] = r as u32;
            }
            let of_node: Vec<Option<u32>> = labels
                .of_node
                .iter()
                .map(|l| l.map(|l| rank[l as usize]))
                .collect();
            let found = mixing_matrix(topology, mask, &of_node, rank.len(), direction);
            if found.left_out > 0 {
                caveats.push(Caveat::EdgesWithoutValue {
                    function: "mixing_matrix",
                    left_out: found.left_out,
                    edges: found.edges,
                });
            }
            let total = found.count.iter().sum::<u64>() as f64;
            let share: Vec<f64> = found.count.iter().map(|&c| c as f64 / total).collect();
            let value = |ranks: Vec<u32>| -> Build {
                let rows = ranks.iter().map(|&r| in_order[r as usize]);
                let rows = UInt32Array::from_iter_values(rows);
                Build::Array(Box::new(move || {
                    take(&labels.values, &rows, None).expect("every label is one of the values")
                }))
            };
            (
                found.count.len(),
                vec![
                    value(found.source),
                    value(found.target),
                    int(found.count.iter().map(|&c| c as i64).collect()),
                    Build::Array(Box::new(move || Arc::new(Float64Array::from(share)))),
                ],
            )
        }
        Traversal::RichClub => {
            let found = rich_club(topology, mask);
            let coefficient = found.coefficient;
            let counts = |x: Vec<u64>| int(x.into_iter().map(|c| c as i64).collect());
            (
                coefficient.len(),
                vec![
                    int((0..coefficient.len() as i64).collect()),
                    counts(found.nodes),
                    counts(found.edges),
                    Build::Array(Box::new(move || Arc::new(Float64Array::from(coefficient)))),
                ],
            )
        }
        Traversal::MaximalCliques {
            min_size,
            max_cliques,
        } => {
            let found = maximal_cliques(
                topology,
                mask,
                |v| left_out.is_none_or(|l| l.keeps(v)),
                min_size as usize,
                u64::from(max_cliques),
            )
            .map_err(|TooManyCliques| too_many_cliques_error(min_size, max_cliques))?;
            let (mut clique, mut size) = (vec![], vec![]);
            for i in 0..found.len() {
                let members = found.clique(i).len();
                clique.resize(clique.len() + members, i as i64);
                size.resize(size.len() + members, members as i64);
            }
            (
                clique.len(),
                vec![int(clique), int(size), node(found.members)],
            )
        }
        Traversal::NodeConnectivity { direction } | Traversal::MinNodeCut { direction } => {
            // An id not in the graph has no path to or from it: no row.
            let (sources, targets) = (known(0), known(1));
            let cut = match sources.is_empty() || targets.is_empty() {
                false => Some(
                    min_node_cut(topology, mask, &sources, &targets, direction)
                        .map_err(|e| node_cut_error(traversal.name(), ids, e))?,
                ),
                true => None,
            };
            match traversal {
                Traversal::NodeConnectivity { .. } => {
                    let size: Vec<i64> = cut.iter().map(|c| c.len() as i64).collect();
                    (size.len(), vec![int(size)])
                }
                _ => {
                    let cut = cut.unwrap_or_default();
                    (cut.len(), vec![node(cut)])
                }
            }
        }
        Traversal::GlobalMinCut => {
            finite_weights(traversal.name(), weights)?;
            let keeps = |v: u32| left_out.is_none_or(|l| l.keeps(v));
            let cut = global_min_cut(topology, mask, weights, keeps, GLOBAL_CUT_MAX_WORK)
                .map_err(|e| {
                    DataFusionError::Execution(format!(
                        "{}(): the graph is too large and too evenly connected: stopped after \
                         reading {} billion edge ends, with {} of its {} nodes left to merge. Leave part of \
                         it out with exclude, or cut between two nodes with min_cut()",
                        traversal.name(),
                        GLOBAL_CUT_MAX_WORK / 1_000_000_000,
                        e.left,
                        e.nodes
                    ))
                })?;
            // An excluded node is not in the graph: no row.
            let (nodes, sides): (Vec<u32>, Vec<i64>) = (0..cut.side.len() as u32)
                .map(|o| topology.node_of_original(o))
                .filter(|&v| keeps(v))
                .map(|v| (v, i64::from(cut.side[v as usize])))
                .unzip();
            let weight = vec![cut.weight; nodes.len()];
            (
                nodes.len(),
                vec![
                    node(nodes),
                    int(sides),
                    Build::Array(Box::new(move || Arc::new(Float64Array::from(weight)))),
                ],
            )
        }
        Traversal::DyadCensus => {
            let found = dyad_census(topology, mask, n_kept());
            let pairs = [found.mutual, found.asymmetric, found.null];
            (
                pairs.len(),
                vec![
                    Build::Array(Box::new(|| {
                        Arc::new(StringArray::from(vec!["mutual", "asymmetric", "null"]))
                    })),
                    int(pairs.iter().map(|&p| p as i64).collect()),
                ],
            )
        }
        Traversal::TriadCensus => {
            let census = triad_census(topology, mask, n_kept());
            let triads: Vec<Option<i64>> = census.iter().map(|&c| c.try_into().ok()).collect();
            for (i, _) in triads.iter().enumerate().filter(|(_, t)| t.is_none()) {
                caveats.push(Caveat::TriadsPastInt64 {
                    triad: TRIADS[i],
                    count: census[i],
                });
            }
            (
                TRIADS.len(),
                vec![
                    Build::Array(Box::new(|| Arc::new(StringArray::from(TRIADS.to_vec())))),
                    Build::Array(Box::new(move || Arc::new(Int64Array::from(triads)))),
                ],
            )
        }
        Traversal::MaxFlowEdges {
            direction,
            max_hops,
        } => {
            // An id not in the graph has no flow to or from it: no row.
            let (sources, targets) = (known(0), known(1));
            let flows = match sources.is_empty() || targets.is_empty() {
                false => max_flow_edges_between(
                    topology, mask, weights, &sources, &targets, direction, max_hops,
                )
                .map_err(|e| flow_error(traversal.name(), e))?,
                true => Default::default(),
            };
            let rows: Vec<i64> = flows.edge.iter().map(|&e| edge_row(e) as i64).collect();
            let (capacity, flow) = (flows.capacity, flows.flow);
            (
                rows.len(),
                vec![
                    node(flows.src),
                    node(flows.dst),
                    int(rows),
                    Build::Array(Box::new(move || Arc::new(Float64Array::from(capacity)))),
                    Build::Array(Box::new(move || Arc::new(Float64Array::from(flow)))),
                ],
            )
        }
        Traversal::MaxFlow {
            direction,
            max_hops,
        } => {
            // An id not in the graph has no flow to or from it: no row.
            let (sources, targets) = (known(0), known(1));
            let value = match sources.is_empty() || targets.is_empty() {
                false => vec![max_flow_value_between(
                    topology, mask, weights, &sources, &targets, direction, max_hops,
                )
                .map_err(|e| flow_error(traversal.name(), e))?],
                true => Vec::new(),
            };
            (
                value.len(),
                vec![Build::Array(Box::new(move || {
                    Arc::new(Float64Array::from(value))
                }))],
            )
        }
        Traversal::MinCut {
            direction,
            max_hops,
        } => {
            let (sources, targets) = (known(0), known(1));
            let cut = match sources.is_empty() || targets.is_empty() {
                false => max_flow_between(
                    topology, mask, weights, &sources, &targets, direction, max_hops,
                )
                .map_err(|e| flow_error(traversal.name(), e))?,
                true => Default::default(),
            };
            let rows: Vec<i64> = cut.edge.iter().map(|&e| edge_row(e) as i64).collect();
            let capacity = cut.capacity;
            (
                rows.len(),
                vec![
                    node(cut.src),
                    node(cut.dst),
                    int(rows),
                    Build::Array(Box::new(move || Arc::new(Float64Array::from(capacity)))),
                ],
            )
        }
    };
    searched();
    let mut builds: Vec<Option<Build>> = builds.into_iter().map(Some).collect();
    let rows = columns.rows(rows, |i| {
        let build = builds.get_mut(i).and_then(Option::take).ok_or_else(|| {
            DataFusionError::Internal(format!("a traversal has no column {i} to give"))
        })?;
        Ok(match build {
            Build::Array(build) => Column::Array(build()),
            Build::Nodes(build) => Column::Nodes(build()),
        })
    })?;
    Ok((rows, caveats))
}

/// The graph a function that counts shortest paths walks: the stored rows, the
/// rows reversed, or the undirected view with a row each way. `run` gets its
/// topology, weights and mask, and follows out-edges.
fn walked<T>(
    topology: &Topology,
    weights: Option<&[f64]>,
    mask: Option<&EdgeMask>,
    direction: Direction,
    run: impl FnOnce(&Topology, Option<&[f64]>, Option<&EdgeMask>) -> T,
) -> T {
    match (direction, weights) {
        (Direction::Out, w) => run(topology, w, mask),
        // The reversed graph keeps the edge ids.
        (Direction::In, w) => run(&topology.transposed(), w, mask),
        (Direction::Both, Some(w)) => {
            let (view, w) = symmetric_view_weighted(topology, w, mask);
            run(&view, Some(&w), None)
        }
        (Direction::Both, None) => match mask {
            None => run(topology.symmetric(), None, None),
            Some(_) => run(&symmetric_view(topology, mask), None, None),
        },
    }
}

/// The weight of each node a query gave one, from the second column of its
/// rows (in batches). `argument` is what they were given to: "the weight -1
/// is not ...".
pub(crate) fn weights_of_nodes(argument: &str, weights: &[ArrayRef]) -> Result<Vec<f64>> {
    let mut all = Vec::new();
    for column in weights {
        let column = cast(column, &DataType::Float64)?;
        for w in column.as_primitive::<Float64Type>() {
            match w {
                Some(w) if w >= 0.0 && w.is_finite() => all.push(w),
                _ => {
                    let got = w.map_or("NULL".to_string(), |w| w.to_string());
                    return Err(DataFusionError::Execution(format!(
                        "{argument}: weights must be finite numbers, 0 or above; got {got}"
                    )));
                }
            }
        }
    }
    Ok(all)
}

/// The labels a call was given for its nodes ([`TraversalParamType::Labels`]).
#[derive(Debug)]
pub(crate) struct NodeLabels {
    /// Each node's label, as a row of `values`; `None` for a node without
    /// one.
    of_node: Vec<Option<u32>>,
    /// The distinct labels.
    values: ArrayRef,
}

/// Why labels are refused.
#[derive(Debug)]
pub(crate) enum LabelError {
    /// The node has more than one row.
    Twice(u32),
    Failed(DataFusionError),
}

impl From<ArrowError> for LabelError {
    fn from(e: ArrowError) -> LabelError {
        LabelError::Failed(e.into())
    }
}

impl From<DataFusionError> for LabelError {
    fn from(e: DataFusionError) -> LabelError {
        LabelError::Failed(e)
    }
}

impl LabelError {
    /// "modularity(communities =>) gives node 3 more than one label; give each
    /// node one row", for the argument `argument`, whose labels messages call
    /// `word` ([`TraversalParam::label_word`]).
    pub(crate) fn explained(self, argument: &str, word: &str, ids: &IdMap) -> DataFusionError {
        DataFusionError::Execution(match self {
            LabelError::Twice(node) => format!(
                "{argument} gives node {} more than one {word}; give each node one row",
                sql_text(&ids.gather_user(&[node]), 0).unwrap_or_else(|| "?".into())
            ),
            // An Arrow error in its own words, as before.
            LabelError::Failed(DataFusionError::ArrowError(e, _)) => format!("{argument}: {e}"),
            LabelError::Failed(e) => format!("{argument}: {e}"),
        })
    }
}

impl NodeLabels {
    /// The labels in `labels` (in batches), each of the node at its row in
    /// `nodes` (`None` for one that is not in the graph), for a graph of `n`
    /// nodes; they are of type `ty`. Labels are the same when their values
    /// are; NULL is none.
    pub(crate) fn new(
        nodes: &[Option<u32>],
        labels: Vec<ArrayRef>,
        ty: &DataType,
        n: usize,
    ) -> std::result::Result<NodeLabels, LabelError> {
        let mut of_node = vec![None; n];
        let all = concat_wide(&labels, ty)?;
        let converter = RowConverter::new(vec![SortField::new(all.data_type().clone())])?;
        let rows = converter.convert_columns(&[Arc::clone(&all)])?;
        let nulls = all.logical_nulls();
        let mut codes: HashMap<Row, u32> = HashMap::new();
        let mut firsts: Vec<u32> = Vec::new();
        let mut given = vec![false; n];
        for (row, node) in nodes.iter().enumerate() {
            let Some(node) = *node else { continue };
            if std::mem::replace(&mut given[node as usize], true) {
                return Err(LabelError::Twice(node));
            }
            if nulls.as_ref().is_some_and(|nulls| nulls.is_null(row)) {
                continue;
            }
            let code = *codes.entry(rows.row(row)).or_insert_with(|| {
                firsts.push(row as u32);
                firsts.len() as u32 - 1
            });
            of_node[node as usize] = Some(code);
        }
        let values = take(&all, &UInt32Array::from(firsts), None)?;
        let values = as_type(values, ty)?;
        Ok(NodeLabels { of_node, values })
    }

    /// The labels (rows of `values`) in ascending order of their values.
    fn in_order(&self) -> Result<Vec<u32>> {
        let field = SortField::new(self.values.data_type().clone());
        let rows = RowConverter::new(vec![field])?.convert_columns(&[Arc::clone(&self.values)])?;
        let mut order: Vec<u32> = (0..self.values.len() as u32).collect();
        order.sort_unstable_by(|&a, &b| rows.row(a as usize).cmp(&rows.row(b as usize)));
        Ok(order)
    }
}

/// A division of every node into the communities `0..k`.
struct Partition {
    of_node: Vec<u32>,
    k: usize,
    /// How many of them hold a node of the graph: not those of the nodes the
    /// call leaves out.
    communities: usize,
    /// The labelled ones, by first node: the community and its label's row.
    labels: Vec<(usize, u32)>,
}

/// The communities `labels` gives a graph's nodes, for `function`: a node
/// without a label is one of its own, and so is one `left_out`, which is on
/// no edge and not counted.
fn partition(
    function: &str,
    labels: Option<&NodeLabels>,
    left_out: Option<&Masked>,
) -> Result<Partition> {
    let labels = labels
        .ok_or_else(|| DataFusionError::Internal(format!("{function}() was given no labels")))?;
    let mut community: Vec<Option<u32>> = vec![None; labels.values.len()];
    let mut p = Partition {
        of_node: Vec::with_capacity(labels.of_node.len()),
        k: 0,
        communities: 0,
        labels: Vec::new(),
    };
    for (v, label) in labels.of_node.iter().enumerate() {
        let kept = left_out.is_none_or(|l| l.keeps(v as u32));
        let label = label.filter(|_| kept);
        let known = label.and_then(|l| community[l as usize]);
        let c = known.unwrap_or_else(|| {
            let c = p.k as u32;
            p.k += 1;
            p.communities += usize::from(kept);
            if let Some(l) = label {
                community[l as usize] = Some(c);
                p.labels.push((c as usize, l));
            }
            c
        });
        p.of_node.push(c);
    }
    Ok(p)
}

/// The departure and the arrival of each edge, from its columns of times (see
/// [`batch_masked`]), checked: no edge that `mask` keeps arrives before it
/// departs.
fn edge_times<'a>(
    function: &str,
    edge_columns: &[&'a [f64]],
    mask: Option<&EdgeMask>,
    edge_row: &dyn Fn(u32) -> u64,
) -> Result<impl Fn(u32) -> (i64, i64) + 'a> {
    let (departs, arrives) = match *edge_columns {
        [both] => (both, both),
        [departs, arrives] => (departs, arrives),
        _ => {
            return Err(DataFusionError::Internal(format!(
                "{function}() was given no times"
            )))
        }
    };
    let at = move |e: u32| {
        let of = |column: &[f64]| times::tick(column[e as usize]);
        (of(departs), of(arrives))
    };
    if edge_columns.len() == 2 {
        let backward = (0..departs.len() as u32).find(|&e| {
            let (departs, arrives) = at(e);
            arrives < departs && mask.is_none_or(|m| m.keep(e))
        });
        if let Some(e) = backward {
            return Err(DataFusionError::Execution(format!(
                "{function}(): an edge must not arrive before it departs, as row {} of the edge \
                 table (from 0) does",
                edge_row(e)
            )));
        }
    }
    Ok(at)
}

/// The probability a cascade's edges carry it with: `probability` (its bits),
/// or a weight each, refused outside 0 to 1.
fn chance<'a>(function: &str, probability: u64, weights: Option<&'a [f64]>) -> Result<Chance<'a>> {
    let Some(weights) = weights else {
        return Ok(Chance::Same(f64::from_bits(probability)));
    };
    match weights.iter().find(|p| !(0.0..=1.0).contains(*p)) {
        Some(p) => Err(DataFusionError::Execution(format!(
            "{function}(weight =>) must be a probability, between 0 and 1, for every edge; got {p}"
        ))),
        None => Ok(Chance::PerRow(weights)),
    }
}

/// Refuses weights that are not finite numbers.
fn finite_weights(function: &str, weights: Option<&[f64]>) -> Result<()> {
    if weights.is_some_and(|w| w.iter().any(|x| !x.is_finite())) {
        return Err(DataFusionError::Execution(format!(
            "{function}(): weight expression produced NaN or an infinity; weights must be finite \
             numbers"
        )));
    }
    Ok(())
}

/// The error of a function that needs a graph without cycles, on one that
/// has one: "topological_sort(): the graph has a cycle through 'a', so it has
/// no topological order; find_cycle() returns the edges of one".
fn cyclic_error(function: &str, what: &str, ids: &IdMap, e: Cyclic) -> DataFusionError {
    let through = sql_text(&ids.gather_user(&[e.node]), 0)
        .map(|id| format!(" through {id}"))
        .unwrap_or_default();
    DataFusionError::Execution(format!(
        "{function}(): the graph has a cycle{through}, so it has no {what}; find_cycle() returns \
         the edges of one"
    ))
}

/// "maximal_cliques() found more than 1000000 cliques of 3 nodes or more, its
/// limit (max_cliques => 1000000); ...".
fn too_many_cliques_error(min_size: u32, max_cliques: u32) -> DataFusionError {
    let of = match min_size {
        1 => String::new(),
        n => format!(" of {n} nodes or more"),
    };
    DataFusionError::Execution(format!(
        "maximal_cliques() found more than {max_cliques} cliques{of}, its limit (max_cliques => \
         {max_cliques}); pass a larger min_size for fewer, such as min_size => {}, or a larger \
         max_cliques for them all",
        min_size.saturating_add(1)
    ))
}

/// The functions of two-mode graphs: they run on an edge table between two
/// vertex tables, whose rows are then the two sides ([`super::sides`]). Every
/// other function runs on edges within one.
pub const TWO_MODE: &[&str] = &["bipartite_projection", "bipartite_sets", "max_matching"];

/// The error of a function that needs a bipartite graph, on one that is not:
/// "bipartite_sets(): the graph is not bipartite: 'a' is on a cycle of an odd
/// number of edges, so ...".
fn not_bipartite_error(function: &str, ids: &IdMap, e: NotBipartite) -> DataFusionError {
    let node = sql_text(&ids.gather_user(&[e.node]), 0).unwrap_or_else(|| "a node".into());
    DataFusionError::Execution(format!(
        "{function}(): the graph is not bipartite: {node} is on a cycle of an odd number of \
         edges, so the nodes do not split into two sides with every edge between them"
    ))
}

/// A minimum node cut's error: a flow's, or "min_node_cut(): an edge joins
/// source 0 and target 1, so ...".
fn node_cut_error(function: &str, ids: &IdMap, e: FlowError) -> DataFusionError {
    let FlowError::Adjacent { source, target } = e else {
        return flow_error(function, e);
    };
    let id = |v| sql_text(&ids.gather_user(&[v]), 0).unwrap_or_else(|| "?".into());
    DataFusionError::Execution(format!(
        "{function}(): an edge joins source {} and target {}, so removing other nodes cannot \
         separate them; leave such edges out with exclude_edges, or cut edges with min_cut()",
        id(source),
        id(target)
    ))
}

/// A maximum flow's error as SQL says it: "max_flow(): the source and the
/// target are the same node".
fn flow_error(function: &str, e: FlowError) -> DataFusionError {
    let text = match e {
        FlowError::NotANumber { .. } => {
            "capacity expression produced NaN; capacities must be numbers".to_string()
        }
        e => e.to_string(),
    };
    DataFusionError::Execution(format!("{function}(): {text}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn node_id_rule() {
        for ok in ["0", "7", "-3", "+12", "9223372036854775808"] {
            assert!(is_integer_text(ok), "{ok}");
        }
        for refused in ["", "-", "1.5", "2.0", " 1", "1 ", "1e3", "0x10", "one"] {
            assert!(!is_integer_text(refused), "{refused}");
        }
        for id_type in [DataType::Int64, DataType::Utf8] {
            for ok in [
                DataType::Null,
                DataType::Int8,
                DataType::UInt64,
                DataType::Utf8View,
            ] {
                assert!(is_node_id_type(&ok, &id_type), "{ok}");
            }
            for refused in [DataType::Float64, DataType::Boolean, DataType::Date32] {
                assert!(!is_node_id_type(&refused, &id_type), "{refused}");
            }
        }
        let strings: ArrayRef = Arc::new(datafusion::arrow::array::StringArray::from(vec![
            Some("1"),
            None,
            Some("2.0"),
        ]));
        assert_eq!(first_refused_node_id(&strings, &DataType::Int64), Some(2));
        assert_eq!(first_refused_node_id(&strings, &DataType::Utf8), None);
        let floats: ArrayRef = Arc::new(Float64Array::from(vec![None, Some(1.0)]));
        assert_eq!(first_refused_node_id(&floats, &DataType::Int64), Some(1));
    }

    fn call(name: &str, args: &[(&str, Literal)]) -> Result<Traversal> {
        let args: Vec<(String, Literal)> = args
            .iter()
            .map(|(n, v)| (n.to_string(), v.clone()))
            .collect();
        resolve(lookup(name).unwrap(), &args)
    }

    fn num(n: &str) -> Literal {
        Literal::Number(n.into())
    }

    fn message(r: Result<Traversal>) -> String {
        crate::user_message(&r.unwrap_err())
    }

    #[test]
    fn defaults_are_the_specs() {
        assert_eq!(
            call("hop", &[]).unwrap(),
            Traversal::Hop {
                steps: 1,
                direction: Direction::Out,
                per_seed: true
            }
        );
        assert_eq!(
            call("shortest_path", &[]).unwrap(),
            Traversal::ShortestPath {
                direction: Direction::Out
            }
        );
        assert_eq!(
            call("distances", &[]).unwrap(),
            Traversal::Distances {
                direction: Direction::Out,
                max_distance: None
            }
        );
        assert_eq!(
            call("random_walk", &[("steps", num("4"))]).unwrap(),
            Traversal::RandomWalk {
                steps: 4,
                walks_per_node: 1,
                random_seed: None,
                direction: Direction::Out,
                return_factor: 1f64.to_bits(),
                in_out_factor: 1f64.to_bits(),
                restart: 0f64.to_bits()
            }
        );
    }

    #[test]
    fn explains_bad_arguments() {
        assert_eq!(
            message(call("hop", &[("steps", num("-1"))])),
            "hop(steps =>) must be a non-negative integer below 2^32; got -1"
        );
        assert_eq!(
            message(call("hop", &[("steps", num("1.5"))])),
            "hop(steps =>) must be a non-negative integer below 2^32; got 1.5"
        );
        assert_eq!(
            message(call("hop", &[("direction", Literal::String("up".into()))])),
            "hop(direction => 'up') is not supported; use one of 'out', 'in', 'both'"
        );
        assert_eq!(
            message(call("random_walk", &[])),
            "random_walk() needs 'steps': random_walk(<graph>, seeds => [<id>, ...], steps => \
             <integer>, walks_per_node => 1, random_seed => NULL, weight => NULL, direction => \
             'out', return_factor => 1.0, in_out_factor => 1.0, restart => 0.0)"
        );
        assert_eq!(
            message(call(
                "random_walk",
                &[
                    ("steps", num("2")),
                    ("random_seed", Literal::String("x".into()))
                ]
            )),
            "random_walk(random_seed =>) must be a non-negative integer or NULL; got 'x'"
        );
        assert_eq!(
            message(call(
                "hop",
                &[("direction", Literal::String("UNDIRECTED".into()))]
            )),
            "hop(direction => 'UNDIRECTED') is not supported; use 'both', which reads every \
             edge both ways (the undirected view)"
        );
        assert_eq!(
            message(call("distances", &[("max_distance", num("-1"))])),
            "distances(max_distance =>) must be at least 0; got -1"
        );
        assert_eq!(
            message(call(
                "distances",
                &[("max_distance", Literal::String("far".into()))]
            )),
            "distances(max_distance =>) must be a number or NULL; got 'far'"
        );
        assert_eq!(
            message(call("distances", &[("max_distance", num("1e400"))])),
            "distances(max_distance =>) must be a finite number; got 1e400"
        );
        assert_eq!(
            call("distances", &[("max_distance", num("2"))]).unwrap(),
            Traversal::Distances {
                direction: Direction::Out,
                max_distance: Some(MaxDistance(2.0))
            }
        );
        assert_eq!(
            call("distances", &[("max_distance", Literal::Null)]).unwrap(),
            call("distances", &[]).unwrap()
        );
        assert_eq!(
            call("hop", &[("direction", Literal::String("Both".into()))]).unwrap(),
            Traversal::Hop {
                steps: 1,
                direction: Direction::Both,
                per_seed: true
            }
        );
        assert_eq!(
            message(call("hop", &[("per_seed", num("0"))])),
            "hop(per_seed =>) must be a boolean; got 0"
        );
    }

    /// #415: the names others use point to Ursa's, and a suggestion can take
    /// the value given.
    #[test]
    fn suggests_the_name_to_use() {
        let hint = |function: &str, name: &str, given: Given| {
            crate::user_message(&unknown_param(
                lookup(function).unwrap(),
                name,
                Some(given),
                &[],
            ))
        };
        for (function, name, given, want) in [
            ("hop", "n", Given::Integer, "steps"),
            ("hop", "max_hops", Given::Integer, "steps"),
            ("max_flow", "max_hops", Given::Integer, "max_steps"),
            ("hop", "depth", Given::Integer, "steps"),
            ("hop", "k", Given::Integer, "steps"),
            ("hop", "start", Given::List, "seeds"),
            ("hop", "stepz", Given::Integer, "steps"),
            ("random_walk", "start", Given::List, "seeds"),
            ("random_walk", "n", Given::Integer, "steps"),
            ("random_walk", "seed", Given::Integer, "random_seed"),
            // A list is node ids, never a random seed (the near miss #415
            // found).
            ("random_walk", "seed", Given::List, "seeds"),
            ("random_walk", "sed", Given::List, "seeds"),
            ("shortest_path", "src", Given::Integer, "source"),
            ("shortest_path", "dst", Given::Integer, "target"),
            ("distances", "cutoff", Given::Number, "max_distance"),
            ("distances", "src", Given::Integer, "source"),
            ("distances", "sources", Given::List, "source"),
        ] {
            let message = hint(function, name, given);
            assert!(
                message.contains(&format!("did you mean '{want}'?")),
                "{function}({name}): {message}"
            );
        }
        assert_eq!(
            hint("hop", "n", Given::Integer),
            "hop() has no parameter 'n'; did you mean 'steps'? Its parameters are: seeds, \
             steps, direction, per_seed"
        );
        // Nothing that can take a string is close to 'steps'.
        assert_eq!(
            hint("random_walk", "stepz", Given::String),
            "random_walk() has no parameter 'stepz'. Its parameters are: seeds, steps, \
             walks_per_node, random_seed, weight, direction, return_factor, in_out_factor, \
             restart"
        );
    }

    #[test]
    fn dag_functions_have_no_undirected_view() {
        for d in ["both", "undirected"] {
            assert_eq!(
                message(call(
                    "longest_path",
                    &[("direction", Literal::String(d.into()))]
                )),
                format!(
                    "longest_path(direction => '{d}') is not supported; use one of 'out', 'in'"
                )
            );
        }
        assert_eq!(
            call(
                "topological_sort",
                &[("direction", Literal::String("IN".into()))]
            )
            .unwrap(),
            Traversal::TopologicalSort {
                direction: Direction::In
            }
        );
    }

    #[test]
    fn signatures_show_defaults() {
        assert_eq!(
            lookup("find_cycle").unwrap().signature(),
            "find_cycle(<graph>, source => NULL)"
        );
        assert_eq!(
            lookup("hop").unwrap().signature(),
            "hop(<graph>, seeds => [<id>, ...], steps => 1, direction => 'out', per_seed => \
             true)"
        );
        assert_eq!(
            lookup("shortest_path").unwrap().signature(),
            "shortest_path(<graph>, source => <id>, target => <id>, weight => NULL, direction \
             => 'out')"
        );
        assert_eq!(
            lookup("distances").unwrap().signature(),
            "distances(<graph>, source => <id>, weight => NULL, direction => 'out', \
             max_distance => NULL)"
        );
    }

    #[test]
    fn explain_spells_the_call() {
        let hop = call("hop", &[("steps", num("2"))]).unwrap();
        assert_eq!(
            hop.display(&["[0]".into()], &[]),
            "hop(seeds => [0], steps => 2, direction => 'out', per_seed => true)"
        );
        let path = call("shortest_path", &[]).unwrap();
        assert_eq!(
            path.display(&["0".into(), "33".into()], &[("weight", "weight".into())]),
            "shortest_path(source => 0, target => 33, weight => weight, direction => 'out')"
        );
        let distances = call("distances", &[("max_distance", num("2.5"))]).unwrap();
        assert_eq!(
            distances.display(&["0".into()], &[]),
            "distances(source => 0, direction => 'out', max_distance => 2.5)"
        );
    }
}
