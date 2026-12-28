//! Algorithm kernels.
//!
//! Kernels cluster into four computational shapes (spec §Algorithm kernels):
//!
//! | Shape | Algorithms | Technique |
//! |---|---|---|
//! | Fixpoint iteration    | PageRank, label propagation, Louvain | dense per-node vectors; Rayon sweep per iteration |
//! | Frontier expansion    | BFS, k-hop, unweighted shortest path | visited bitmaps + frontier queues; direction-optimizing BFS |
//! | Adjacency intersection| triangle count, clustering coefficient | sorted adjacency lists; parallel merge-intersection |
//! | Priority / disjoint-set| SSSP, connected components, betweenness | per-algorithm |
//!
//! **Do not invent these.** The GAP Benchmark Suite reference implementations are
//! canonical; port from them. The `graph` crate (Junghanns / Neo4j GDS lineage)
//! is worth evaluating as prior art before writing kernels from scratch.
//!
//! Every kernel takes a `&Topology` and returns dense, `u32`-indexed results;
//! translation back to user ids happens at the Arrow boundary in `ursa-engine`.

mod betweenness;
mod bfs;
mod biconnected;
mod bipartite;
mod bounded_flow;
mod brokerage;
mod brokerage_chance;
mod brokerage_roles;
mod centrality;
mod cliques;
mod closeness;
mod clustering;
mod cohesion;
mod coloring;
mod communities;
mod compact;
mod components;
mod dag;
mod degree;
pub(crate) mod delta_stepping;
mod directed_clustering;
mod distances;
mod draws;
mod edge_betweenness;
mod fastrp;
mod flow;
pub(crate) mod frontier;
mod generate;
mod global_cut;
mod group_betweenness;
mod hierarchy;
mod hits;
mod hop;
mod induced;
mod influence;
mod k_paths;
mod kcore;
mod label_prop;
mod label_sync;
mod laplacian;
mod layout;
mod leiden;
mod levels;
mod linked;
mod louvain;
mod mixing;
mod motifs;
mod moving;
mod multilevel;
mod neighbor_agg;
mod node_cut;
mod pagerank;
mod personalized;
mod personalized_per_seed;
mod propagation;
/// Public because it is independently useful — a deterministic spatial index over
/// 2-D positions — and because `examples/layout_scaling.rs` times the build
/// separately from the traversal, which is how we know which half to optimize.
pub mod quadtree;
mod random_walk;
mod reaching;
mod rewire;
mod rng;
mod robustness;
mod sampled_closeness;
mod sampled_harmonic;
mod similarity;
mod slot_weights;
mod spanning_tree;
mod spread;
mod subgraph;
mod subrounds;
mod temporal;
mod top_closeness;
pub mod trace;
pub use rng::sample_indices;
mod triangle;
mod triangle_corners;
pub mod triangle_match;
mod trophic;
mod trophic_eliminate;
mod two_edge;
mod undirected;
mod voterank;
pub mod walks;
mod warm;

