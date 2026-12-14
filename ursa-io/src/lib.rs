//! # ursa-io
//!
//! The source-side helpers the SQL engine shares: how edge columns become a
//! [`ursa_core::Topology`], the node-id rules every source follows, and the
//! Parquet footer check that runs before a file is read.
//!
//! - [`ids`]: the node-id rules every source shares: which column types hold
//!   ids and what they canonicalize to, `string_view` columns read as
//!   strings, and rows with a null endpoint dropped (#269).
//! - [`topology`]: Arrow endpoint columns to a topology index.
//! - [`parquet_footer`]: a Parquet file's footer checked before it is read,
//!   so a truncated or fake file is an error rather than a panic (#332).

pub mod ids;
pub mod parquet_footer;
pub mod topology;

pub use datafusion::error::DataFusionError;

pub use topology::{build_topology, build_topology_batches};
