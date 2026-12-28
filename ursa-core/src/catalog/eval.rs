//! Dispatch: computing a [`Call`]'s output columns over a topology.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use arrow::array::{
    Array, ArrayRef, AsArray, BooleanArray, FixedSizeListArray, Float32Array, Float64Array,
    Int64Array, UInt32Array, UInt64Array,
};
use arrow::datatypes::{DataType, Float64Type};

use super::call::Call;
use super::spec::ColumnType;
use super::stats;
use crate::algo::{algebraic_connectivity, fiedler, SpectralParams};
use crate::algo::{
    articulation_points_from, betweenness, betweenness_weighted, betweenness_with_endpoints,
    biconnected_components_from, bridges_from, closeness_directed, closeness_sampled,
    closeness_weighted_directed, clustering_from_degrees, compact_layout,
    connected_components_strong, connected_components_weak, core_number, degree, edge_betweenness,
    edge_betweenness_weighted, edge_rows, harmonic, harmonic_weighted, label_propagation,
    layout_fa2, layout_fa2_multilevel, layout_fr, louvain, louvain_weighted, lowpoint,
    neighbor_aggregate, pagerank, pagerank_weighted, symmetric_view, symmetric_view_weighted,
    triangles_and_degrees, triangles_only, undirected_edge_rows, undirected_view, Fa2Multilevel,
    Fa2Params, LayoutParams, Lowpoint, MultilevelParams, PageRankParams,
};
use crate::algo::{attack, eigenvector, katz, strength, Attack, AttackOrder, PowerIteration};
use crate::algo::{avg_neighbor_degree, hits, weighted_clustering};
use crate::algo::{clustering_fagiolo, clustering_graphalytics, label_propagation_synchronous};
use crate::algo::{coloring, independent_set, ColoringStrategy};
use crate::algo::{constraint, effective_size, local_bridges_from, local_efficiency};
use crate::algo::{directed_triangles, dyad_census, node_reciprocity};
use crate::algo::{edge_support, truss_number, EdgeCounts};
use crate::algo::{fastrp, FastRpParams};
use crate::algo::{
    flow_hierarchy, reaching_centrality, trophic_incoherence, trophic_levels, Reaching,
};
use crate::algo::{harmonic_sampled, ClosenessSample, HarmonicSample};
use crate::algo::{
    keep_community_numbers, label_propagation_from, label_propagation_weighted, louvain_levels,
    Labels, LouvainLevels, NO_LABEL,
};
use crate::algo::{leiden, LeidenObjective};
use crate::algo::{spanning_tree, Objective};
use crate::topology::{Direction, EdgeMask, Topology};

/// The Arrow type a float-valued output column is emitted as. Kernels always
/// accumulate in `f64`; `F32` narrows the emitted column (half the size), for a
/// function whose spec takes a `dtype`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum OutputDtype {
    #[default]
    F64,
    F32,
}

/// What a call reads besides the topology, already evaluated by the front end.
#[derive(Debug, Clone, Copy, Default)]
pub struct Inputs<'a> {
    /// One weight per edge row (indexed like the edge rows the topology was
    /// built from, not by CSR slot), for a function that takes a `weight`.
    /// `None` is unweighted.
    pub weights: Option<&'a [f64]>,
    /// One value per node in dense order (`None`: no value), for a neighbour
    /// aggregation; or, where they are optional, what `robustness` removes
    /// nodes by, `assortativity`'s attribute (where only which values are
    /// equal matters if its `kind` is `'categorical'`), `label_propagation`'s
    /// known labels and the communities `louvain` starts from (whole numbers
    /// below 2^32, a label below [`NO_LABEL`]).
    pub attribute: Option<&'a [Option<f64>]>,
}

/// A call the evaluator cannot run with the inputs it was given. Each is a
/// front end's mistake, not a user's: the specs say what a call takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DispatchError {
    /// Weights were given to a function without a `weight` parameter.
    UnexpectedWeights { function: &'static str },
    /// The weights are not one per edge row.
    WeightCount { expected: usize, got: usize },
    /// A neighbour aggregation was called without its attribute.
    MissingAttribute { function: &'static str },
    /// An attribute was given to a function that does not read one.
    UnexpectedAttribute { function: &'static str },
    /// The attribute is not one value per node.
    AttributeCount { expected: usize, got: usize },
    /// The function has fewer outputs than the one asked for.
    NoSuchOutput {
        function: &'static str,
        output: usize,
    },
    /// `F32` was asked of a function without a `dtype` parameter.
    NotNarrowable { function: &'static str },
}

impl fmt::Display for DispatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DispatchError::UnexpectedWeights { function } => {
                write!(f, "{function}() takes no weight")
            }
            DispatchError::WeightCount { expected, got } => {
                write!(
                    f,
                    "expected one weight per edge row ({expected}); got {got}"
                )
            }
            DispatchError::MissingAttribute { function } => {
                write!(f, "{function}() needs a node attribute")
            }
            DispatchError::UnexpectedAttribute { function } => {
                write!(f, "{function}() takes no node attribute")
            }
            DispatchError::AttributeCount { expected, got } => {
                write!(
                    f,
                    "expected one attribute value per node ({expected}); got {got}"
                )
            }
            DispatchError::NoSuchOutput { function, output } => {
                write!(f, "{function}() has no output {output}")
            }
            DispatchError::NotNarrowable { function } => {
                write!(f, "{function}() has no float output to narrow to f32")
            }
        }
    }
}

impl std::error::Error for DispatchError {}