pub use betweenness::{
    betweenness, betweenness_subset, betweenness_weighted, betweenness_with_endpoints,
};
pub use bfs::{
    bfs_distances, dijkstra_distances, shortest_path, shortest_path_counted, shortest_path_masked,
    shortest_path_weighted, shortest_path_weighted_with_cost,
    shortest_path_weighted_with_cost_masked,
};
pub use biconnected::{
    articulation_points, articulation_points_from, biconnected_components,
    biconnected_components_from, bridges, bridges_from, lowpoint, lowpoint_over, stranded_weight,
    ArticulationPoints, BiconnectedComponents, Bridges, Lowpoint,
};
pub use bipartite::{
    bipartite_projection, bipartite_sets, max_matching, max_matching_between, Matching,
    NotBipartite, Projection, ProjectionMetric,
};
pub use bounded_flow::BOUNDED_FLOW_MAX_WORK;
pub use brokerage::{
    constraint, effective_size, local_bridges, local_bridges_from, local_efficiency, EffectiveSize,
    LocalBridges,
};
pub use brokerage_chance::{brokerage_roles_by_chance, RolesByChance};
pub use brokerage_roles::{brokerage_roles, BrokerageRoles, ROLES as BROKERAGE_ROLES};
pub use centrality::{
    eigenvector, katz, strength, PowerIteration, RISING_ROUNDS as KATZ_RISING_ROUNDS,
};
pub use cliques::{maximal_cliques, Cliques, TooManyCliques};
pub use closeness::{
    closeness, closeness_directed, closeness_weighted, closeness_weighted_directed, harmonic,
    harmonic_weighted,
};
pub use clustering::{
    clustering_coefficient, clustering_from_degrees, clustering_from_triangles, weighted_clustering,
};
pub use cohesion::{edge_support, truss_number, EdgeCounts};
pub use coloring::{coloring, independent_set, ColoringStrategy};
pub use communities::{community_totals, CommunityTotals};
pub use compact::compact_layout;
pub use components::{
    connected_components_strong, connected_components_weak, connected_components_weak_without,
};
pub use dag::{
    find_cycle, longest_path, topological_sort, Cycle, Cyclic, LongestPath, TopologicalOrder,
};
pub use degree::degree;
pub use directed_clustering::{clustering_fagiolo, clustering_graphalytics};
pub use distances::{distances, distances_from_set_masked, distances_masked, Distances};
pub use edge_betweenness::{
    edge_betweenness, edge_betweenness_subset, edge_betweenness_weighted, edge_rows,
    undirected_edge_rows, EdgeScores,
};
pub use fastrp::{fastrp, FastRpParams};
pub use flow::{
    max_flow, max_flow_between, max_flow_edges, max_flow_edges_between, max_flow_value_between,
    EdgeFlows, FlowError, MaxFlow, MAX_CUT_HOPS,
};
pub use generate::{pairs, EdgeBlocks, EdgeModel, OutOfMemory, Rmat};
pub use global_cut::{global_min_cut, GlobalMinCut, TooMuchWork, GLOBAL_CUT_MAX_WORK};
pub use group_betweenness::group_betweenness;
pub use hierarchy::flow_hierarchy;
pub use hits::{avg_neighbor_degree, hits, Hits};
pub use hop::{
    k_hop, k_hop_distances_masked, k_hop_from_set_masked, k_hop_masked, k_hop_reached_masked,
    k_hop_reached_set, nearest_seeds_masked,
};
pub use induced::{induced_edges, InducedEdges};
pub use influence::{influence_maximization, InfluentialNodes};
pub use k_paths::{all_shortest_paths, k_shortest_paths, ShortestPaths, SimplePath};
pub use kcore::{core_number, core_number_over};
pub use label_prop::{
    label_propagation, label_propagation_from, label_propagation_weighted, Labels, NO_LABEL,
};
pub use label_sync::label_propagation_synchronous;
pub use laplacian::{
    algebraic_connectivity, fiedler, AlgebraicConnectivity, Fiedler, SpectralParams,
};
pub use layout::{
    center, fa2_seed_positions, layout_fa2, layout_fr, Fa2Params, Fa2State, LayoutParams, Positions,
};
pub use leiden::{leiden, LeidenObjective};
pub use levels::{layout_layers, layout_rings, LayersParams, RingsParams, NO_LEVEL};
pub use louvain::{
    keep_community_numbers, louvain, louvain_levels, louvain_parallel_by_default, louvain_weighted,
    LouvainLevels, PARALLEL_FROM_EDGES,
};
pub(crate) use mixing::EdgeEnds;
pub use mixing::{mixing_matrix, rich_club, Mixing, RichClub};
pub use motifs::{
    directed_triangles, dyad_census, node_reciprocity, triad_census, DirectedTriangles, Dyads,
    TRIADS,
};
pub use multilevel::{
    edge_of_key, edge_order_by_degree, edge_order_by_degree_keys, layout_fa2_multilevel,
    Fa2Multilevel, LevelEdges, MultilevelParams, OrderKeys, ReadEdges,
};
pub use neighbor_agg::{neighbor_aggregate, AggKind};
pub use node_cut::min_node_cut;
pub use pagerank::{pagerank, pagerank_weighted, PageRank, PageRankParams};
#[doc(hidden)]
pub use pagerank::{pagerank_pull, pagerank_with_budget};
pub use personalized::personalized_pagerank;
#[doc(hidden)]
pub use personalized::personalized_pagerank_serial;
pub use personalized_per_seed::personalized_pagerank_per_seed;
pub use random_walk::{random_walk, random_walk_masked, random_walk_with, WalkOptions, Walks};
pub use reaching::{reaching_centrality, Reaching, REACHING_EXACT_WORK, REACHING_SAMPLE};
pub use rewire::{rewire, rewire_copies, RewireEdges};
pub use robustness::{attack, Attack, AttackOrder};
pub use sampled_closeness::{closeness_sampled, ClosenessSample};
pub use sampled_harmonic::{harmonic_sampled, HarmonicSample};
pub use similarity::{
    node_similarity, pair_similarity, pairs_sharing_a_neighbor, NeighborLists, SharedPair,
    Similarities, SimilarityLimits, SimilarityMetric,
};
pub use spanning_tree::{spanning_tree, Objective};
pub use spread::{cascade, cascade_sizes, sir, Cascades, Chance, Epidemic};
pub use subgraph::{kept_nodes, nodes_by_first_edge, without_nodes, Subgraph};
pub use temporal::{earliest_arrival, temporal_reach, Arrivals, TemporalPath, Timetable};
pub use top_closeness::{closeness_top_k, harmonic_top_k, TopNodes, TopWork};
pub use triangle::{
    per_node_triangles, triangle_count, triangles_and_degrees, triangles_only, undirected_view,
    UndirectedView,
};
pub use trophic::{trophic_incoherence, trophic_levels, TrophicIncoherence, TrophicLevels};
pub use undirected::{symmetric_view, symmetric_view_weighted};
pub use voterank::voterank;
pub use warm::{fa2_grow, place_new_nodes, warm_iterations, WarmParams};

// ---------------------------------------------------------------------------
// Frontier kernels (BFS / k-hop / unweighted shortest path).
// ---------------------------------------------------------------------------
// `k_hop` (hop.rs) backs `ur.hop`; `bfs_distances` / `shortest_path` (bfs.rs)
// back `ur.shortest_path` and the BFS-derived stats (diameter, avg_path_length).
// Still to come: the direction-optimizing top-down/bottom-up BFS switch (Beamer
// et al.) from the GAP suite, and weighted SSSP (delta-stepping).
