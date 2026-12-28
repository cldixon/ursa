//! Ursa's graph view (#280): a graph drawn as its ForceAtlas2 layout
//! converges, with pan, zoom and picking.
//!
//! The crate is a library first. Its input is a graph as a node count and
//! dense `src`/`dst` node indexes, plus optional per-node values for size and
//! colour, so it knows nothing of SQL or DataFusion: the browser shell maps a
//! result's ids to dense indexes, and the engine's graph results already have
//! them (`ursa-engine`'s `graph::view`). Both drive the same view.
//!
//! - [`model`]: the graph-result model, deltas and the UGR wire format: what
//!   the engine produces and every front end reads.
//! - [`live`]: a result as the view draws it, kept in step with its deltas:
//!   which slots a delta changes, in time proportional to the delta. No GPU.
//! - [`ghost`]: a proposal's preview: what a delta would add and take
//!   away, read against the result drawn, with nothing applied. No GPU.
//! - [`interact`]: the selection set and the hovered node: what a click
//!   selects. No GPU.
//! - [`budget`]: the frame budget: how much a frame draws while the view
//!   moves, from what the last frames cost. No GPU.
//! - [`order`]: the edges' drawing order, most important first, so that a
//!   prefix of them is a backbone of the drawing. No GPU.
//! - [`scene`]: the graph, the live layout (`ursa-core`'s [`Fa2State`],
//!   stepped a few iterations per frame, and grown when the graph gains
//!   nodes), node styles and the camera. No GPU.
//! - [`spatial`]: a grid over the node positions, and one over the edges, so
//!   that a pick reads the nodes and edges near the pointer and a zoomed-in
//!   frame draws the nodes in view. No GPU.
//! - `render` (feature `render`, on by default): drawing with wgpu: WebGPU
//!   or WebGL2 in the browser, Vulkan, Metal or DX12 natively. Edges are a
//!   line list over the node positions, so a layout step uploads 8 bytes a
//!   node and never the edges.
//! - [`cut`]: the aggregated view (#498): a cut through the layout's
//!   hierarchy, chosen by the camera. No GPU.
//! - [`labels`]: which nodes carry a label and where it goes (URSA-26). No GPU.
//! - [`marks`]: the edges' arrowheads, and their widths by weight (URSA-27).
//!   No GPU.
//! - [`refine`]: the frame at rest, where it does not fit in a frame: how
//!   large the slices are that draw it into a texture, and what a change
//!   of flags asks of that texture. No GPU.
//! - `view` (feature `render`): a scene and its renderer, for a platform
//!   binding to drive.
//! - `web` (feature `web`): the wasm-bindgen API for an HTML canvas.
//!
//! With `default-features = false` the crate is [`model`], [`scene`],
//! [`highlight`], [`ghost`], [`interact`], [`spatial`], [`live`], [`budget`],
//! [`order`], [`cut`] and [`refine`] alone: no GPU and no browser, which is how the engine depends
//! on it.
//!
//! [`Fa2State`]: ursa_core::algo::Fa2State

pub mod budget;
pub mod communities;
pub mod cut;
pub mod field;
#[cfg(feature = "render")]
pub mod field_render;
pub mod ghost;
pub mod highlight;
pub mod interact;
pub mod labels;
#[cfg(feature = "render")]
pub mod level_render;
pub mod levels;
pub mod live;
pub mod marks;
pub mod model;
pub mod order;
pub mod pace;
pub mod refine;
#[cfg(feature = "render")]
pub mod render;
pub mod scene;
pub mod spatial;
#[cfg(feature = "render")]
pub mod view;
#[cfg(all(feature = "web", target_arch = "wasm32"))]
pub mod web;

pub use highlight::HighlightState;
pub use interact::{Interact, Selection};
pub use live::{Changes, LiveResult};
pub use model::{GraphDelta, GraphResult};
pub use scene::{BadGrowth, Camera, Graph, Growth, LiveLayout, NodeStyle};
#[cfg(feature = "render")]
pub use view::View;