/// Something to tell the caller about a result that the result does not say
/// (URSA-132): an answer that is approximate, or a run that stopped before
/// it converged, by a default rather than by the caller's asking. A front
/// end says it beside the result (the SQL engine as a notice); its
/// [`Display`](fmt::Display) is the line to say.
#[derive(Debug, Clone, PartialEq)]
pub enum Caveat {
    /// An iterative function reached its `max_iter` before its convergence
    /// test passed: `pagerank` (the L1 change under `tol`) or
    /// `label_propagation` (a sweep that changes no label).
    NotConverged {
        function: &'static str,
        /// The iterations (sweeps) run: the cap.
        iterations: u32,
    },
    /// `katz` stopped early because its scores were growing without bound:
    /// `alpha` is at or above 1 / the largest eigenvalue.
    Diverged {
        function: &'static str,
        /// The rounds run before it stopped.
        iterations: u32,
    },
    /// `diameter`, with `approximate` not given, returned a lower bound from
    /// `sources` of `candidates` BFS sources: the graph was too large for
    /// the exact value by default.
    DiameterLowerBound { sources: usize, candidates: usize },
    /// `closeness` was asked to estimate from a `sample` of `sources` of the
    /// graph's `nodes`, the longest distance to any of which is `longest`.
    /// Said although it was asked for: the line states the error.
    ClosenessEstimate {
        sources: usize,
        nodes: usize,
        /// The sampled nodes that others can reach, which the scores rest on.
        reachable: usize,
        longest: f64,
    },
    /// `label_propagation` with `synchronous` ran its `max_iter` rounds with
    /// labels still changing, which more rounds may not end.
    LabelsStillChanging { rounds: u32 },
    /// `without` of the graph's `nodes` were given no group, so
    /// `brokerage_roles` left them out of every chain.
    NodesWithoutGroup {
        function: &'static str,
        without: usize,
        nodes: usize,
    },
    /// [`Caveat::ClosenessEstimate`] of `harmonic`.
    HarmonicEstimate {
        sources: usize,
        nodes: usize,
        /// The shortest distance above 0 found, if there was any.
        shortest: Option<f64>,
    },
    /// `louvain` was asked for a level past its last, which it returned.
    LevelPastLast {
        function: &'static str,
        level: u32,
        /// How many levels there are.
        levels: usize,
    },
    /// `all_shortest_paths` stopped at its `max_paths` with paths left;
    /// `total` is how many there are, where known.
    PathsLeftOut {
        function: &'static str,
        max_paths: u32,
        total: Option<u64>,
    },
    /// `left_out` of the graph's `edges` have an end without a node value,
    /// so `assortativity` or `mixing_matrix` did not count them.
    EdgesWithoutValue {
        function: &'static str,
        left_out: u64,
        edges: u64,
    },
    /// `nodes` of the graph's `of` have no trophic level, so `trophic_level`
    /// gave them NULL, or `trophic_incoherence` gave NULL for the graph.
    NoTrophicLevel {
        function: &'static str,
        nodes: usize,
        of: usize,
    },
    /// `reaching_centrality` or `global_reaching_centrality`, with `sample`
    /// not given, looked for `targets` of the graph's `nodes`: it was too
    /// large for the exact counts by default.
    ReachingSampled {
        function: &'static str,
        targets: usize,
        nodes: usize,
    },
    /// `fiedler` found `components` connected components, `alone` of them a
    /// single node, and gave each its own vector.
    ComponentsApart {
        function: &'static str,
        components: usize,
        alone: usize,
    },
    /// `triad_census` counted `count` triads of the type `triad`, too many
    /// for its `Int64` column, which has a null in their place.
    TriadsPastInt64 { triad: &'static str, count: u128 },
}

impl fmt::Display for Caveat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Caveat::NotConverged {
                function,
                iterations,
            } => {
                let (what, unit) = match *function {
                    "label_propagation" => ("its labels were still changing", "sweep"),
                    "trophic_level" => ("its levels can be far off", "iteration"),
                    "trophic_incoherence" => ("it can be far off", "iteration"),
                    "algebraic_connectivity" => ("its value is too large", "iteration"),
                    _ => ("its scores are approximate", "iteration"),
                };
                let unit = match iterations {
                    1 => unit.to_string(),
                    _ => format!("{unit}s"),
                };
                write!(
                    f,
                    "{function}() did not converge in {iterations} {unit} (max_iter => \
                     {iterations}), so {what}; pass a larger max_iter, such as max_iter => {}",
                    iterations.saturating_mul(10)
                )
            }
            Caveat::Diverged {
                function,
                iterations,
            } => write!(
                f,
                "{function}() diverged: its scores grew every round for the last \
                 {RISING} of {iterations}, so alpha is at or above 1 / the largest eigenvalue of \
                 the adjacency and the scores mean nothing; pass a smaller alpha",
                RISING = crate::algo::KATZ_RISING_ROUNDS
            ),
            Caveat::DiameterLowerBound {
                sources,
                candidates,
            } => write!(
                f,
                "diameter() is a lower bound, from {sources} of {candidates} nodes as sources; \
                 pass approximate => false for the exact diameter, which searches from every node"
            ),
            Caveat::ClosenessEstimate {
                sources,
                nodes,
                reachable,
                longest,
            } => {
                let of = format!("closeness() is an estimate from {sources} of {nodes} nodes");
                let error = ClosenessSample::error(*reachable, *nodes);
                if *longest == 0.0 {
                    return write!(
                        f,
                        "{of}, and none of them is at a distance from another node, so every \
                         score is 0; pass a larger sample"
                    );
                }
                if error >= 1.0 {
                    return write!(
                        f,
                        "{of}, too few to bound its error; pass a larger sample, or leave sample \
                         out for the exact scores"
                    );
                }
                let isolated = match reachable == sources {
                    true => String::new(),
                    false => format!(" ({reachable} that any node reaches)"),
                };
                write!(
                    f,
                    "{of}{isolated}: at 95% confidence, a node that reaches all {reachable} has \
                     its average distance within {} of the exact one ({percent:.1}% of {}, the \
                     longest distance found), one that reaches a quarter of them within twice \
                     that, and the share of the nodes each reaches is within {percent:.1} points; \
                     a larger sample is closer",
                    figure(error * longest),
                    figure(*longest),
                    percent = error * 100.0,
                )
            }
            Caveat::LabelsStillChanging { rounds } => write!(
                f,
                "label_propagation(synchronous => true): labels were still changing after \
                 {rounds} round{} (max_iter => {rounds}). Labels updated all at once can swap \
                 between nodes for ever, so more rounds may not settle them",
                if *rounds == 1 { "" } else { "s" },
            ),
            Caveat::NodesWithoutGroup {
                function,
                without,
                nodes,
            } => write!(
                f,
                "{function}(): {without} of {nodes} nodes have no group, so their counts are \
                 NULL and no path through or between them is counted"
            ),
            Caveat::HarmonicEstimate {
                sources,
                nodes,
                shortest,
            } => {
                let of = format!("harmonic() is an estimate from {sources} of {nodes} nodes");
                let Some(shortest) = shortest else {
                    return write!(
                        f,
                        "{of}, and none of them is at a distance from another node, so every \
                         score is 0; pass a larger sample"
                    );
                };
                let error = HarmonicSample::error(*sources, *nodes);
                if error >= 1.0 {
                    return write!(
                        f,
                        "{of}, too few to bound its error; pass a larger sample, or leave sample \
                         out for the exact scores"
                    );
                }
                // No score is above one term, 1 / distance, for each node.
                let most = *nodes as f64 / shortest;
                let what = match *shortest == 1.0 {
                    true => "the number of nodes".to_string(),
                    false => format!(
                        "the number of nodes over {}, the shortest distance found",
                        figure(*shortest)
                    ),
                };
                write!(
                    f,
                    "{of}: at 95% confidence, every score is within {} of the exact one \
                     ({:.1}% of {}, {what}); a larger sample is closer",
                    figure(error * most),
                    error * 100.0,
                    figure(most),
                )
            }
            Caveat::LevelPastLast {
                function,
                level,
                levels,
            } => {
                let there_are = match levels {
                    1 => "there is 1 level, 0".to_string(),
                    n => format!("there are {n} levels, 0 to {}", n - 1),
                };
                write!(
                    f,
                    "{function}(level => {level}): {there_are}, so this is the last"
                )
            }
            Caveat::PathsLeftOut {
                function,
                max_paths,
                total,
            } => {
                let of = match total {
                    Some(n) => format!("{max_paths} of {n} shortest paths"),
                    None => format!("{max_paths} shortest paths of more"),
                };
                write!(
                    f,
                    "{function}() returned {of}, its limit (max_paths => {max_paths}); pass a \
                     larger max_paths for more"
                )
            }
            Caveat::EdgesWithoutValue {
                function,
                left_out,
                edges,
            } => write!(
                f,
                "{function}() left out {left_out} of {edges} edges, with an end that has no value"
            ),
            Caveat::NoTrophicLevel {
                function,
                nodes,
                of,
            } => {
                let have = if *nodes == 1 { "has" } else { "have" };
                let what = match *function {
                    "trophic_level" => "its level is NULL there",
                    _ => "it is NULL",
                };
                write!(
                    f,
                    "{function}(): {nodes} of {of} nodes {have} no trophic level, so {what}: each \
                     is on or after a cycle that no path enters from a node with no incoming edge"
                )
            }
            Caveat::ReachingSampled {
                function,
                targets,
                nodes,
            } => write!(
                f,
                "{function}() is an estimate, from which of {targets} of the {nodes} nodes each \
                 node reaches; pass sample => 1.0 for the exact value, which can take long on a \
                 graph this large"
            ),
            Caveat::ComponentsApart {
                function,
                components,
                alone,
            } => {
                let alone = match alone {
                    0 => String::new(),
                    n => format!(" ({n} a node alone, which has NULL)"),
                };
                write!(
                    f,
                    "{function}(): the graph is in {components} connected components{alone}, so \
                     each has a vector of its own, and the signs split each in two, not the \
                     graph; connected_components() says which node is in which"
                )
            }
            Caveat::TriadsPastInt64 { triad, count } => write!(
                f,
                "triad_census() found {count} triads of type {triad}, more than an Int64 holds, \
                 so their count is NULL"
            ),
        }
    }
}

