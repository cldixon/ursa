//! # ursa-core
//!
//! The pure-Rust heart of Ursa: a compressed-sparse-row (CSR) **topology index**
//! and the **algorithm kernels** that run over it. This crate has *no* DataFusion
//! dependency — it takes Arrow columns (or plain dense slices) plus a shared
//! [`Topology`] in, and hands plain Rust vectors out. `ursa-engine` wraps these
//! kernels as DataFusion table functions and graph nodes for the SQL engine.
//!
//! The governing rule (from the design spec):
//!
//! > **Arrow at the boundaries, index in the middle.** Topology lives in the
//! > index; edge *properties* stay in their original Arrow columns, reached
//! > through [`Topology`]'s `edge_ids` permutation — nothing is copied twice.
//!
//! ## Status
//!
//! [`Topology`], [`IdMap`], and the full kernel set are implemented and
//! unit-tested: `degree`, `pagerank` (+ weighted), `connected_components`,
//! `triangle_count`, `clustering_coefficient`, `closeness` and `harmonic`
//! (+ weighted), `betweenness` (+ weighted Dijkstra-Brandes),
//! `label_propagation`, `louvain` (+ weighted), `leiden`, the BFS/frontier kernels
//! (`bfs_distances`, `shortest_path` + weighted, `k_hop`), neighbour
//! aggregation, and `random_walk`.

pub mod algo;
pub(crate) mod blocks;
pub mod catalog;
pub mod edge_ids;
pub mod id_map;
pub mod packed;
pub(crate) mod parallel;
pub(crate) mod prefetch;
pub mod topology;

#[doc(hidden)]
pub use algo::delta_stepping::set_delta_stepping_min_edges;
#[doc(hidden)]
pub use algo::frontier::set_top_down_parallel_min_edges;
#[doc(hidden)]
pub use blocks::set_block_count;

pub use id_map::{EdgeInterner, IdError, IdMap, KeyRows};
pub use topology::{
    Adjacency, Direction, EdgeIds, EdgeMask, IncomingLoader, NeighborCursor, NodeOrder, Packed,
    RowSource, Topology,
};
