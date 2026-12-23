//! # ursa-format
//!
//! The Ursa graph index format: a graph index as a file that can be read a
//! few byte ranges at a time, and as a table of such files with snapshots.
//! The specification is `design/graph-index-format.md`; this crate is its
//! prototype reader and writer (Labs, URSA-136).
//!
//! Two layers:
//!
//! - **A segment file** ([`writer`], [`segment`]): one immutable file that
//!   holds a whole graph (a *base*) or a change to one (a *delta*): node
//!   keys, a key index, paged adjacency in both directions, node columns
//!   such as precomputed scores, and top-k lists. Its first bytes say where
//!   everything is, so a reader opens it with one request and answers a key
//!   lookup with one more.
//! - **A graph table** ([`table`], [`view`]): a base, the deltas after it
//!   and a chain of small manifests, in an object store ([`store`]). A
//!   commit is one conditional write. A reader merges base and deltas as it
//!   reads; a compaction folds them into a new base.
//!
//! The reader does no I/O of its own ([`io`]): an operation is a function of
//! the bytes fetched so far, and a driver fetches what it misses, one round
//! at a time. That keeps the crate free of an async runtime, lets the same
//! code serve a memory map, an object store and a browser's `fetch`, and
//! makes "how many round trips does this read take" something the tests
//! assert.
//!
//! ```
//! use ursa_format::graph::Csr;
//! use ursa_format::io::Session;
//! use ursa_format::keys::{KeyRef, Keys};
//! use ursa_format::segment::{OpenOptions, Segment};
//! use ursa_format::view::{Direction, OneHopQuery, View};
//! use ursa_format::writer::{write_base, BaseInput, EdgeTable, NodeGroup, WriteOptions};
//!
//! // Three people; 10 follows 20 and 30.
//! let out = Csr::from_edges(3, &[(0, 1), (0, 2)]).unwrap();
//! let inc = out.transpose();
//! let bytes = write_base(
//!     &BaseInput {
//!         groups: vec![NodeGroup { table: "person".into(), keys: Keys::Int(vec![10, 20, 30]) }],
//!         dead: vec![],
//!         edge_tables: vec![EdgeTable {
//!             name: "follows".into(),
//!             source: "person".into(),
//!             destination: "person".into(),
//!             out: &out,
//!             in_: Some(&inc),
//!             columns: vec![],
//!         }],
//!         columns: vec![],
//!     },
//!     &WriteOptions::default(),
//! )
//! .unwrap();
//!
//! let mut session = Session::new();
//! let file = session.add_file(ursa_format::io::MemSource::new(bytes));
//! let segment = session
//!     .run(|ctx| Segment::open(ctx, file, &OpenOptions::default()))
//!     .unwrap();
//! let graph = View::single(segment).unwrap();
//! let follows = graph.edge_table("follows").unwrap();
//! let hop = session
//!     .run(|ctx| {
//!         graph.one_hop(
//!             ctx,
//!             &OneHopQuery {
//!                 vertex_table: "person",
//!                 key: KeyRef::Int(10),
//!                 edge_table: follows,
//!                 dir: Direction::Out,
//!                 with_keys: true,
//!                 column: None,
//!                 edge_column: None,
//!             },
//!         )
//!     })
//!     .unwrap()
//!     .unwrap();
//! assert_eq!(hop.neighbors, vec![1, 2]);
//! ```

pub mod error;
pub mod graph;
pub mod header;
pub mod io;
pub mod keys;
pub mod meta;
pub mod paged;
pub mod segment;
pub mod store;
pub mod table;
pub mod varint;
pub mod view;
pub mod writer;

#[cfg(feature = "ursa-core")]
pub mod bridge;

#[cfg(feature = "remote")]
pub mod remote;

pub use error::{Error, Result};