/// `x` for a person to read: three significant digits, a whole number whole.
fn figure(x: f64) -> String {
    if x.fract() == 0.0 && x < 1e15 {
        return format!("{x}");
    }
    let digits = 2 - x.abs().log10().floor() as i32;
    if (0..=8).contains(&digits) {
        format!("{x:.*}", digits as usize)
    } else if digits < 0 && x < 1e15 {
        format!("{x:.0}")
    } else {
        format!("{x:.2e}")
    }
}

/// Evaluates calls over one topology and mask, sharing work between them.
///
/// Calls made through one evaluator share:
///
/// 1. **A repeated call.** The same [`Call`] over the same weights is computed
///    once; asking for it again, at another dtype or for another of its
///    outputs, returns the stored arrays. Weights are told apart by address,
///    which the `'a` borrow keeps fixed for the evaluator's life.
/// 2. **The triangle pass.** `triangle_count` and `clustering_coefficient` both
///    rest on one undirected view and one sorted-adjacency intersection pass,
///    computed by whichever is asked for first.
/// 3. **The symmetric views** the `direction='both'` forms of `pagerank` and
///    `betweenness` run over: built once (once per weight column, weighted),
///    and taken from the topology's own cache when there is no mask.
/// 4. **A layout's two columns**, `x` and `y`, from one simulation.
/// 5. **The lowpoint search** behind `articulation_points`, `bridges` and
///    `biconnected_components` ([`Lowpoint`]), run by whichever is asked for first;
///    `local_bridges` reads the bridges off it too where it has been run, and
///    finds them for less where not.
///
/// A neighbour aggregation is not stored: it is a single segmented reduction,
/// cheaper than the key it would need.
pub struct Evaluator<'a> {
    topo: &'a Topology,
    mask: Option<&'a EdgeMask>,
    /// Computed outputs, by call and weight address.
    pub(super) memo: HashMap<(Call, Option<usize>), Arc<[ArrayRef]>>,
    /// The per-node triangle counts and, once a call has needed them, the
    /// undirected degrees (not the undirected view: see
    /// [`triangles_and_degrees`]).
    pub(super) triangles: Option<(Vec<u64>, Option<Vec<u32>>)>,
    /// The lowpoint search over the undirected view.
    pub(super) lowpoint: Option<Lowpoint>,
    /// The masked unweighted symmetric view (unmasked, the topology caches it).
    symmetric: Option<Topology>,
    /// The weighted symmetric views and their per-row weights, by the address of
    /// the weight column.
    symmetric_weighted: HashMap<usize, (Topology, Vec<f64>)>,
    /// The levels of the `louvain` calls given a `level`, by the call without
    /// it and the address of its weights.
    pub(super) levels: HashMap<(Call, Option<usize>), LouvainLevels>,
    /// The reversed graph, the `direction='in'` input of `pagerank` and
    /// `betweenness` (#415), built on first use.
    transposed: Option<Topology>,
    /// What the calls computed so far have to say about their results, in
    /// the order they were computed; a call computed once says it once.
    caveats: Vec<Caveat>,
    /// The nodes in the order of their ids, for a call that breaks ties by
    /// id; `None` is the order of their numbers.
    id_order: Option<&'a [u32]>,
}

impl<'a> Evaluator<'a> {
    /// An evaluator over `topo`, reading only the edge rows `mask` keeps
    /// (`None`: every row).
    pub fn new(topo: &'a Topology, mask: Option<&'a EdgeMask>) -> Self {
        Evaluator {
            topo,
            mask,
            memo: HashMap::new(),
            triangles: None,
            lowpoint: None,
            symmetric: None,
            symmetric_weighted: HashMap::new(),
            levels: HashMap::new(),
            transposed: None,
            caveats: Vec::new(),
            id_order: None,
        }
    }

    /// This evaluator, told the order of the node ids: every node once, by
    /// its number, the one of the smallest id first. Read by
    /// `label_propagation` with `synchronous`, whose ties go to the smallest
    /// id.
    pub fn with_id_order(mut self, order: Option<&'a [u32]>) -> Self {
        self.id_order = order;
        self
    }

    /// What the calls computed since the last time this was asked have to
    /// say about their results ([`Caveat`]), in the order they were
    /// computed. A call taken from the memo says nothing again.
    pub fn take_caveats(&mut self) -> Vec<Caveat> {
        std::mem::take(&mut self.caveats)
    }

    /// Every output column of `call`, at its spec's types, in its spec's order.
    ///
    /// A per-node function's columns have one row per node in dense order; a
    /// statistic's have one row; a per-edge function's one row per edge it
    /// picks out, in edge order, its first columns the edge's keys (see
    /// [`super::Shape::PerEdge`]).
    pub fn evaluate(
        &mut self,
        call: &Call,
        inputs: Inputs<'a>,
    ) -> Result<Arc<[ArrayRef]>, DispatchError> {
        let spec = call.spec();
        if let Some(w) = inputs.weights {
            if !spec.weighted() {
                return Err(DispatchError::UnexpectedWeights {
                    function: spec.name,
                });
            }
            if w.len() != self.topo.n_edges() {
                return Err(DispatchError::WeightCount {
                    expected: self.topo.n_edges(),
                    got: w.len(),
                });
            }
        }
        // What a front end refuses in words of its own.
        match call {
            Call::ClusteringCoefficient { mode }
                if *mode != "undirected" && inputs.weights.is_some() =>
            {
                return Err(DispatchError::UnexpectedWeights {
                    function: spec.name,
                });
            }
            Call::LabelPropagation {
                synchronous: true, ..
            } if inputs.attribute.is_some() => {
                return Err(DispatchError::UnexpectedAttribute {
                    function: spec.name,
                });
            }
            _ => {}
        }
        if let Call::NeighborAgg { direction, agg } = *call {
            let attr = inputs.attribute.ok_or(DispatchError::MissingAttribute {
                function: spec.name,
            })?;
            if attr.len() != self.topo.n_nodes() {
                return Err(DispatchError::AttributeCount {
                    expected: self.topo.n_nodes(),
                    got: attr.len(),
                });
            }
            let values = neighbor_aggregate(self.topo, attr, self.mask, direction, agg);
            return Ok(Arc::from(
                [Arc::new(Float64Array::from(values)) as ArrayRef],
            ));
        }
        if let (Call::Robustness { .. }, Some(scores)) = (call, inputs.attribute) {
            // Node scores set the removal order. Not stored: the key has no
            // place for them, and the call is one pass.
            if scores.len() != self.topo.n_nodes() {
                return Err(DispatchError::AttributeCount {
                    expected: self.topo.n_nodes(),
                    got: scores.len(),
                });
            }
            let curve = attack(self.topo, self.mask, AttackOrder::Scores(scores));
            return Ok(Arc::from(robustness_columns(curve)));
        }
        if let (Call::Assortativity { direction, kind }, Some(values)) = (call, inputs.attribute) {
            // By an attribute, not by degree. Not stored, as robustness'.
            if values.len() != self.topo.n_nodes() {
                return Err(DispatchError::AttributeCount {
                    expected: self.topo.n_nodes(),
                    got: values.len(),
                });
            }
            let categorical = *kind == "categorical";
            let found = stats::attribute_assortativity(
                self.topo,
                self.mask,
                values,
                categorical,
                *direction,
            );
            if found.left_out > 0 {
                self.caveats.push(Caveat::EdgesWithoutValue {
                    function: spec.name,
                    left_out: found.left_out,
                    edges: found.edges,
                });
            }
            let column = Float64Array::from(vec![found.coefficient]);
            return Ok(Arc::from([Arc::new(column) as ArrayRef]));
        }
        if let (Call::LabelPropagation { .. } | Call::Louvain { .. }, Some(given)) =
            (call, inputs.attribute)
        {
            // Not stored, as for `robustness`.
            if given.len() != self.topo.n_nodes() {
                return Err(DispatchError::AttributeCount {
                    expected: self.topo.n_nodes(),
                    got: given.len(),
                });
            }
            let given: Vec<Option<u32>> = given.iter().map(|x| x.map(|x| x as u32)).collect();
            let column = self.communities_from(call, inputs.weights, &given);
            return Ok(Arc::from([column]));
        }
        if inputs.attribute.is_some() {
            return Err(DispatchError::UnexpectedAttribute {
                function: spec.name,
            });
        }
        let key = (*call, inputs.weights.map(|w| w.as_ptr() as usize));
        if let Some(hit) = self.memo.get(&key) {
            return Ok(Arc::clone(hit));
        }
        let arrays: Arc<[ArrayRef]> = match call.unnormalized() {
            // Scaled from the counts, which a call for both shares.
            Some(counts) => {
                let counts = self.evaluate(&counts, inputs)?;
                Arc::from(normalized(call, self.topo.n_nodes(), &counts))
            }
            None => Arc::from(self.compute(call, inputs.weights)),
        };
        self.memo.insert(key, Arc::clone(&arrays));
        Ok(arrays)
    }

    /// One output column of `call`, emitted at `dtype`.
    ///
    /// Narrowing happens after the shared computation, so the `f64` and `f32`
    /// forms of one call cost one run.
    pub fn column(
        &mut self,
        call: &Call,
        inputs: Inputs<'a>,
        output: usize,
        dtype: OutputDtype,
    ) -> Result<ArrayRef, DispatchError> {
        let function = call.name();
        if dtype == OutputDtype::F32 && !call.spec().narrows() {
            return Err(DispatchError::NotNarrowable { function });
        }
        let outputs = self.evaluate(call, inputs)?;
        let base = outputs
            .get(output)
            .ok_or(DispatchError::NoSuchOutput { function, output })?;
        Ok(match dtype {
            // Float64 -> Float32 is an infallible cast (nulls kept).
            OutputDtype::F32 => arrow::compute::cast(base, &DataType::Float32)
                .expect("narrowing a float column to f32 is infallible"),
            OutputDtype::F64 => Arc::clone(base),
        })
    }

    /// The unweighted symmetric view: the topology's cached one when unmasked,
    /// otherwise built on first use.
    fn symmetric(&mut self) -> &Topology {
        let (topo, mask) = (self.topo, self.mask);
        match mask {
            None => topo.symmetric(),
            Some(m) => self
                .symmetric
                .get_or_insert_with(|| symmetric_view(topo, Some(m))),
        }
    }

    /// The weighted symmetric view over `weights`, built on first use.
    fn symmetric_weighted(&mut self, weights: &[f64]) -> (&Topology, &[f64]) {
        let (topo, mask) = (self.topo, self.mask);
        let (sym, sw) = self
            .symmetric_weighted
            .entry(weights.as_ptr() as usize)
            .or_insert_with(|| symmetric_view_weighted(topo, weights, mask));
        (sym, sw)
    }

    /// The reversed graph (see [`Topology::transposed`]), built on first use.
    /// It keeps the edge ids, so the mask and the weights apply to it as they
    /// are.
    fn transposed(&mut self) -> &Topology {
        let topo = self.topo;
        self.transposed.get_or_insert_with(|| topo.transposed())
    }

    /// The per-node triangle counts, computed on first use: without the
    /// undirected degrees, which `triangle_count` does not need and which
    /// cost a little more ([`triangles_only`]).
    fn triangle_counts(&mut self) -> &[u64] {
        let (topo, mask) = (self.topo, self.mask);
        &self
            .triangles
            .get_or_insert_with(|| (triangles_only(topo, mask), None))
            .0
    }

    /// The per-node triangle counts and undirected degrees, computed on
    /// first use; only the degrees if the counts are here already.
    fn triangles(&mut self) -> (&[u64], &[u32]) {
        let (topo, mask) = (self.topo, self.mask);
        let (counts, degree) = self.triangles.get_or_insert_with(|| {
            let (counts, degree) = triangles_and_degrees(topo, mask);
            (counts, Some(degree))
        });
        let degree = degree.get_or_insert_with(|| topo.undirected_degrees(mask));
        (counts, degree)
    }

    /// The lowpoint search, run on first use.
    fn lowpoint(&mut self) -> &Lowpoint {
        let (topo, mask) = (self.topo, self.mask);
        self.lowpoint.get_or_insert_with(|| lowpoint(topo, mask))
    }

    /// `label_propagation` or `louvain` from the labels `given`.
    fn communities_from(
        &mut self,
        call: &Call,
        weights: Option<&[f64]>,
        given: &[Option<u32>],
    ) -> ArrayRef {
        let (topo, mask) = (self.topo, self.mask);
        match *call {
            Call::LabelPropagation {
                max_iter,
                seed,
                parallel,
                fixed,
                synchronous: _,
            } => {
                let run = label_propagation_from(
                    topo, weights, mask, given, fixed, max_iter, seed, parallel,
                );
                self.say_labels_changing(&run);
                let labels = run.labels.into_iter();
                Arc::new(UInt32Array::from_iter(
                    labels.map(|l| (l != NO_LABEL).then_some(l)),
                ))
            }
            Call::Louvain {
                resolution,
                seed,
                parallel,
                level,
            } => {
                let parallel =
                    parallel.unwrap_or_else(|| crate::algo::louvain_parallel_by_default(topo));
                let levels =
                    louvain_levels(topo, weights, mask, resolution, seed, parallel, Some(given));
                let mut labels = self.level_of(&levels, level);
                keep_community_numbers(&mut labels, given);
                Arc::new(UInt32Array::from(labels))
            }
            _ => unreachable!("only the calls that take labels"),
        }
    }

    /// The labels at `level` of `levels` (`None`: the last), saying so when
    /// it is past the last.
    fn level_of(&mut self, levels: &LouvainLevels, level: Option<u32>) -> Vec<u32> {
        if let Some(level) = level.filter(|&l| l as usize >= levels.len()) {
            self.caveats.push(Caveat::LevelPastLast {
                function: "louvain",
                level,
                levels: levels.len(),
            });
        }
        levels.labels(level.map_or(usize::MAX, |l| l as usize))
    }

    /// A caveat for a label propagation that stopped at its `max_iter`.
    fn say_labels_changing(&mut self, run: &Labels) {
        if !run.converged {
            self.caveats.push(Caveat::NotConverged {
                function: "label_propagation",
                iterations: run.sweeps,
            });
        }
    }

    /// Run one call, returning every column it produces. `weights` is checked
    /// by the caller.
    fn compute(&mut self, call: &Call, weights: Option<&[f64]>) -> Vec<ArrayRef> {
        let (topo, mask) = (self.topo, self.mask);
        let one = |a: ArrayRef| vec![a];
        match *call {
            Call::LayoutFa2 {
                multilevel,
                iterations,
                k,
                gravity,
                strong_gravity,
                lin_log,
                theta,
                jitter_tolerance,
                compact,
                seed,
            } => {
                let base = if multilevel {
                    MultilevelParams::default().fa2
                } else {
                    Fa2Params::default()
                };
                let fa2 = Fa2Params {
                    iterations: iterations.unwrap_or(base.iterations),
                    k: k as f32,
                    gravity: gravity as f32,
                    strong_gravity,
                    lin_log,
                    theta: theta.map_or(base.theta, |t| t as f32),
                    jitter_tolerance: jitter_tolerance as f32,
                    seed,
                };
                xy(in_original(topo, |topo| {
                    let (mut x, mut y) = if multilevel {
                        coarse_to_fine(topo, mask, fa2, iterations)
                    } else {
                        layout_fa2(topo, mask, fa2)
                    };
                    if compact {
                        let view = undirected_view(topo, mask);
                        let ends = view.get().offsets.windows(2);
                        let mass: Vec<f32> = ends.map(|w| (w[1] - w[0]) as f32 + 1.0).collect();
                        compact_layout(&mut x, &mut y, &mass);
                    }
                    (x, y)
                }))
            }
            Call::LayoutFr {
                iterations,
                k,
                gravity,
                seed,
            } => xy(in_original(topo, |topo| {
                layout_fr(topo, mask, layout_params(iterations, k, gravity, seed))
            })),
            Call::Degree { direction, .. } => {
                one(Arc::new(UInt32Array::from(degree(topo, mask, direction))))
            }
            Call::PageRank {
                damping,
                max_iter,
                tol,
                direction,
            } => {
                let params = PageRankParams {
                    damping,
                    max_iter,
                    tol,
                };
                // `Both` runs the unchanged directed kernel over the symmetric view
                // (each undirected edge as two rows): NetworkX's `pagerank` on an
                // undirected graph.
                let run = match (direction, weights) {
                    (Direction::Both, Some(w)) => {
                        let (sym, sw) = self.symmetric_weighted(w);
                        pagerank_weighted(sym, sw, None, params)
                    }
                    (Direction::Both, None) => pagerank(self.symmetric(), None, params),
                    // `In` runs it over the reversed graph: a walk that
                    // follows in-edges (NetworkX's `pagerank(G.reverse())`).
                    (Direction::In, Some(w)) => {
                        pagerank_weighted(self.transposed(), w, mask, params)
                    }
                    (Direction::In, None) => pagerank(self.transposed(), mask, params),
                    (_, Some(w)) => pagerank_weighted(topo, w, mask, params),
                    (_, None) => pagerank(topo, mask, params),
                };
                self.say_if_stopped("pagerank", tol, run.converged, run.iterations);
                one(Arc::new(Float64Array::from(run.scores)))
            }
            Call::ConnectedComponents { strong } => {
                let labels = if strong {
                    connected_components_strong(topo, mask)
                } else {
                    connected_components_weak(topo, mask)
                };
                one(Arc::new(UInt32Array::from(labels)))
            }
            // The triangle-family pair: both read the shared intermediate, so
            // whichever is asked for first pays for the intersection pass.
            Call::TriangleCount => {
                if topo.n_nodes() == 0 {
                    return one(Arc::new(UInt64Array::from(Vec::<u64>::new())));
                }
                let counts = self.triangle_counts();
                one(Arc::new(UInt64Array::from(counts.to_vec())))
            }
            Call::ClusteringCoefficient {
                mode: "graphalytics",
            } => one(Arc::new(Float64Array::from(clustering_graphalytics(
                topo, mask,
            )))),
            Call::ClusteringCoefficient { mode: "fagiolo" } => {
                one(Arc::new(Float64Array::from(clustering_fagiolo(topo, mask))))
            }
            Call::ClusteringCoefficient { .. } => {
                if topo.n_nodes() == 0 {
                    return one(Arc::new(Float64Array::from(Vec::<f64>::new())));
                }
                if let Some(w) = weights {
                    let (sym, sw) = self.symmetric_weighted(w);
                    return one(Arc::new(Float64Array::from(weighted_clustering(sym, sw))));
                }
                let (counts, degree) = self.triangles();
                one(Arc::new(Float64Array::from(clustering_from_degrees(
                    degree, counts,
                ))))
            }
            // The lowpoint three: each reads the shared search.
            Call::ArticulationPoints => {
                let points = articulation_points_from(self.lowpoint());
                vec![
                    Arc::new(BooleanArray::from(points.is_cut)),
                    Arc::new(UInt32Array::from(points.pieces)),
                    Arc::new(UInt32Array::from(points.stranded)),
                ]
            }
            Call::Bridges => {
                let bridges = bridges_from(topo, mask, self.lowpoint());
                vec![
                    Arc::new(UInt32Array::from(bridges.src)),
                    Arc::new(UInt32Array::from(bridges.dst)),
                    Arc::new(UInt32Array::from(bridges.edge)),
                ]
            }
            Call::BiconnectedComponents => {
                let blocks = biconnected_components_from(topo, mask, self.lowpoint());
                vec![
                    Arc::new(UInt32Array::from(blocks.src)),
                    Arc::new(UInt32Array::from(blocks.dst)),
                    Arc::new(UInt32Array::from(blocks.edge)),
                    Arc::new(UInt32Array::from(blocks.component)),
                ]
            }
            Call::CoreNumber => one(Arc::new(UInt32Array::from(core_number(topo, mask)))),
            Call::EdgeSupport => edge_count_columns(edge_support(topo, mask)),
            Call::TrussNumber => edge_count_columns(truss_number(topo, mask)),
            Call::LocalBridges => {
                let rows = local_bridges_from(topo, mask, self.lowpoint.as_ref());
                vec![
                    Arc::new(UInt32Array::from(rows.src)),
                    Arc::new(UInt32Array::from(rows.dst)),
                    Arc::new(UInt32Array::from(rows.edge)),
                    Arc::new(UInt32Array::from(rows.span)),
                ]
            }
            Call::TrophicLevel { max_iter, tol } => {
                let run = trophic_levels(topo, weights, mask, max_iter, tol);
                let without = run.levels.iter().filter(|x| x.is_none()).count();
                self.say_trophic(call.name(), without, run.converged, run.iterations);
                one(Arc::new(Float64Array::from(run.levels)))
            }
            Call::TrophicIncoherence { max_iter, tol } => {
                let run = trophic_incoherence(topo, weights, mask, max_iter, tol);
                let without = run.without_level;
                // NULL already says all there is to say of the rest.
                let converged = run.converged || run.value.is_none();
                self.say_trophic(call.name(), without, converged, run.iterations);
                one(Arc::new(Float64Array::from(vec![run.value])))
            }
            Call::FlowHierarchy => one(Arc::new(Float64Array::from(vec![flow_hierarchy(
                topo, weights, mask,
            )]))),
            Call::ReachingCentrality { direction, sample } => {
                let run = reaching_centrality(topo, mask, direction, sample);
                self.say_if_sampled(call.name(), sample, &run);
                one(Arc::new(Float64Array::from(run.scores)))
            }
            Call::GlobalReachingCentrality { direction, sample } => {
                let run = reaching_centrality(topo, mask, direction, sample);
                self.say_if_sampled(call.name(), sample, &run);
                one(Arc::new(Float64Array::from(vec![run.global()])))
            }
            Call::Constraint => {
                let scores = constraint(topo, weights, mask);
                one(Arc::new(Float64Array::from(scores)))
            }
            Call::EffectiveSize => {
                let found = effective_size(topo, weights, mask);
                vec![
                    Arc::new(Float64Array::from(found.size)),
                    Arc::new(Float64Array::from(found.efficiency)),
                ]
            }
            Call::LocalEfficiency => {
                one(Arc::new(Float64Array::from(local_efficiency(topo, mask))))
            }
            Call::Coloring { strategy } => {
                let strategy = match strategy {
                    "smallest_last" => ColoringStrategy::SmallestLast,
                    "dsatur" => ColoringStrategy::Dsatur,
                    _ => ColoringStrategy::LargestFirst,
                };
                one(Arc::new(UInt32Array::from(coloring(topo, mask, strategy))))
            }
            Call::IndependentSet { seed } => {
                let chosen = independent_set(topo, mask, seed);
                one(Arc::new(BooleanArray::from(chosen)))
            }
            Call::Closeness {
                direction,
                wf_improved,
                sample,
                sample_size,
                seed,
            } => {
                let Some(sample) = share(sample, sample_size, topo.n_nodes()) else {
                    let scores = match weights {
                        Some(w) => {
                            closeness_weighted_directed(topo, w, mask, direction, wf_improved)
                        }
                        None => closeness_directed(topo, mask, direction, wf_improved),
                    };
                    return one(Arc::new(Float64Array::from(scores)));
                };
                let found =
                    closeness_sampled(topo, weights, mask, direction, wf_improved, sample, seed);
                // With every node sampled the scores are exact.
                if !found.is_exact() {
                    self.caveats.push(Caveat::ClosenessEstimate {
                        sources: found.sources,
                        nodes: topo.n_nodes(),
                        reachable: found.reachable,
                        longest: found.longest,
                    });
                }
                one(Arc::new(Float64Array::from(found.scores)))
            }
            Call::Harmonic {
                direction,
                sample,
                sample_size,
                seed,
            } => {
                let Some(sample) = share(sample, sample_size, topo.n_nodes()) else {
                    let scores = match weights {
                        Some(w) => harmonic_weighted(topo, w, mask, direction),
                        None => harmonic(topo, mask, direction),
                    };
                    return one(Arc::new(Float64Array::from(scores)));
                };
                let found = harmonic_sampled(topo, weights, mask, direction, sample, seed);
                if !found.is_exact() {
                    self.caveats.push(Caveat::HarmonicEstimate {
                        sources: found.sources,
                        nodes: topo.n_nodes(),
                        shortest: found.shortest,
                    });
                }
                one(Arc::new(Float64Array::from(found.scores)))
            }
            Call::Betweenness {
                sample,
                sample_size,
                seed,
                direction,
                endpoints: true,
                ..
            } => {
                let sample = share(sample, sample_size, topo.n_nodes());
                let run = |topo: &Topology, w: Option<&[f64]>, mask| {
                    betweenness_with_endpoints(topo, w, mask, sample, seed)
                };
                // The views and the halving are those of the form below.
                let scores: Vec<f64> = match (direction, weights) {
                    (Direction::Both, w) => {
                        let twice = match w {
                            Some(w) => {
                                let (sym, sw) = self.symmetric_weighted(w);
                                run(sym, Some(sw), None)
                            }
                            None => run(self.symmetric(), None, None),
                        };
                        twice.into_iter().map(|x| x * 0.5).collect()
                    }
                    (Direction::In, w) => run(self.transposed(), w, mask),
                    (Direction::Out, w) => run(topo, w, mask),
                };
                one(Arc::new(Float64Array::from(scores)))
            }
            Call::Betweenness {
                sample,
                sample_size,
                seed,
                direction,
                ..
            } => {
                let sample = share(sample, sample_size, topo.n_nodes());
                let scores = match (direction, weights) {
                    // `Both`: Brandes over the symmetric view counts every unordered
                    // pair twice (once from each end), so halve, as NetworkX does
                    // for an undirected graph.
                    (Direction::Both, w) => {
                        let bc = match w {
                            Some(w) => {
                                let (sym, sw) = self.symmetric_weighted(w);
                                betweenness_weighted(sym, sw, None, sample, seed)
                            }
                            None => betweenness(self.symmetric(), None, sample, seed),
                        };
                        bc.into_iter().map(|x| x * 0.5).collect()
                    }
                    // `In`: the reversed graph. Exact values are those of
                    // `Out` (a shortest path reversed is one); a sample draws
                    // its sources among the targets of the stored rows.
                    (Direction::In, Some(w)) => {
                        betweenness_weighted(self.transposed(), w, mask, sample, seed)
                    }
                    (Direction::In, None) => betweenness(self.transposed(), mask, sample, seed),
                    (_, Some(w)) => betweenness_weighted(topo, w, mask, sample, seed),
                    (_, None) => betweenness(topo, mask, sample, seed),
                };
                one(Arc::new(Float64Array::from(scores)))
            }
            Call::EdgeBetweenness {
                sample,
                sample_size,
                seed,
                direction,
                ..
            } => {
                let sample = share(sample, sample_size, topo.n_nodes());
                let rows = match (direction, weights) {
                    // `Both`: Brandes over the symmetric view, each pair's two
                    // directed scores averaged (NetworkX's halving).
                    (Direction::Both, Some(w)) => {
                        let (sym, sw) = self.symmetric_weighted(w);
                        let scores = edge_betweenness_weighted(sym, sw, None, sample, seed);
                        undirected_edge_rows(topo, mask, sym, &scores)
                    }
                    (Direction::Both, None) => {
                        let sym = self.symmetric();
                        let scores = edge_betweenness(sym, None, sample, seed);
                        undirected_edge_rows(topo, mask, sym, &scores)
                    }
                    // `In`: the reversed graph keeps the edge ids.
                    (Direction::In, w) => {
                        let rev = self.transposed();
                        let scores = match w {
                            Some(w) => edge_betweenness_weighted(rev, w, mask, sample, seed),
                            None => edge_betweenness(rev, mask, sample, seed),
                        };
                        edge_rows(topo, mask, &scores)
                    }
                    (_, w) => {
                        let scores = match w {
                            Some(w) => edge_betweenness_weighted(topo, w, mask, sample, seed),
                            None => edge_betweenness(topo, mask, sample, seed),
                        };
                        edge_rows(topo, mask, &scores)
                    }
                };
                vec![
                    Arc::new(UInt32Array::from(rows.src)),
                    Arc::new(UInt32Array::from(rows.dst)),
                    Arc::new(UInt32Array::from(rows.edge)),
                    Arc::new(Float64Array::from(rows.score)),
                ]
            }
            Call::SpanningTree { maximum } => {
                let objective = match maximum {
                    true => Objective::Max,
                    false => Objective::Min,
                };
                let tree = spanning_tree(topo, weights, mask, objective);
                vec![
                    Arc::new(UInt32Array::from(tree.src)),
                    Arc::new(UInt32Array::from(tree.dst)),
                    Arc::new(UInt32Array::from(tree.edge)),
                    Arc::new(Float64Array::from(tree.score)),
                ]
            }
            Call::LabelPropagation {
                max_iter,
                synchronous: true,
                ..
            } => {
                let run =
                    label_propagation_synchronous(topo, weights, mask, max_iter, self.id_order);
                if !run.converged {
                    self.caveats
                        .push(Caveat::LabelsStillChanging { rounds: run.sweeps });
                }
                one(Arc::new(UInt32Array::from(run.labels)))
            }
            Call::LabelPropagation {
                max_iter,
                seed,
                parallel,
                // Without labels, nothing to fix.
                fixed: _,
                synchronous: false,
            } => {
                let run = match weights {
                    Some(w) => label_propagation_weighted(topo, w, mask, max_iter, seed, parallel),
                    None => label_propagation(topo, mask, max_iter, seed, parallel),
                };
                self.say_labels_changing(&run);
                one(Arc::new(UInt32Array::from(run.labels)))
            }
            Call::Louvain {
                resolution,
                seed,
                parallel,
                level,
            } => {
                // Unsaid, a large graph's nodes move in parallel sub-rounds.
                let run_parallel =
                    || parallel.unwrap_or_else(|| crate::algo::louvain_parallel_by_default(topo));
                // The levels asked of one run come from one run.
                if level.is_some() {
                    let run = Call::Louvain {
                        resolution,
                        seed,
                        parallel,
                        level: None,
                    };
                    let key = (run, weights.map(|w| w.as_ptr() as usize));
                    let levels = self.levels.remove(&key).unwrap_or_else(|| {
                        louvain_levels(topo, weights, mask, resolution, seed, run_parallel(), None)
                    });
                    let labels = self.level_of(&levels, level);
                    self.levels.insert(key, levels);
                    return one(Arc::new(UInt32Array::from(labels)));
                }
                let parallel = run_parallel();
                let labels = match weights {
                    Some(w) => louvain_weighted(topo, w, mask, resolution, seed, parallel),
                    None => louvain(topo, mask, resolution, seed, parallel),
                };
                one(Arc::new(UInt32Array::from(labels)))
            }
            Call::Leiden {
                resolution,
                seed,
                cpm,
            } => {
                let objective = match cpm {
                    true => LeidenObjective::Cpm,
                    false => LeidenObjective::Modularity,
                };
                one(Arc::new(UInt32Array::from(leiden(
                    topo, weights, mask, objective, resolution, seed,
                ))))
            }
            Call::NeighborAgg { .. } => unreachable!("evaluated without the memo"),
            Call::Density { direction } => one(Arc::new(Float64Array::from(vec![stats::density(
                topo, mask, direction,
            )]))),
            Call::AvgPathLength { sample, direction } => {
                one(Arc::new(Float64Array::from(vec![stats::avg_path_length(
                    topo, mask, sample, direction,
                )])))
            }
            Call::Diameter {
                approximate,
                direction,
            } => {
                let d = stats::diameter(topo, mask, approximate, direction);
                // A bound the caller asked for (`approximate => true`) is not
                // said: only one the default chose.
                if approximate.is_none() && !d.is_exact() {
                    self.caveats.push(Caveat::DiameterLowerBound {
                        sources: d.sources,
                        candidates: d.candidates,
                    });
                }
                one(Arc::new(Int64Array::from(vec![d.value])))
            }
            Call::Describe {
                full,
                direction,
                touched,
            } => {
                let d = stats::describe(topo, mask, full, direction, touched);
                vec![
                    Arc::new(Int64Array::from(vec![d.n_nodes])),
                    Arc::new(Int64Array::from(vec![d.n_edges])),
                    Arc::new(Float64Array::from(vec![d.density])),
                    Arc::new(Float64Array::from(vec![d.avg_degree])),
                    Arc::new(Int64Array::from(vec![d.n_components])),
                ]
            }
            Call::Strength { direction } => one(Arc::new(Float64Array::from(strength(
                topo, weights, mask, direction,
            )))),
            Call::Eigenvector {
                max_iter,
                tol,
                direction,
            } => {
                let run = self.spectral(direction, weights, |t, w, m| {
                    eigenvector(t, w, m, max_iter, tol)
                });
                self.say_if_not_converged("eigenvector", tol, &run);
                one(Arc::new(Float64Array::from(run.scores)))
            }
            Call::Katz {
                alpha,
                max_iter,
                tol,
                direction,
            } => {
                let run = self.spectral(direction, weights, |t, w, m| {
                    katz(t, w, m, alpha, max_iter, tol)
                });
                self.say_if_not_converged("katz", tol, &run);
                one(Arc::new(Float64Array::from(run.scores)))
            }
            Call::Fiedler {
                max_iter,
                tol,
                seed,
            } => {
                let params = SpectralParams {
                    max_iter,
                    tol,
                    seed,
                };
                let run = fiedler(topo, weights, mask, params);
                if run.components > 1 {
                    self.caveats.push(Caveat::ComponentsApart {
                        function: "fiedler",
                        components: run.components,
                        alone: run.vector.iter().filter(|x| x.is_none()).count(),
                    });
                }
                if !run.converged {
                    self.caveats.push(Caveat::NotConverged {
                        function: "fiedler",
                        iterations: run.iterations,
                    });
                }
                one(Arc::new(Float64Array::from(run.vector)))
            }
            Call::AlgebraicConnectivity {
                max_iter,
                tol,
                seed,
            } => {
                let params = SpectralParams {
                    max_iter,
                    tol,
                    seed,
                };
                let run = algebraic_connectivity(topo, weights, mask, params);
                if !run.converged {
                    self.caveats.push(Caveat::NotConverged {
                        function: "algebraic_connectivity",
                        iterations: run.iterations,
                    });
                }
                one(Arc::new(Float64Array::from(vec![run.value])))
            }
            Call::Robustness { order, seed } => {
                let order = match order {
                    "adaptive" => AttackOrder::Adaptive,
                    "random" => AttackOrder::Random(seed),
                    _ => AttackOrder::Degree,
                };
                robustness_columns(attack(topo, mask, order))
            }
            Call::Reciprocity => {
                let dyads = dyad_census(topo, mask, topo.n_nodes());
                one(Arc::new(Float64Array::from(vec![dyads.reciprocity()])))
            }
            Call::NodeReciprocity => {
                one(Arc::new(Float64Array::from(node_reciprocity(topo, mask))))
            }
            Call::DirectedTriangles => {
                let found = directed_triangles(topo, mask);
                vec![
                    Arc::new(UInt64Array::from(found.cycles)),
                    Arc::new(UInt64Array::from(found.feed_forward)),
                ]
            }
            Call::Transitivity => {
                let t = if topo.n_nodes() == 0 {
                    stats::transitivity_from(&[], &[])
                } else {
                    let (counts, degree) = self.triangles();
                    stats::transitivity_from(counts, degree)
                };
                vec![
                    Arc::new(Float64Array::from(vec![t.transitivity])),
                    Arc::new(Int64Array::from(vec![t.triangles])),
                ]
            }
            Call::Assortativity { direction, .. } => {
                one(Arc::new(Float64Array::from(vec![stats::assortativity(
                    topo, mask, direction,
                )])))
            }
            Call::Hits { max_iter, tol } => {
                let run = hits(topo, weights, mask, max_iter, tol);
                self.say_if_stopped("hits", tol, run.converged, run.iterations);
                vec![
                    Arc::new(Float64Array::from(run.hubs)),
                    Arc::new(Float64Array::from(run.authorities)),
                ]
            }
            Call::AvgNeighborDegree { direction } => {
                let scores = match (direction, weights) {
                    (Direction::Both, Some(w)) => {
                        let (sym, sw) = self.symmetric_weighted(w);
                        avg_neighbor_degree(sym, Some(sw), None, Direction::Out)
                    }
                    (Direction::Both, None) => {
                        avg_neighbor_degree(self.symmetric(), None, None, Direction::Out)
                    }
                    (dir, w) => avg_neighbor_degree(topo, w, mask, dir),
                };
                one(Arc::new(Float64Array::from(scores)))
            }
            Call::Efficiency { sample, direction } => {
                one(Arc::new(Float64Array::from(vec![stats::efficiency(
                    topo, mask, sample, direction,
                )])))
            }
            Call::FastRp {
                dimensions,
                iteration_weights,
                normalization_strength,
                direction,
                seed,
            } => {
                let params = FastRpParams {
                    dimensions: dimensions as usize,
                    iteration_weights: iteration_weights.as_slice(),
                    normalization_strength,
                    seed,
                };
                let flat = match (direction, weights) {
                    (Direction::Both, Some(w)) => {
                        let (sym, sw) = self.symmetric_weighted(w);
                        fastrp(sym, Some(sw), None, params)
                    }
                    (Direction::Both, None) => fastrp(self.symmetric(), None, None, params),
                    (Direction::In, w) => fastrp(self.transposed(), w, mask, params),
                    (Direction::Out, w) => fastrp(topo, w, mask, params),
                };
                one(vectors(flat, dimensions))
            }
            Call::Eccentricity { direction } => one(Arc::new(UInt32Array::from(
                stats::eccentricity(topo, mask, direction),
            ))),
        }
    }

    /// A power iteration over the in-edges in `direction`: the stored graph
    /// (`Out`), the reversed one (`In`) or the symmetric view (`Both`), as
    /// PageRank's directions run.
    fn spectral(
        &mut self,
        direction: Direction,
        weights: Option<&[f64]>,
        run: impl Fn(&Topology, Option<&[f64]>, Option<&EdgeMask>) -> PowerIteration,
    ) -> PowerIteration {
        let mask = self.mask;
        match (direction, weights) {
            (Direction::Both, Some(w)) => {
                let (sym, sw) = self.symmetric_weighted(w);
                run(sym, Some(sw), None)
            }
            (Direction::Both, None) => run(self.symmetric(), None, None),
            (Direction::In, w) => run(self.transposed(), w, mask),
            (Direction::Out, w) => run(self.topo, w, mask),
        }
    }

    /// The caveats of a trophic function: `without` of the nodes have no
    /// level, or the levels are not final.
    fn say_trophic(
        &mut self,
        function: &'static str,
        without: usize,
        converged: bool,
        iterations: u32,
    ) {
        if without > 0 {
            self.caveats.push(Caveat::NoTrophicLevel {
                function,
                nodes: without,
                of: self.topo.n_nodes(),
            });
        }
        if !converged {
            self.caveats.push(Caveat::NotConverged {
                function,
                iterations,
            });
        }
    }

    /// A caveat for a reaching centrality that is an estimate the caller did
    /// not ask for.
    fn say_if_sampled(&mut self, function: &'static str, sample: Option<f64>, run: &Reaching) {
        if sample.is_none() && !run.is_exact() {
            self.caveats.push(Caveat::ReachingSampled {
                function,
                targets: run.targets,
                nodes: run.scores.len(),
            });
        }
    }

    /// A caveat for a run that reached its `max_iter` first, where it stops
    /// once an iteration changes the scores by less than `tol`. No change is
    /// less than a `tol` of 0: that asks for `max_iter` iterations, and gets
    /// them (URSA-226).
    fn say_if_stopped(
        &mut self,
        function: &'static str,
        tol: f64,
        converged: bool,
        iterations: u32,
    ) {
        if !converged && tol != 0.0 {
            self.caveats.push(Caveat::NotConverged {
                function,
                iterations,
            });
        }
    }

    fn say_if_not_converged(&mut self, function: &'static str, tol: f64, run: &PowerIteration) {
        if run.diverged {
            self.caveats.push(Caveat::Diverged {
                function,
                iterations: run.iterations,
            });
        } else {
            self.say_if_stopped(function, tol, run.converged, run.iterations);
        }
    }
}

/// The fraction of `nodes` nodes to sample for a `sample`, or for a
/// `sample_size` in its place; `None` is all of them, the exact kernel, and
/// so is a `sample_size` of as many or more. The kernels sample the fraction
/// times the nodes, rounded up: half a node under the number is that number,
/// whatever the product's last bit.
fn share(sample: Option<f64>, sample_size: Option<u32>, nodes: usize) -> Option<f64> {
    sample.or_else(|| {
        let k = sample_size.filter(|&k| (k as usize) < nodes)?;
        Some((f64::from(k) - 0.5) / nodes as f64)
    })
}

/// The columns of the normalized `call` on a graph of `n` nodes, from those of
/// the call without `normalized`: its last, the score, over the most it could
/// be (URSA-192). NetworkX's factors: for `degree` the `n - 1` other nodes;
/// for `edge_betweenness` the `n (n - 1)` ordered pairs, and for `betweenness`
/// the `(n - 1) (n - 2)` that do not end at the node, unless `endpoints`
/// counts those too. An undirected score counts a pair once, so half as many.
fn normalized(call: &Call, n: usize, counts: &[ArrayRef]) -> Vec<ArrayRef> {
    let n = n as f64;
    let (most, direction) = match *call {
        // The only node of a graph has degree centrality 1, as NetworkX says.
        Call::Degree { .. } if n <= 1.0 => {
            let ones = vec![1.0; counts[0].len()];
            return vec![Arc::new(Float64Array::from(ones))];
        }
        // Its two directions add up: a count per node, not per pair.
        Call::Degree { .. } => (n - 1.0, Direction::Out),
        Call::Betweenness {
            direction,
            endpoints: false,
            ..
        } => ((n - 1.0) * (n - 2.0), direction),
        Call::Betweenness { direction, .. } | Call::EdgeBetweenness { direction, .. } => {
            (n * (n - 1.0), direction)
        }
        _ => unreachable!("{} is never normalized", call.name()),
    };
    let most = match direction {
        Direction::Both => most / 2.0,
        _ => most,
    };
    let mut columns = counts.to_vec();
    if let Some(score) = columns.last_mut() {
        let counts = arrow::compute::cast(score, &DataType::Float64)
            .expect("a count or a score casts to Float64");
        // No pair at all (`most` is 0, or below for no node): every score is
        // 0 already.
        let scores = counts
            .as_primitive::<Float64Type>()
            .values()
            .iter()
            .map(|&x| if most > 0.0 { x / most } else { x });
        *score = Arc::new(Float64Array::from_iter_values(scores));
    }
    columns
}

fn edge_count_columns(rows: EdgeCounts) -> Vec<ArrayRef> {
    vec![
        Arc::new(UInt32Array::from(rows.src)),
        Arc::new(UInt32Array::from(rows.dst)),
        Arc::new(UInt32Array::from(rows.edge)),
        Arc::new(UInt32Array::from(rows.count)),
    ]
}

/// A column of vectors of length `n`, laid end to end in `flat`.
fn vectors(flat: Vec<f32>, n: u32) -> ArrayRef {
    let DataType::FixedSizeList(item, n) = ColumnType::Vector(n).data_type() else {
        unreachable!("a vector is a fixed-size list")
    };
    let values = Arc::new(Float32Array::from(flat));
    Arc::new(FixedSizeListArray::new(item, n, values, None))
}

fn robustness_columns(curve: Attack) -> Vec<ArrayRef> {
    vec![
        Arc::new(UInt32Array::from(curve.removed)),
        Arc::new(UInt32Array::from(curve.largest)),
    ]
}

fn layout_params(iterations: u32, k: f64, gravity: f64, seed: Option<u64>) -> LayoutParams {
    LayoutParams {
        iterations,
        k: k as f32,
        gravity: gravity as f32,
        seed,
        ..LayoutParams::default()
    }
}

/// Coarse to fine with `fa2`'s force law. `iterations`, if given, is the
/// input graph's (the schedule's otherwise): each level up gets 1.5 times as
/// many as the one below, up to the larger of it and the schedule's cap, the
/// coarsest its usual 300. A graph too small to coarsen is its own coarsest
/// level, and gets `iterations` too.
fn coarse_to_fine(
    topo: &Topology,
    mask: Option<&EdgeMask>,
    fa2: Fa2Params,
    iterations: Option<u32>,
) -> (Vec<f32>, Vec<f32>) {
    let mut params = MultilevelParams {
        fa2,
        ..MultilevelParams::default()
    };
    let Some(n) = iterations else {
        return layout_fa2_multilevel(topo, mask, params);
    };
    if topo.n_nodes() == 0 {
        return (Vec::new(), Vec::new());
    }
    // No work budget: the input graph gets the floor, `n`, exactly.
    params.finest_work = 0.0;
    params.min_iterations = n;
    params.max_iterations = params.max_iterations.max(n);
    let view = undirected_view(topo, mask);
    let adj = view.get();
    let mut state = Fa2Multilevel::new(adj, params);
    if state.level_sizes().len() == 1 {
        params.coarsest_iterations = n;
        state = Fa2Multilevel::new(adj, params);
    }
    state.step(adj, f64::INFINITY);
    state.into_positions()
}

/// A layout of `topo`, computed in its original numbering when its nodes were
/// relabelled (#172): a layout's starting positions and its sums follow the
/// node ids, so a seed then places every node where an unrelabelled index
/// places it.
fn in_original(
    topo: &Topology,
    layout: impl FnOnce(&Topology) -> (Vec<f32>, Vec<f32>),
) -> (Vec<f32>, Vec<f32>) {
    match topo.in_original_order() {
        None => layout(topo),
        Some(original) => {
            let (x, y) = layout(&original);
            let back = |p: Vec<f32>| -> Vec<f32> {
                (0..topo.n_nodes() as u32)
                    .map(|v| p[topo.original_id(v) as usize])
                    .collect()
            };
            (back(x), back(y))
        }
    }
}

fn xy((x, y): (Vec<f32>, Vec<f32>)) -> Vec<ArrayRef> {
    vec![
        Arc::new(Float32Array::from(x)) as ArrayRef,
        Arc::new(Float32Array::from(y)) as ArrayRef,
    ]
}
